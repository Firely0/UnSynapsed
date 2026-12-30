//! UVC preview via the single-plane V4L2 streaming interface. Use the same
//! identity checks as the control session and keep DMA buffers off the UI.
use super::super::platform::{Device, verified_file};
use super::*;
use std::{fs::File, io, os::fd::AsRawFd, ptr};
const VIDEO: u32 = 1;
const MMAP: u32 = 1;
const MJPEG: u32 = u32::from_le_bytes(*b"MJPG");
const YUY2: u32 = u32::from_le_bytes(*b"YUYV");

#[repr(C)]
struct FormatBlock {
    kind: u32,
    // The format union has pointer alignment.
    data: Union,
}
#[repr(C)]
union Union {
    _pointer: usize,
    pixel: [u32; 50],
}
impl FormatBlock {
    fn new() -> Self {
        Self {
            kind: VIDEO,
            data: Union { pixel: [0; 50] },
        }
    }
    fn pixels(&mut self) -> &mut [u32; 50] {
        // SAFETY: only single-plane capture is requested. The entire union
        // is zeroed initially and every bit pattern is valid for u32.
        unsafe { &mut self.data.pixel }
    }
}

#[derive(Default)]
#[repr(C)]
struct Buffer {
    index: u32,
    kind: u32,
    used: u32,
    flags: u32,
    field: u32,
    timestamp: [libc::c_long; 2],
    timecode: [u32; 4],
    sequence: u32,
    memory: u32,
    storage: usize,
    length: u32,
    reserved: u32,
    request: i32,
}
impl Buffer {
    fn new(index: u32) -> Self {
        Self {
            kind: VIDEO,
            memory: MMAP,
            index,
            ..Self::default()
        }
    }
}
const _: () = {
    #[cfg(target_pointer_width = "64")]
    {
        assert!(std::mem::size_of::<Buffer>() == 88);
        assert!(std::mem::offset_of!(Buffer, storage) == 64);
        assert!(std::mem::size_of::<FormatBlock>() == 208);
    }
};

