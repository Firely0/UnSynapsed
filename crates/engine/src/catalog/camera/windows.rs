//! Windows Kernel Streaming filter properties (ksmedia.h). Use the camera
//! interface class so a Kiyo microphone cannot be the target of an edit.
use super::{Dial, Driver, Property, Unit, extension::Extension, known};
use anyhow::{Context, Result, ensure};
use std::{fs::File, io, os::windows::io::AsRawHandle, ptr};
use windows_sys::Win32::{Media::KernelStreaming::*, System::IO::DeviceIoControl};

pub(super) fn devices() -> Result<Vec<(u16, String)>> {
    super::super::usb_windows::interfaces(&KSCATEGORY_VIDEO_CAMERA, known)
}

pub(super) fn open(pid: u16, path: String) -> Result<impl Driver> {
    Camera::open(path, Extension::for_pid(pid)?)
}

pub(super) fn firmware(path: String, xu: Extension, query: [u8; 8]) -> Result<[u8; 8]> {
    Camera::open(path, xu)?.exchange(query)
}

struct Camera(File, Extension);

// Only accept a single UVC extension node with the declared GUID and both
// selector directions. No driver installation, filter graph or video stream.
fn node(xu: Extension, id: u32, selector: u8, flags: u32) -> KSNODEPROPERTY {
    let mut req = KSNODEPROPERTY {
        NodeId: id,
        ..Default::default()
    };
    req.Property.Anonymous.Anonymous = KSIDENTIFIER_0_0 {
        Set: windows_sys::core::GUID::from_u128(xu.guid()),
        Id: selector.into(),
        Flags: KSPROPERTY_TYPE_TOPOLOGY | flags,
    };
    req
}
impl Camera {
    fn open(path: String, xu: Extension) -> Result<Self> {
        Ok(Self(File::options().read(true).write(true).open(path)?, xu))
    }

    fn request_data<T>(&self, request: &T, buf: &mut [u8]) -> Result<usize> {
        let mut used = 0;
        // SAFETY: only KSIDENTIFIER and KSNODEPROPERTY with the SDK layout
        // are passed here. Windows borrows both buffers synchronously.
        let ok = unsafe {
            DeviceIoControl(
                self.0.as_raw_handle(),
                IOCTL_KS_PROPERTY,
                ptr::from_ref(request).cast(),
                size_of_val(request) as u32,
                buf.as_mut_ptr().cast(),
                buf.len().try_into()?,
                &mut used,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error()).context("Camera extension unavailable");
        }
        ensure!(
            used as usize <= buf.len(),
            "Truncated camera extension response"
        );
        Ok(used as usize)
    }
    fn extension_id(&self, xu: Extension) -> Result<u32> {
        let (set, get) = xu.selectors();
        let mut request = KSIDENTIFIER::default();
        request.Anonymous.Anonymous = KSIDENTIFIER_0_0 {
            Set: KSPROPSETID_Topology,
            Id: KSPROPERTY_TOPOLOGY_NODES as u32,
            Flags: KSPROPERTY_TYPE_GET,
        };
        let mut buffer = [0; 8 + 16 * 128];
        let n = self.request_data(&request, &mut buffer)?;
        ensure!(n >= 8, "Missing camera topology");
        let size = u32::from_le_bytes(buffer[..4].try_into()?) as usize;
        let count = u32::from_le_bytes(buffer[4..8].try_into()?) as usize;
        ensure!(
            size <= n && count <= 128 && size == count * 16 + 8,
            "Invalid camera topology"
        );
        let mut found = None;
        for (idx, bytes) in buffer[8..size].chunks_exact(16).enumerate() {
            let kind = KSNODETYPE_DEV_SPECIFIC;
            if bytes[..4] != kind.data1.to_le_bytes()
                || bytes[4..6] != kind.data2.to_le_bytes()
                || bytes[6..8] != kind.data3.to_le_bytes()
                || bytes[8..] != kind.data4
            {
                continue;
            }
            let id = idx as u32;
            let mut info = [0u8; 128];
            let Ok(n) = self.request_data(&node(xu, id, 0, KSPROPERTY_TYPE_GET), &mut info) else {
                continue;
            };
            if n < 18 || info[..16] != xu.bytes() || info[16] < set.max(get) {
                continue;
            }
            let supported = |sel, kind| {
                let mut flags = [0; 4];
                self.request_data(&node(xu, id, sel, KSPROPERTY_TYPE_BASICSUPPORT), &mut flags)
                    .ok()
                    == Some(4)
                    && u32::from_le_bytes(flags) & kind != 0
            };
            if supported(set, KSPROPERTY_TYPE_SET) && supported(get, KSPROPERTY_TYPE_GET) {
                ensure!(found.is_none(), "Ambiguous camera extension");
                found = Some(id);
            }
        }
        found.context("Camera does not expose the expected extension")
    }

