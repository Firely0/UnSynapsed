//! Layla command mode, on the same authenticated product route as the battery.
//! The device worker owns the original handle until Stop, including after
//! a radio failure. Never send a restore to a newly discovered pod.
use super::Shared;
use super::{
    Channel,
    accessory::{response, transaction},
    shared,
};
use crate::catalog::onboard::pod::PID;
use anyhow::{Result, bail, ensure};
use std::{rc::Rc, time::Instant};
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InputId {
    #[cfg(any(windows, test, target_os = "macos"))]
    Container([u8; 16]),
    #[cfg(any(target_os = "linux", test))]
    Address([u8; 6]),
    #[cfg(any(target_os = "macos", test))]
    Serial([u8; 32]),
}
impl std::fmt::Debug for InputId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pod")
    }
}
impl InputId {
    #[cfg(unix)]
    pub fn unit(self) -> crate::catalog::units::Unit {
        let bytes: &[u8] = match &self {
            #[cfg(any(target_os = "macos", test))]
            Self::Container(b) => b,
            #[cfg(any(target_os = "linux", test))]
            Self::Address(b) => b,
            #[cfg(any(target_os = "macos", test))]
            Self::Serial(b) => b,
        };
        crate::catalog::units::Unit::paired(PID, bytes)
    }
    fn valid(self) -> bool {
        match self {
            #[cfg(any(windows, test, target_os = "macos"))]
            Self::Container(id) => id != [0; 16],
            #[cfg(any(target_os = "linux", test))]
            Self::Address(v) => v != [0; 6] && v != [255; 6],
            #[cfg(any(target_os = "macos", test))]
            Self::Serial(v) => v != [0; 32],
        }
    }
    #[cfg(any(target_os = "linux", test))]
    pub fn address(id: &str) -> Result<Self> {
        let Some(bytes) = super::address_bytes(id) else {
            bail!("Missing the Pod’s Bluetooth address")
        };
        Ok(Self::Address(bytes))
    }
    #[cfg(any(target_os = "macos", test))]
    pub fn serial(text: &str) -> Result<Self> {
        if matches!(text.as_bytes(),[_,_,_,_,_,_,_,_,b'-',_,_,_,_,b'-',_,_,_,_,b'-',_,_,_,_,b'-',rest @ ..] if rest.len()==12)
        {
            let hex = text.replace('-', "");
            ensure!(
                hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid Bluetooth identifier"
            );
            let id = Self::Container(u128::from_str_radix(&hex, 16)?.to_be_bytes());
            ensure!(id.valid(), "Empty Bluetooth identifier");
            return Ok(id);
        }
        ensure!(
            (6..=32).contains(&text.len())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
                && text.as_bytes().windows(2).any(|v| v[0] != v[1]),
            "Control Pod serial unavailable"
        );
        let mut id = [0; 32];
        id[..text.len()].copy_from_slice(text.as_bytes());
        Ok(Self::Serial(id))
    }
}

const NORMAL: [u8; 2] = [5, 1];
const PLAYBACK: [u8; 2] = [5, 0];

fn read(io: &dyn Channel) -> Result<[u8; 2]> {
    let tx = transaction();
    io.send(&[tx, 0, 0, 0, 1, 0x82, 0, 0])?;
    let packet = response(io, tx)?;
    ensure!(
        packet.len() == 10 && packet[1..4] == [0, 0, 2],
        "Invalid Control Pod mode reply"
    );
    Ok([packet[8], packet[9]])
}

fn send(io: &dyn Channel, mode: [u8; 2]) -> Result<()> {
    let tx = transaction();
    io.send(&[tx, 0, 0, 2, 1, 2, 0, 0, mode[0], mode[1]])?;
    let packet = response(io, tx)?;
    ensure!(
        (packet.len() == 8 && packet[1..4] == [0, 0, 0])
            || (packet.len() == 10 && packet[1..4] == [0, 0, 2] && packet[8..] == mode),
        "Unexpected Control Pod acknowledgement"
    );
    Ok(())
}
fn set(io: &dyn Channel, mode: [u8; 2]) -> Result<()> {
    send(io, mode)?;
    ensure!(read(io)? == mode, "Control Pod mode was not confirmed");
    Ok(())
}

fn restore(io: &dyn Channel) -> Result<()> {
    match read(io)? {
        NORMAL => Ok(()),
        PLAYBACK => set(io, NORMAL),
        _ => bail!("Another controller changed the Control Pod mode. Its setting was left intact."),
    }
}