// All these private call sites use initialized V4L2 structs or arrays of
// __u32, including reserved words. Never pass user-supplied command IDs.
fn request<const NR: u32, T>(file: &File, data: &mut T) -> io::Result<()> {
    let id = libc::_IOWR::<T>(b'V' as u32, NR);
    // SAFETY: sized in/out record is borrowed for the synchronous ioctl.
    if unsafe { libc::ioctl(file.as_raw_fd(), id, data) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
fn stream(file: &File, start: bool) -> io::Result<()> {
    let id = libc::_IOW::<u32>(b'V' as u32, if start { 18 } else { 19 });
    let mut kind = VIDEO;
    // SAFETY: STREAMON/OFF take one buffer-type word.
    if unsafe { libc::ioctl(file.as_raw_fd(), id, &mut kind) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn enumerate(file: &File) -> Vec<Mode> {
    let mut modes = Vec::new();
    for i in 0..64 {
        let mut desc = [0u32; 16];
        desc[0] = i;
        desc[1] = VIDEO;
        if request::<2, _>(file, &mut desc).is_err() {
            break;
        }
        let code = desc[11];
        let format = match code {
            MJPEG => Format::Mjpeg,
            YUY2 => Format::Yuy2,
            _ => continue,
        };
        for j in 0..128 {
            let mut size = [0u32; 11];
            size[0] = j;
            size[1] = code;
            if request::<74, _>(file, &mut size).is_err() || size[2] != 1 {
                break;
            }
            for k in 0..64 {
                let mut rate = [0u32; 13];
                rate[..4].copy_from_slice(&[k, code, size[3], size[4]]);
                if request::<75, _>(file, &mut rate).is_err() || rate[4] != 1 {
                    break;
                }
                if let Some(mode) = Mode::new(size[3], size[4], rate[6], rate[5], format) {
                    modes.push(mode);
                    if modes.len() == 512 {
                        return modes;
                    }
                }
            }
        }
    }
    modes
}
struct Mapping {
    address: *mut libc::c_void,
    len: usize,
}
impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: unique owner of the full camera mapping.
        unsafe {
            libc::munmap(self.address, self.len);
        }
    }
}
struct Queue<'a> {
    file: &'a File,
    streaming: bool,
    maps: Vec<Mapping>,
}
impl Drop for Queue<'_> {
    fn drop(&mut self) {
        if self.streaming {
            let _ = stream(self.file, false);
        }
        self.maps.clear();
        let _ = request::<8, _>(self.file, &mut [0, VIDEO, MMAP, 0, 0]);
    }
}
impl<'a> Queue<'a> {
    fn new(file: &'a File) -> Result<Self> {
        let mut request_buffers = [3, VIDEO, MMAP, 0, 0];
        request::<8, _>(file, &mut request_buffers)?;
        let mut queue = Self {
            file,
            streaming: false,
            maps: vec![],
        };
        ensure!(
            (1..=8).contains(&request_buffers[0]),
            "Invalid camera buffer count"
        );
        for i in 0..request_buffers[0] {
            let mut b = Buffer::new(i);
            request::<9, _>(file, &mut b)?;
            let len = b.length as usize;
            ensure!(
                b.index == i && b.kind == VIDEO && b.memory == MMAP && (1..=LIMIT).contains(&len),
                "Unexpected camera memory layout"
            );
            // SAFETY: offset/length from this device's QUERYBUF. Use only
            // during dequeue, and release the mapping on every exit path.
            let address = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    file.as_raw_fd(),
                    (b.storage as u32).into(),
                )
            };
            if address == libc::MAP_FAILED {
                return Err(io::Error::last_os_error().into());
            }
            queue.maps.push(Mapping { address, len });
            ensure!(!address.is_null(), "Invalid camera mapping");
            request::<15, _>(file, &mut Buffer::new(i))?;
        }
        stream(file, true)?;
        queue.streaming = true;
        Ok(queue)
    }
    fn next(&self, output: &mut Producer, mode: Mode, stride: usize) -> Result<bool> {
        let mut ready = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one live pollfd, 60 ms maximum before checking cancellation.
        let n = unsafe { libc::poll(&mut ready, 1, 60) };
        if n == 0 {
            return Ok(false);
        }
        if n < 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(ready.revents & libc::POLLIN != 0, "Camera disconnected");
        let mut b = Buffer::new(0);
        if let Err(e) = request::<17, _>(self.file, &mut b) {
            if e.kind() == io::ErrorKind::WouldBlock {
                return Ok(false);
            }
            return Err(e.into());
        }
        let map = self
            .maps
            .get(b.index as usize)
            .context("Camera returned an unexpected buffer")?;
        ensure!(
            b.kind == VIDEO && b.memory == MMAP && b.used as usize <= map.len,
            "Invalid video length"
        );
        let valid = b.flags & 0x40 == 0 && b.used != 0;
        if valid && output.needed() {
            // SAFETY: DQBUF gave ownership of the validated region to this
            // worker. No reference escapes past the next QBUF.
            let bytes = unsafe { std::slice::from_raw_parts(map.address.cast(), b.used as usize) };
            output.image(mode, stride, bytes)?;
        }
        request::<15, _>(self.file, &mut Buffer::new(b.index))?;
        Ok(valid)
    }
}
// Save and restore stream format/timing, independent of brightness, focus,
// and other deliberate changes made in the editor while previewing.
struct FormatGuard<'a> {
    file: &'a File,
    previous: FormatBlock,
    timing: [u32; 51],
    changed: bool,
}
impl Drop for FormatGuard<'_> {
    fn drop(&mut self) {
        if self.changed && request::<5, _>(self.file, &mut self.previous).is_ok() {
            let _ = request::<22, _>(self.file, &mut self.timing);
        }
    }
}
pub(super) fn run(device: Device, selection: &Selection<'_>, output: &mut Producer) -> Result<()> {
    let file = selection.pinned(|| verified_file(&device))?;
    let mut guard = FormatGuard {
        file: &file,
        previous: FormatBlock::new(),
        timing: [0; 51],
        changed: false,
    };
    guard.timing[0] = VIDEO;
    request::<4, _>(&file, &mut guard.previous)?;
    request::<21, _>(&file, &mut guard.timing)?;
    output.offer(enumerate(&file))?;
    while let Some(mode) = output.desired() {
        selection.check()?;
        let mut config = FormatBlock::new();
        let code = match mode.format {
            Format::Mjpeg => MJPEG,
            Format::Yuy2 => YUY2,
        };
        let size = [mode.width, mode.height, code];
        config.pixels()[..3].copy_from_slice(&size);
        request::<5, _>(&file, &mut config)
            .context("Camera busy. Close other video applications and try again.")?;
        guard.changed = true;
        ensure!(
            config.kind == VIDEO && config.pixels()[..3] == size,
            "Camera changed format"
        );
        let stride = (config.pixels()[4] as usize).max(mode.bytes() / mode.height as usize);
        let mut rate = [0u32; 51];
        rate[0] = VIDEO;
        rate[3] = mode.den;
        rate[4] = mode.num;
        request::<22, _>(&file, &mut rate)?;
        ensure!(
            rate[3] > 0
                && u64::from(rate[4]) * u64::from(mode.den)
                    == u64::from(rate[3]) * u64::from(mode.num),
            "Camera declined the requested frame rate"
        );
        let queue = Queue::new(&file)?;
        let mut last = Instant::now();
        while output.desired() == Some(mode) {
            if queue.next(output, mode, stride)? {
                last = Instant::now();
            }
            ensure!(
                last.elapsed() < Duration::from_secs(6),
                "No video frames. Check camera access."
            );
        }
    }
    Ok(())
}
