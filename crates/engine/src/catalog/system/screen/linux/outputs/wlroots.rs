//! wlr-output-management requires every advertised head exactly once.
//! Keep the compositor's initial settings on the enabled heads, changing
//! only the chosen mode. Test the whole layout before applying the same
//! request against the same serial.
//! <https://wayland.app/protocols/wlr-output-management-unstable-v1>
use super::*;
use wayland_client::{WEnum, event_created_child};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1 as ConfigHead,
    zwlr_output_configuration_v1::{self as config, ZwlrOutputConfigurationV1 as Config},
    zwlr_output_head_v1::{self as head, ZwlrOutputHeadV1 as Device},
    zwlr_output_manager_v1::{self as manager, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self as mode, ZwlrOutputModeV1 as Timing},
};
pub(super) type Manager = ZwlrOutputManagerV1;
wayland_client::delegate_noop!(State: ignore ConfigHead);

impl Dispatch<Manager, ()> for State {
    fn event(
        s: &mut Self,
        _: &Manager,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            manager::Event::Head { head } => s.output(head.id()),
            manager::Event::Done { serial } => s.serial = Some(serial),
            manager::Event::Finished => s.invalid = true,
            _ => {}
        }
    }
    event_created_child!(State,Manager,[manager::EVT_HEAD_OPCODE=>(Device,())]);
}
impl Dispatch<Device, ()> for State {
    fn event(
        s: &mut Self,
        head: &Device,
        event: head::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = s.outputs.get_mut(&head.id()) else {
            s.invalid = true;
            return;
        };
        s.serial = None;
        match event {
            head::Event::Name { name } => o.head.name = name,
            head::Event::Make { make } => o.head.make = make,
            head::Event::Model { model } => o.head.model = model,
            head::Event::SerialNumber { serial_number } => o.head.serial = serial_number,
            head::Event::Enabled { enabled } => o.head.enabled = Some(enabled != 0),
            head::Event::Mode { mode } if o.modes.len() < 2048 => {
                o.modes.insert(mode.id(), Mode::default());
            }
            head::Event::Mode { .. } => s.invalid = true,
            head::Event::CurrentMode { mode } => o.current = Some(mode.id()),
            head::Event::Position { x, y } => o.head.position = Some((x, y)),
            head::Event::Transform {
                transform: WEnum::Value(t),
            } => o.head.transform = Some(t as i32),
            head::Event::Scale { scale } => o.head.scale = Some(scale),
            head::Event::AdaptiveSync {
                state: WEnum::Value(v),
            } => o.head.adaptive = Some(v as u32),
            head::Event::Finished => s.invalid = true,
            _ => {}
        }
    }
    event_created_child!(State,Device,[head::EVT_MODE_OPCODE=>(Timing,())]);
}
impl Dispatch<Timing, ()> for State {
    fn event(
        s: &mut Self,
        mode: &Timing,
        event: mode::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        s.serial = None;
        match event {
            mode::Event::Size { width, height } => s.mode(mode.id(), |m| m.size = (width, height)),
            mode::Event::Refresh { refresh } => s.mode(mode.id(), |m| m.refresh = refresh),
            mode::Event::Finished => s.invalid = true,
            _ => {}
        }
    }
}
impl Dispatch<Config, ()> for State {
    fn event(
        s: &mut Self,
        _: &Config,
        event: config::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        s.response = Some(matches!(event, config::Event::Succeeded));
    }
}

pub(super) async fn change(q: &mut Desktop, head: &ObjectId, target: &ObjectId) -> Result<()> {
    let serial = q.state.serial.context(CHANGED)?;
    let mode = Timing::from_id(&q.bus, target.clone())?;
    for verify in [true, false] {
        ensure!(q.state.serial == Some(serial) && !q.state.invalid, CHANGED);
        let manager = q.state.wlroots.as_ref().context(CHANGED)?;
        let config = manager.create_configuration(serial, &q.handle(), ());
        for (id, output) in &q.state.outputs {
            let device = Device::from_id(&q.bus, id.clone())?;
            if output.head.enabled.context(CHANGED)? {
                let request = config.enable_head(&device, &q.handle(), ());
                if id == head {
                    request.set_mode(&mode);
                }
            } else {
                config.disable_head(&device);
            }
        }
        if verify {
            config.test();
        } else {
            config.apply();
        }
        respond(q).await?;
        config.destroy();
        if verify {
            sync(q).await?;
        }
    }
    Ok(())
}