fn enter(io: &dyn Channel, input: InputId, service: InputId, deadline: Instant) -> Result<()> {
    ensure!(
        input == service && input.valid(),
        "The input and Bluetooth service belong to different devices."
    );
    ensure!(
        read(io)? == NORMAL,
        "Return the Control Pod to command mode, close other controllers and try again."
    );
    ensure!(Instant::now() < deadline, "Control Pod setup expired");
    if let Err(e) = set(io, PLAYBACK) {
        if let Err(undo) = restore(io) {
            bail!("{e:#}. Could not confirm the original Control Pod mode. {undo:#}")
        }
        return Err(e);
    }
    Ok(())
}

pub struct Playback(Option<Shared>);
impl Playback {
    pub fn start(input: InputId, deadline: Instant) -> Result<Self> {
        let (io, access) = shared(PID)?;
        ensure!(
            io.product(super::Family::Pod)? == PID,
            "Unexpected Control Pod identity"
        );
        let service = io.pod_identity(input)?;
        enter(io.as_ref(), input, service, deadline)?;
        Ok(Self(Some((io, access))))
    }
    pub fn verify(&self) -> Result<()> {
        let Some((io, _)) = &self.0 else {
            bail!("Control Pod session ended")
        };
        ensure!(read(io.as_ref())? == PLAYBACK, "Control Pod mode changed.");
        Ok(())
    }
    pub fn finish(&mut self) -> Result<()> {
        if let Some((io, _access)) = self.0.take() {
            restore(io.as_ref())?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Pairing,
    Audio,
}
impl Destination {
    fn bytes(self) -> [u8; 2] {
        match self {
            Self::Pairing => [5, 2],
            Self::Audio => [0, 0],
        }
    }
    pub fn action(self) -> &'static str {
        match self {
            Self::Pairing => "Activate pairing mode",
            Self::Audio => "Toggle to Audio mode",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Pairing => "Pair new device",
            Self::Audio => "Audio mode",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Self::Pairing => {
                "In Command mode, hold the Source button for 4 seconds. The indicator flashes magenta while pairing."
            }
            Self::Audio => {
                "Triple-press the Source button to switch between Command and Audio modes."
            }
        }
    }
    pub fn sent(self) -> &'static str {
        match self {
            Self::Pairing => {
                "Pairing requested. Connect the Pod from Bluetooth settings while the indicator flashes magenta."
            }
            Self::Audio => "Audio mode requested. Triple-press Source to return to Command mode.",
        }
    }