    fn exchange_xu(&self, mut packet: [u8; 8]) -> Result<[u8; 8]> {
        let xu = self.1;
        let id = self.extension_id(xu)?;
        let (set, get) = xu.selectors();
        self.request_data(&node(xu, id, set, KSPROPERTY_TYPE_SET), &mut packet)?;
        std::thread::sleep(std::time::Duration::from_millis(10));
        let mut reply = [0xff; 8];
        ensure!(
            self.request_data(&node(xu, id, get, KSPROPERTY_TYPE_GET), &mut reply)? == 8,
            "Incomplete camera response"
        );
        Ok(reply)
    }
}

const MANUAL: u32 = KSPROPERTY_VIDEOPROCAMP_FLAGS_MANUAL as u32;

fn request(property: Property, operation: u32) -> KSPROPERTY_VIDEOPROCAMP_S {
    // CameraControl and VideoProcAmp use identical KSPROPERTY / LONG /
    // flags structures. Only the property set and selector differ.
    const _: () =
        assert!(size_of::<KSPROPERTY_CAMERACONTROL_S>() == size_of::<KSPROPERTY_VIDEOPROCAMP_S>());
    let (set, id) = match property {
        Property::LowLight => (
            PROPSETID_VIDCAP_CAMERACONTROL,
            KSPROPERTY_CAMERACONTROL_AUTO_EXPOSURE_PRIORITY,
        ),
        Property::Focus => (
            PROPSETID_VIDCAP_CAMERACONTROL,
            KSPROPERTY_CAMERACONTROL_FOCUS,
        ),
        Property::Exposure => (
            PROPSETID_VIDCAP_CAMERACONTROL,
            KSPROPERTY_CAMERACONTROL_EXPOSURE,
        ),
        Property::Pan => (PROPSETID_VIDCAP_CAMERACONTROL, KSPROPERTY_CAMERACONTROL_PAN),
        Property::Tilt => (
            PROPSETID_VIDCAP_CAMERACONTROL,
            KSPROPERTY_CAMERACONTROL_TILT,
        ),
        Property::Zoom => (
            PROPSETID_VIDCAP_CAMERACONTROL,
            KSPROPERTY_CAMERACONTROL_ZOOM,
        ),
        p => (
            PROPSETID_VIDCAP_VIDEOPROCAMP,
            match p {
                Property::Brightness => KSPROPERTY_VIDEOPROCAMP_BRIGHTNESS,
                Property::Contrast => KSPROPERTY_VIDEOPROCAMP_CONTRAST,
                Property::Saturation => KSPROPERTY_VIDEOPROCAMP_SATURATION,
                Property::Balance => KSPROPERTY_VIDEOPROCAMP_WHITEBALANCE,
                Property::Sharpness => KSPROPERTY_VIDEOPROCAMP_SHARPNESS,
                Property::Gain => KSPROPERTY_VIDEOPROCAMP_GAIN,
                Property::Flicker => KSPROPERTY_VIDEOPROCAMP_POWERLINE_FREQUENCY,
                _ => unreachable!("not a Windows camera property"),
            },
        ),
    };
    let mut request = KSPROPERTY_VIDEOPROCAMP_S::default();
    request.Property.Anonymous.Anonymous = KSIDENTIFIER_0_0 {
        Set: set,
        Id: id as u32,
        Flags: operation,
    };
    request
}

// Basic support returns a description and one or more member lists. Require
// the first list to describe one stepped LONG range. Extra space accommodates
// a trailing default-value list, which is irrelevant to a live adjustment.
#[repr(C)]
#[derive(Default)]
struct Support {
    description: KSPROPERTY_DESCRIPTION,
    members: KSPROPERTY_MEMBERSHEADER,
    range: KSPROPERTY_STEPPING_LONG,
    extra: [u32; 32],
}

impl Support {
    fn range(&self, bytes: u32, property: Property) -> Result<Dial> {
        let flags = KSPROPERTY_TYPE_GET | KSPROPERTY_TYPE_SET;
        let desc = self.description;
        ensure!(
            desc.DescriptionSize >= std::mem::offset_of!(Support, extra) as u32
                && desc.DescriptionSize <= bytes
                && desc.AccessFlags & flags == flags
                && desc.MembersListCount > 0
                && self.members.MembersFlags == KSPROPERTY_MEMBER_STEPPEDRANGES
                && self.members.MembersSize == size_of_val(&self.range) as u32
                && self.members.MembersCount == 1,
            "Camera did not report a writable range"
        );
        // SAFETY: the checked member is KSPROPERTY_STEPPING_LONG. VideoProcAmp
        // values are LONG, so read the signed pair in the bounds union.
        let bounds = unsafe { self.range.Bounds.Anonymous1 };
        let unit = match property {
            Property::Pan | Property::Tilt => Unit::Degrees,
            Property::Exposure => Unit::Stops,
            _ => Unit::Native,
        };
        let d = Dial {
            min: bounds.SignedMinimum,
            max: bounds.SignedMaximum,
            step: self.range.SteppingDelta.try_into()?,
            value: bounds.SignedMinimum,
            auto: None,
            unit,
        };
        ensure!(d.valid(property), "Unexpected camera range");
        Ok(d)
    }
}

