//! A synthetic, already-owned lamp. The test observes the command queue.
//! No thread, desktop session, socket or hardware operation is created.
use super::*;
const _: () = assert!(unsynapsed_engine::TEST_SUPPORT);
pub(in crate::wifi) const MAC: [u8; 6] = [0x32, 0x12, 0x43, 0x65, 0x55, 0xaa];
pub fn fixture(pid: u16, id: u8) -> (Control, Receiver<Option<Action>>) {
    let (task, queue) = mpsc::channel();
    let mut mac = MAC;
    mac[5] = id;
    (
        Control {
            light: Light {
                pid,
                ip: Ipv4Addr::new(192, 168, 50, id),
                mac,
            },
            controls: Some(Controls {
                power: Some(true),
                kind: Some(1),
                chroma: Some(30),
                strip: (pid == room_lights::STRIP).then_some(96),
                ..Default::default()
            }),
            options: Options {
                bends: strip::Layout::split(48, 2),
                ..Default::default()
            },
            waiting: false,
            generation: shortcuts::generation(),
            instance: Instance::fresh(),
            ready_since: Instant::now(),
            screen: None,
            playing: None,
            link: Arc::default(),
            consent: Consent::default(),
            task: Some(task),
            receive: mpsc::channel().1,
            join: None,
        },
        queue,
    )
}
