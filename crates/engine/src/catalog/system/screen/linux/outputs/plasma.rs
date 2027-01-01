//! Plasma's configuration is a change set. Only submit a mode for the
//! chosen output. In particular, do not send new scale, VRR, HDR, priority,
//! brightness, profile or position values.
//! <https://wayland.app/protocols/kde-output-management-v2>
use super::*;
use base64::prelude::*;
use wayland_client::{WEnum, event_created_child};
use wayland_protocols_plasma::{
    output_device::v2::client::{
        kde_output_device_mode_v2::{self as mode, KdeOutputDeviceModeV2 as Timing},
        kde_output_device_v2::{self as device, KdeOutputDeviceV2},
    },
    output_management::v2::client::{
        kde_output_configuration_v2::{self as config, KdeOutputConfigurationV2 as Config},
        kde_output_management_v2::KdeOutputManagementV2,
    },
};
pub(super) type Manager = KdeOutputManagementV2;
pub(super) type Device = KdeOutputDeviceV2;
wayland_client::delegate_noop!(State: ignore Manager);

impl Dispatch<Device, ()> for State {
    fn event(
        s: &mut Self,
        device: &Device,
        event: device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = s.outputs.get_mut(&device.id()) else {
            s.invalid = true;
            return;
        };
        o.done = false;
        match event {
            device::Event::Name { name } => o.head.name = name,
            device::Event::Geometry {
                x,
                y,
                make,
                model,
                transform,
                ..
            } => {
                o.head.position = Some((x, y));
                o.head.transform = Some(transform);
                o.head.make = make;
                o.head.model = model;
            }
            device::Event::Uuid { uuid } => o.head.serial = uuid,
            device::Event::Edid { raw } if !raw.is_empty() => {
                let id = if raw.len() <= 16384 {
                    BASE64_STANDARD
                        .decode(raw)
                        .ok()
                        .and_then(|bytes| bytes.get(..128)?.try_into().ok())
                } else {
                    None
                };
                // Never fall back to a weaker identity for a malformed EDID.
                o.head.edid = Some(id.unwrap_or([0; 128]));
            }
            device::Event::Scale { factor } => o.head.scale = Some(factor),
            device::Event::VrrPolicy {
                vrr_policy: WEnum::Value(v),
            } => o.head.adaptive = Some(v as u32),
            device::Event::Enabled { enabled } => o.head.enabled = Some(enabled != 0),
            device::Event::Mode { mode } if o.modes.len() < 2048 => {
                o.modes.insert(mode.id(), Mode::default());
            }
            device::Event::Mode { .. } => s.invalid = true,
            device::Event::CurrentMode { mode } => o.current = Some(mode.id()),
            device::Event::Done => o.done = true,
            _ => {}
        }
    }
    event_created_child!(State,Device,[device::EVT_MODE_OPCODE=>(Timing,())]);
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
        match event {
            mode::Event::Size { width, height } => s.mode(mode.id(), |m| m.size = (width, height)),
            mode::Event::Refresh { refresh } => s.mode(mode.id(), |m| m.refresh = refresh),
            mode::Event::Removed => s.invalid = true,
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
        s.response = Some(matches!(event, config::Event::Applied));
    }
}

pub(super) async fn change(q: &mut Desktop, head: &ObjectId, target: &ObjectId) -> Result<()> {
    let output = Device::from_id(&q.bus, head.clone())?;
    let mode = Timing::from_id(&q.bus, target.clone())?;
    let manager = q.state.plasma.as_ref().context(CHANGED)?;
    let config = manager.create_configuration(&q.handle(), ());
    config.mode(&output, &mode);
    config.apply();
    respond(q).await
}