// KSPROPERTY_TYPE_DEFAULTVALUES returns a description and explicitly
// marked members. Accept exactly one LONG value, never a range endpoint.
#[repr(C)]
#[derive(Default)]
struct DefaultValue {
    description: KSPROPERTY_DESCRIPTION,
    members: KSPROPERTY_MEMBERSHEADER,
    value: i32,
}
impl DefaultValue {
    fn single(&self, bytes: u32) -> Option<i32> {
        let min = std::mem::offset_of!(Self, value) as u32 + 4;
        (self.description.DescriptionSize >= min
            && self.description.DescriptionSize <= bytes
            && bytes as usize <= size_of_val(self)
            && self.description.MembersListCount == 1
            && self.members.MembersFlags == KSPROPERTY_MEMBER_VALUES
            && self.members.Flags == KSPROPERTY_MEMBER_FLAG_DEFAULT
            && self.members.MembersCount == 1
            && self.members.MembersSize == 4)
            .then_some(self.value)
    }
}

enum Data<'a> {
    Support(&'a mut Support),
    DefaultValue(&'a mut DefaultValue),
    Setting(&'a mut KSPROPERTY_VIDEOPROCAMP_S),
}

impl Camera {
    fn transfer(&self, request: &KSPROPERTY_VIDEOPROCAMP_S, data: Data<'_>) -> Result<u32> {
        let (output, len) = match data {
            Data::Support(s) => (ptr::from_mut(s).cast(), size_of_val(s)),
            Data::DefaultValue(s) => (ptr::from_mut(s).cast(), size_of_val(s)),
            Data::Setting(s) => (ptr::from_mut(s).cast(), size_of_val(s)),
        };
        let mut returned = 0;
        // SAFETY: IOCTL_KS_PROPERTY takes its property data in the output
        // buffer even for SET. Both buffers have the SDK layout, allow only
        // integer data, and remain live for this synchronous call.
        let ok = unsafe {
            DeviceIoControl(
                self.0.as_raw_handle(),
                IOCTL_KS_PROPERTY,
                ptr::from_ref(request).cast(),
                size_of_val(request) as u32,
                output,
                len as u32,
                &mut returned,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error()).context("Camera property request failed");
        }
        ensure!(returned <= len as u32, "Invalid camera reply size");
        Ok(returned)
    }
}

const AUTO: u32 = KSPROPERTY_VIDEOPROCAMP_FLAGS_AUTO as u32;
fn value(
    property: Property,
    mut d: Dial,
    data: KSPROPERTY_VIDEOPROCAMP_S,
    bytes: u32,
) -> Result<Dial> {
    ensure!(
        bytes == size_of_val(&data) as u32 && data.Capabilities & MANUAL != 0,
        "Camera property cannot be set manually"
    );
    if property.automatic() && data.Capabilities & AUTO != 0 {
        ensure!(
            matches!(data.Flags, MANUAL | AUTO),
            "Unsupported camera mode"
        );
        d.auto = Some(data.Flags == AUTO);
    } else {
        ensure!(
            data.Flags == MANUAL,
            "Camera property managed automatically"
        );
    }
    d.value = data.Value;
    ensure!(d.valid(property), "Invalid camera value");
    Ok(d)
}

impl Driver for Camera {
    fn exchange(&self, packet: [u8; 8]) -> Result<[u8; 8]> {
        self.exchange_xu(packet)
    }

    fn read(&self, property: Property) -> Result<Dial> {
        let mut support = Support::default();
        let bytes = self.transfer(
            &request(property, KSPROPERTY_TYPE_BASICSUPPORT),
            Data::Support(&mut support),
        )?;
        let range = support.range(bytes, property)?;
        let get = request(property, KSPROPERTY_TYPE_GET);
        let mut data = get;
        let bytes = self.transfer(&get, Data::Setting(&mut data))?;
        value(property, range, data, bytes)
    }
    fn manual_default(&self, property: Property, _before: Dial) -> Option<i32> {
        let mut reply = DefaultValue::default();
        let bytes = self
            .transfer(
                &request(property, KSPROPERTY_TYPE_DEFAULTVALUES),
                Data::DefaultValue(&mut reply),
            )
            .ok()?;
        reply.single(bytes)
    }
    fn write(&self, property: Property, value: Dial) -> Result<()> {
        let mut set = request(property, KSPROPERTY_TYPE_SET);
        set.Flags = if value.auto == Some(true) {
            AUTO
        } else {
            MANUAL
        };
        set.Value = value.value;
        let mut data = set;
        self.transfer(&set, Data::Setting(&mut data))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_properties_preserve_guid_node_and_direction() {
        for (xu, set, get) in [
            (Extension::Image, 1, 2),
            (Extension::V2Pro, 1, 1),
            (Extension::V2X, 5, 5),
        ] {
            for (sel, flags) in [(set, KSPROPERTY_TYPE_SET), (get, KSPROPERTY_TYPE_GET)] {
                let request = node(xu, 12, sel, flags);
                assert_eq!(request.NodeId, 12);
                // SAFETY: node initializes this exact union field.
                let property = unsafe { request.Property.Anonymous.Anonymous };
                assert_eq!(property.Id, u32::from(sel));
                assert_eq!(property.Flags, KSPROPERTY_TYPE_TOPOLOGY | flags);
                assert_eq!(property.Set.data1.to_le_bytes(), xu.bytes()[..4]);
                assert_eq!(property.Set.data2.to_le_bytes(), xu.bytes()[4..6]);
                assert_eq!(property.Set.data3.to_le_bytes(), xu.bytes()[6..8]);
                assert_eq!(property.Set.data4, xu.bytes()[8..]);
            }
        }
    }

    #[test]
    fn camera_defaults_require_one_complete_explicit_value() {
        let mut d = DefaultValue::default();
        let n = std::mem::offset_of!(DefaultValue, value) as u32 + 4;
        d.description.DescriptionSize = n;
        d.description.MembersListCount = 1;
        d.members.MembersFlags = KSPROPERTY_MEMBER_VALUES;
        d.members.Flags = KSPROPERTY_MEMBER_FLAG_DEFAULT;
        d.members.MembersCount = 1;
        d.members.MembersSize = 4;
        d.value = -5;
        assert_eq!(d.single(n), Some(-5));
        assert_eq!(d.single(n - 1), None);
        d.members.Flags = 0;
        assert_eq!(d.single(n), None);
        d.members.Flags = KSPROPERTY_MEMBER_FLAG_DEFAULT;
        d.members.MembersFlags = KSPROPERTY_MEMBER_RANGES;
        assert_eq!(d.single(n), None);
        d.members.MembersFlags = KSPROPERTY_MEMBER_VALUES;
        d.members.MembersCount = 2;
        assert_eq!(d.single(n), None);
        d.members.MembersCount = 1;
        d.description.MembersListCount = 2;
        assert_eq!(d.single(n), None);
    }

    #[test]
    fn checks_live_range_access_and_manual_flags() {
        let mut support = Support::default();
        let bytes = std::mem::offset_of!(Support, extra) as u32;
        support.description.DescriptionSize = bytes;
        support.description.MembersListCount = 1;
        support.description.AccessFlags = KSPROPERTY_TYPE_GET | KSPROPERTY_TYPE_SET;
        support.members.MembersFlags = KSPROPERTY_MEMBER_STEPPEDRANGES;
        support.members.MembersSize = size_of_val(&support.range) as u32;
        support.members.MembersCount = 1;
        support.range.SteppingDelta = 1;
        support.range.Bounds.Anonymous1 = KSPROPERTY_BOUNDS_LONG_0 {
            SignedMinimum: 0,
            SignedMaximum: 255,
        };
        support.range(bytes, Property::Saturation).unwrap();
        assert!(support.range(bytes - 1, Property::Saturation).is_err());
        support.range.SteppingDelta = 2;
        assert!(support.range(bytes, Property::Saturation).is_err());
        support.range.SteppingDelta = 1;
        support.description.AccessFlags = KSPROPERTY_TYPE_GET;
        assert!(support.range(bytes, Property::Saturation).is_err());

        let mut data = request(Property::Saturation, KSPROPERTY_TYPE_GET);
        let len = size_of_val(&data) as u32;
        data.Value = 200;
        data.Flags = MANUAL;
        data.Capabilities = MANUAL;
        assert_eq!(
            value(Property::Saturation, Dial::level(0), data, len)
                .unwrap()
                .value,
            200
        );
        assert!(value(Property::Saturation, Dial::level(0), data, len - 1).is_err());
        data.Flags = KSPROPERTY_VIDEOPROCAMP_FLAGS_AUTO as u32;
        assert!(value(Property::Saturation, Dial::level(0), data, len).is_err());
        data.Flags = MANUAL;
        data.Value = -1;
        assert!(value(Property::Saturation, Dial::level(0), data, len).is_err());
    }
}