    // Use only the connection already checked on the page. A scan or a
    // reconnect cannot turn an old confirmation into a new target.
    pub fn execute(self, current: &mut crate::catalog::Session, deadline: Instant) -> Result<()> {
        use crate::catalog::{Control, SpecialSession};
        let Some(SpecialSession::Bluetooth(pod)) = current.1.as_ref() else {
            bail!("Refresh the Control Pod first.")
        };
        ensure!(
            pod.pid == PID && pod.initial.iter().any(|(c, _)| *c == Control::PodBattery),
            "Read the paired Control Pod first."
        );
        let (io, _access) = shared(PID)?;
        ensure!(
            Rc::ptr_eq(&io, &pod.connection),
            "The Bluetooth connection changed. Scan again."
        );
        ensure!(
            io.product(super::Family::Pod)? == PID,
            "The Bluetooth device changed."
        );
        current.1.take();
        self.request(io.as_ref(), deadline)
    }
    fn request(self, io: &dyn Channel, deadline: Instant) -> Result<()> {
        ensure!(
            read(io)? == NORMAL,
            "Return to Command mode and stop playback before switching the Control Pod."
        );
        ensure!(
            Instant::now() < deadline,
            "The request expired. Confirm again."
        );
        // Either action can disconnect GATT. Never retry, reconnect, or
        // send a cleanup write to a Pod that may already be in a new mode.
        send(io, self.bytes()).map_err(|e| {
            anyhow::anyhow!(
                "No confirmation from the Pod. Check its indicator before trying again. {e:#}"
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::Stream;
    use super::*;
    use std::{cell::Cell, time::Duration};
    #[derive(Default)]
    struct Radio {
        stream: Stream,
        state: Cell<[u8; 2]>,
        reply: Cell<Option<Vec<u8>>>,
        writes: Cell<usize>,
        lose_ack: Cell<bool>,
        wrong_tx: Cell<bool>,
    }
    impl Channel for Radio {
        fn stream(&self) -> &Stream {
            &self.stream
        }

        fn transmit(&self, data: &[u8]) -> Result<()> {
            let mut reply = vec![data[0], 0, 0, 0, 0, 0, 0, 2];
            match data {
                [_, 0, 0, 0, 1, 0x82, 0, 0] => {
                    reply[3] = 2;
                    reply.extend(self.state.get());
                }
                [_, 0, 0, 2, 1, 2, 0, 0, a, b] if matches!((*a, *b), (5, 0..=2) | (0, 0)) => {
                    self.state.set([*a, *b]);
                    self.writes.set(self.writes.get() + 1);
                    if self.lose_ack.replace(false) {
                        return Ok(());
                    }
                }
                _ => panic!("Unexpected request {data:?}"),
            }
            if self.wrong_tx.replace(false) {
                reply[0] ^= 1;
            }
            self.reply.set(Some(reply));
            Ok(())
        }
        fn next_packet(&self) -> Result<Vec<u8>> {
            self.reply.take().ok_or_else(|| anyhow::anyhow!("No reply"))
        }
    }

    #[test]
    fn handoff_is_explicit_and_never_retries_or_restores_after_disconnect() -> Result<()> {
        let until = Instant::now() + Duration::from_secs(4);
        for destination in [Destination::Pairing, Destination::Audio] {
            let io = Radio::default();
            for mode in [PLAYBACK, [0, 0], [5, 2]] {
                io.state.set(mode);
                assert!(destination.request(&io, until).is_err());
            }
            io.state.set(NORMAL);
            assert!(destination.request(&io, Instant::now()).is_err());
            io.wrong_tx.set(true);
            assert!(destination.request(&io, until).is_err());
            assert_eq!(io.writes.get(), 0);
            destination.request(&io, until)?;
            assert_eq!(io.writes.get(), 1);
            assert_eq!(io.state.get(), destination.bytes());
            io.state.set(NORMAL);
            io.lose_ack.set(true);
            assert!(destination.request(&io, until).is_err());
            assert_eq!(io.writes.get(), 2);
            assert_eq!(io.state.get(), destination.bytes());
        }
        Ok(())
    }
    #[test]
    fn reject_absent_or_malformed_transport_identifiers() -> Result<()> {
        assert_eq!(
            InputId::address("01:23:ab:cd:EF:02")?,
            InputId::Address([1, 35, 171, 205, 239, 2])
        );
        for id in [
            "",
            "ABC",
            "ab:cd:ef:00:00:00:00",
            "00:00:00:00:00:00",
            "01:02:03:04:GH:06",
            "ff:ff:ff:ff:ff:ff",
        ] {
            assert!(InputId::address(id).is_err())
        }
        assert_eq!(
            InputId::serial("12345678-1234-abCD-1000-000000000000")?,
            InputId::Container(0x123456781234abcd1000000000000000u128.to_be_bytes())
        );
        assert!(InputId::serial("0000000000").is_err());
        assert!(InputId::serial("Razer Control Pod").is_err());
        assert_ne!(InputId::serial("AB0000")?, InputId::serial("AB0001")?);
        Ok(())
    }
    #[test]
    fn refuse_a_different_pod_an_uncertain_response_or_another_mode() {
        let io = Radio::default();
        let until = Instant::now() + Duration::from_secs(2);
        for current in [PLAYBACK, [5, 2], [0, 0]] {
            io.state.set(current);
            assert!(
                enter(
                    &io,
                    InputId::Container([1; 16]),
                    InputId::Container([1; 16]),
                    until
                )
                .is_err()
            );
        }
        io.state.set(NORMAL);
        assert!(
            enter(
                &io,
                InputId::Container([1; 16]),
                InputId::Container([2; 16]),
                until
            )
            .is_err()
        );
        assert!(
            enter(
                &io,
                InputId::Container([1; 16]),
                InputId::Container([1; 16]),
                Instant::now()
            )
            .is_err()
        );
        io.wrong_tx.set(true);
        assert!(
            enter(
                &io,
                InputId::Container([1; 16]),
                InputId::Container([1; 16]),
                until
            )
            .is_err()
        );
        assert_eq!(io.writes.get(), 0);
    }

    #[test]
    fn mode_is_temporary_even_if_the_acknowledgement_is_lost() -> Result<()> {
        for lost in [false, true] {
            let io = Radio::default();
            io.state.set(NORMAL);
            io.lose_ack.set(lost);
            let start = enter(
                &io,
                InputId::Container([1; 16]),
                InputId::Container([1; 16]),
                Instant::now() + Duration::from_secs(2),
            );
            if lost {
                assert!(start.is_err());
            } else {
                start?;
                assert_eq!(io.state.get(), PLAYBACK);
                restore(&io)?;
            }
            assert_eq!(io.state.get(), NORMAL);
            restore(&io)?;
            io.state.set([5, 2]);
            assert!(restore(&io).is_err());
            assert_eq!(io.writes.get(), 2);
        }
        Ok(())
    }
}
