//! Optional nonexclusive USB triggers. The kernel filter for this fd only
//! allows the approved extended function keys. Never grab a keyboard, read
//! ordinary keystrokes or open the first device with the same product ID.
//! See EVIOCSMASK in linux/input.h. EV_SYN (0) masks event classes.
use super::*;
use crate::keycodes::code;
use std::os::fd::RawFd;
use tokio::io::unix::AsyncFd;

const MASK: libc::Ioctl = libc::_IOW::<libc::input_mask>(E, 0x93);
const LOST: &str = "Input device changed";

// drivers/input/evdev.c bits_from_user() requires a multiple of
// sizeof(long), including for a one-bit EV_SYN or EV_REL filter. A
// single u32 returns EINVAL on x86_64. Keep native bit numbering too.
type Word = libc::c_ulong;
const BITS: usize = Word::BITS as usize;
const WORDS: usize = libc::KEY_CNT.div_ceil(BITS);

pub(super) fn mask(fd: RawFd, kind: u16, bits: &[Word]) -> Result<()> {
    let request = libc::input_mask {
        type_: u32::from(kind),
        codes_size: size_of_val(bits).try_into()?,
        codes_ptr: bits.as_ptr() as u64,
    };
    // SAFETY: EVIOCSMASK copies the given number of bytes from this
    // initialized slice before returning. The caller owns the descriptor.
    check(unsafe { libc::ioctl(fd, MASK, &request) })?;
    Ok(())
}

#[derive(Default)]
struct Filter {
    by_code: BTreeMap<u16, u8>,
}
impl Filter {
    fn keys(usages: &BTreeSet<u8>) -> Result<Self> {
        let mut by_code = BTreeMap::new();
        ensure!(!usages.is_empty(), "Choose a shortcut");
        for &u in usages {
            let k = code(u)
                .filter(|k| (104..=115).contains(&u) && (183..=194).contains(k))
                .context("Unsupported shortcut key")?;
            by_code.insert(k, u);
        }
        Ok(Self { by_code })
    }
    fn mask(&self) -> [Word; WORDS] {
        let mut mask = [0; WORDS];
        for &k in self.by_code.keys() {
            let k = usize::from(k);
            mask[k / BITS] |= 1 << (k % BITS);
        }
        mask
    }
    fn decode(&self, event: Event) -> Result<Option<(u8, bool)>> {
        ensure!((event.type_, event.code) != (0, 3), LOST); // SYN_DROPPED
        Ok(match (event.type_, event.value) {
            (KEY, 0 | 1) => self
                .by_code
                .get(&event.code)
                .map(|&u| (u, event.value == 1)),
            _ => None, // Includes auto-repeat and unrequested events.
        })
    }
}

pub(crate) struct Keys {
    files: Vec<AsyncFd<File>>,
    identities: Vec<identity::Identity>,
    // A mouse or keyboard can expose a boot and an extended report.
    // Pin each trigger to the first collection that actually sends it.
    // A mirrored report must never fire the same shortcut again.
    origins: BTreeMap<u8, usize>,
    start: usize,
    filter: Filter,
}

impl Keys {
    pub(crate) fn open(unit: units::Unit, usages: &BTreeSet<u8>) -> Result<Self> {
        use record::Sources;
        ensure!(
            !crate::TEST_SUPPORT
                && crate::foreground::LINUX_SESSION.wayland
                && (Sources::eligible(unit, true) || Sources::eligible(unit, false)),
            LOST
        );
        let filter = Filter::keys(usages)?;
        let nodes = selection::matching(unit, |keys, _| {
            filter.by_code.keys().any(|&k| advertised(keys, k))
        })?;
        ensure!(
            filter
                .by_code
                .keys()
                .all(|k| nodes.iter().any(|(_, caps, _)| caps.key.contains(k))),
            "Linux did not expose all selected controls on this device."
        );
        let mut files = Vec::new();
        let mut identities = Vec::new();
        for (file, _, _) in nodes {
            identities.push(identity::Identity::checked(unit, &file)?);
            Self::enable(&file, &filter)?;
            files.push(file);
        }
        let mut keys = Self::attach(files, filter)?;
        keys.identities = identities;
        Ok(keys)
    }

    pub(crate) fn current(&self) -> bool {
        self.identities.iter().all(identity::Identity::current)
    }

    fn enable(file: &File, filter: &Filter) -> Result<()> {
        let fd = file.as_raw_fd();
        mask(fd, 0, &[0])?;
        mask(fd, KEY, &filter.mask())?;
        // Ignore everything queued before masking. Verify the queue is
        // empty even for a large evdev buffer. Reject a pre-held shortcut.
        read_events(fd, |_| Ok(()))?;
        let mut count = 0;
        read_events(fd, |_| {
            count += 1;
            Ok(())
        })?;
        let mut down: Bits = [0; size_of::<Bits>()];
        // SAFETY: EVIOCGKEY writes at most sizeof(Bits) bytes. Check only
        // the requested function keys, never persist or return the bitmap.
        check(unsafe { libc::ioctl(fd, STATE, down.as_mut_ptr()) })?;
        ensure!(
            count == 0
                && !filter
                    .by_code
                    .keys()
                    .any(|&k| down[usize::from(k) / 8] & (1 << (k % 8)) != 0),
            "Release all controls before testing."
        );
        mask(fd, 0, &[1 << KEY])?;
        Ok(())
    }
    fn attach(files: Vec<File>, filter: Filter) -> Result<Self> {
        ensure!(!files.is_empty(), LOST);
        let files = files
            .into_iter()
            .map(|file| {
                // SAFETY: each nonblocking File moves into AsyncFd. No other
                // code closes or replaces it before the AsyncFd drops.
                unsafe { AsyncFd::register_with_interest(file, tokio::io::Interest::READABLE) }
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            files,
            identities: Vec::new(),
            filter,
            origins: BTreeMap::new(),
            start: 0,
        })
    }

    fn read(file: &File) -> io::Result<Event> {
        let mut event = std::mem::MaybeUninit::<Event>::uninit();
        // SAFETY: read can initialize one input_event of integers.
        // Require a complete event before accessing any field.
        let size = unsafe {
            libc::read(
                file.as_raw_fd(),
                event.as_mut_ptr().cast(),
                size_of::<Event>(),
            )
        };
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        if size as usize != size_of::<Event>() {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        // SAFETY: all bytes were initialized and any bit pattern is valid.
        Ok(unsafe { event.assume_init() })
    }

    async fn event(&mut self) -> io::Result<(usize, Event)> {
        use std::task::Poll;
        let n = self.files.len();
        std::future::poll_fn(|cx| {
            for offset in 0..n {
                let i = (self.start + offset) % n;
                let file = &self.files[i];
                while let Poll::Ready(result) = file.poll_read_ready(cx) {
                    let mut ready = result?;
                    // If readiness was stale, poll again to install the
                    // waker. Never wait on one interface to service another.
                    if let Ok(event) = ready.try_io(|fd| Self::read(fd.get_ref())) {
                        self.start = (i + 1) % n;
                        return Poll::Ready(event.map(|event| (i, event)));
                    }
                }
            }
            Poll::Pending
        })
        .await
    }

    pub(crate) async fn next(&mut self) -> Result<Option<(u8, bool)>> {
        let (i, event) = self.event().await?;
        ensure!(
            self.identities
                .get(i)
                .is_none_or(identity::Identity::current),
            LOST
        );
        let Some((u, down)) = self.filter.decode(event)? else {
            return Ok(None);
        };
        if down {
            self.origins.entry(u).or_insert(i);
        }
        Ok((self.origins.get(&u) == Some(&i)).then_some((u, down)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_typing_or_system_keys_can_enter_a_device_shortcut_filter() -> Result<()> {
        for u in 0..=255u8 {
            assert_eq!(
                Filter::keys(&BTreeSet::from([u])).is_ok(),
                (104..=115).contains(&u)
            );
        }
        let f = Filter::keys(&BTreeSet::from([104, 115]))?;
        let mask = f.mask();
        assert_eq!(size_of_val(&mask), libc::KEY_CNT.div_ceil(8));
        assert_eq!(size_of_val(&mask[0]), size_of::<libc::c_long>());
        // SAFETY: input_event is an integer-only C structure.
        let mut event: Event = unsafe { std::mem::zeroed() };
        event.type_ = KEY;
        event.value = 1;
        for key in 0..libc::KEY_CNT {
            event.code = key as u16;
            let approved = matches!(key, 183 | 194);
            assert_eq!(mask[key / BITS] & (1 << (key % BITS)) != 0, approved);
            assert_eq!(f.decode(event)?.is_some(), approved);
        }
        event.code = 183;
        event.value = 2;
        assert_eq!(f.decode(event)?, None);
        event.value = 0;
        assert_eq!(f.decode(event)?, Some((104, false)));
        event.type_ = 0;
        event.code = 3;
        assert!(f.decode(event).is_err());
        Ok(())
    }

    #[test]
    fn async_input_reads_only_edges_and_rejects_disconnect_and_partial_frames() -> Result<()> {
        use std::io::Write;
        use std::os::fd::OwnedFd;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                for partial in [false, true] {
                    let mut files = Vec::new();
                    let mut pipes = Vec::new();
                    for _ in 0..2 {
                        let (read, write) = std::io::pipe()?;
                        let file = File::from(OwnedFd::from(read));
                        // SAFETY: file owns the descriptor. fcntl updates only this test pipe.
                        check(unsafe {
                            libc::fcntl(file.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK)
                        })?;
                        files.push(file);
                        pipes.push(write);
                    }
                    let mut keys = Keys::attach(files, Filter::keys(&BTreeSet::from([104, 105]))?)?;
                    // Both keyboard reports advertise F13. A duplicate
                    // cannot activate it twice or end the original hold.
                    for (source, code, value, expected) in [
                        (0, 30, 1, None),
                        (1, 183, 1, Some((104, true))),
                        (0, 183, 1, None),
                        (0, 184, 1, Some((105, true))),
                        (1, 183, 2, None),
                        (0, 183, 0, None),
                        (0, 184, 0, Some((105, false))),
                        (1, 183, 0, Some((104, false))),
                    ] {
                        // SAFETY: input_event has only integer fields. Initialize the entire
                        // structure and send it to an anonymous test pipe, never a device.
                        let mut event: Event = unsafe { std::mem::zeroed() };
                        event.type_ = KEY;
                        event.code = code;
                        event.value = value;
                        // SAFETY: bytes borrows this initialized event for the duration of write_all.
                        let bytes = unsafe {
                            std::slice::from_raw_parts(
                                std::ptr::from_ref(&event).cast(),
                                size_of::<Event>(),
                            )
                        };
                        pipes[source].write_all(bytes)?;
                        assert_eq!(
                            tokio::time::timeout(Duration::from_secs(1), keys.next()).await??,
                            expected
                        );
                    }
                    if partial {
                        pipes[1].write_all(&[0; 3])?;
                    }
                    drop(pipes.pop());
                    assert!(
                        tokio::time::timeout(Duration::from_secs(1), keys.next())
                            .await?
                            .is_err()
                    );
                }
                Ok(())
            })
    }
}
