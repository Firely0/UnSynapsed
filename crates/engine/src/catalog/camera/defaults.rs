//! Read-only previews for individual driver-reported defaults. No
//! factory-reset command, extension query, auto-mode switch or camera motion.
use super::{Control, Dial, Picture, Property, Value};
use crate::catalog::{
    Session, SpecialSession,
    units::{self, Unit},
};
use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preview {
    property: Property,
    before: Dial,
    after: Dial,
    control: Control,
    original: Value,
    draft: Value,
}

impl Preview {
    pub fn field(&self) -> Property {
        self.property
    }
    pub fn values(&self) -> (Dial, Dial) {
        (self.before, self.after)
    }
    pub fn control(&self) -> Control {
        self.control
    }

    /// Do not overwrite an unsent edit or graft a stale default onto
    /// another read. Sending the preview remains a separate editor action.
    pub fn stage(&self, current: Value, edit: &mut Option<Value>) -> bool {
        if current != self.original || *edit != Some(current) || self.original == self.draft {
            return false;
        }
        *edit = Some(self.draft);
        true
    }
}

fn replace(pic: &mut Picture, property: Property, value: Dial) -> Option<()> {
    use Property::*;
    match property {
        Brightness => pic.levels[0] = value.value.try_into().ok()?,
        Contrast => pic.levels[1] = value.value.try_into().ok()?,
        Saturation => pic.levels[2] = value.value.try_into().ok()?,
        Balance => pic.balance = value,
        Sharpness => pic.sharpness = Some(value.value.try_into().ok()?),
        Gain => pic.gain = Some(value.value.try_into().ok()?),
        _ => return None,
    }
    Some(())
}

fn preview(c: &super::Session, property: Property) -> Option<Preview> {
    use Property::*;
    if !matches!(
        property,
        Brightness | Contrast | Saturation | Balance | Sharpness | Gain | Focus | Exposure
    ) {
        return None;
    }
    let before = c.initial(property)?;
    if before.auto == Some(true) || !before.valid(property) {
        return None;
    }
    let value = c.driver.manual_default(property, before)?;
    let after = Dial { value, ..before };
    if !after.valid(property) || c.confirm(property, before).is_err() {
        return None;
    }
    let (target, original, draft) = if let Some(pic) = c.picture()
        && pic.parts().any(|(p, _)| p == property)
    {
        let mut new = pic;
        replace(&mut new, property, after)?;
        (Picture, Value::Picture(pic), Value::Picture(new))
    } else {
        (property, property.value(before), property.value(after))
    };
    target.accepts(c.pid(), original, draft).then_some(Preview {
        property,
        before,
        after,
        control: Control::Camera(target),
        original,
        draft,
    })
}

pub fn read(editor: &Session, unit: Unit) -> Result<Vec<Preview>> {
    let Some(SpecialSession::Camera(c)) = &editor.1 else {
        anyhow::bail!("Read the camera before editing");
    };
    ensure!(
        !crate::TEST_SUPPORT
            && !unit.bluetooth
            && c.pid() == unit.pid
            && super::supported(unit.pid),
        "Camera controls unavailable"
    );
    ensure!(units::unique_usb(unit.pid)? == unit, "Camera disconnected");
    let choices = c
        .initial
        .iter()
        .filter_map(|(p, _)| preview(c, *p))
        .collect();
    ensure!(units::unique_usb(unit.pid)? == unit, "Camera disconnected");
    Ok(choices)
}

#[cfg(test)]
mod tests {
    use super::super::{Driver, Framing};
    use super::*;

    struct Defaults {
        fields: Vec<(Property, Dial)>,
        value: i32,
    }
    impl Driver for Defaults {
        fn read(&self, p: Property) -> Result<Dial> {
            Ok(self.fields.iter().find(|(key, _)| *key == p).unwrap().1)
        }
        fn write(&self, _: Property, _: Dial) -> Result<()> {
            panic!("preview wrote to the camera")
        }
        fn manual_default(&self, p: Property, d: Dial) -> Option<i32> {
            assert!(matches!(p, Property::Brightness | Property::Focus));
            assert_ne!(d.auto, Some(true));
            Some(self.value)
        }
    }
    fn camera(value: i32) -> super::super::Session {
        let pid = 0xe0a;
        let Value::Optics(mut focus) = Property::Focus.draft(pid).unwrap() else {
            unreachable!()
        };
        focus.auto = Some(false);
        let fields: Vec<_> = Picture::draft(pid)
            .unwrap()
            .parts()
            .chain(Framing::draft(pid).unwrap().parts())
            .chain([(Property::Focus, focus)])
            .collect();
        super::super::Session {
            pid,
            driver: Box::new(Defaults {
                fields: fields.clone(),
                value,
            }),
            initial: fields,
            native_mirror: false,
        }
    }
    #[test]
    fn previews_only_one_verified_field_and_preserves_other_image_values() {
        let c = camera(32);
        let choice = preview(&c, Property::Brightness).unwrap();
        let original = c.picture().unwrap();
        let value = Value::Picture(original);
        let mut edit = Some(value);
        assert!(choice.stage(value, &mut edit));
        let mut expected = original;
        expected.levels[0] = 32;
        assert_eq!(edit, Some(Value::Picture(expected)));
        assert!(!choice.stage(value, &mut edit));
        assert!(!choice.stage(Value::Picture(expected), &mut edit));
        let focus = preview(&c, Property::Focus).unwrap();
        assert_eq!(focus.values().1.value, 32);
        assert_eq!(focus.values().1.auto, Some(false));
        assert_eq!(focus.control(), Control::Camera(Property::Focus));
    }
    #[test]
    fn reject_unknown_defaults_stale_reads_and_automatic_or_moving_properties() {
        let mut c = camera(999);
        for p in [
            Property::Brightness,
            Property::Focus,
            Property::Pan,
            Property::Zoom,
            Property::Tilt,
            Property::Balance,
            Property::Isp(super::super::Feature::Tracking),
        ] {
            assert!(preview(&c, p).is_none());
        }
        c.initial.last_mut().unwrap().1.auto = Some(true);
        assert!(preview(&c, Property::Focus).is_none());
        let mut stale = camera(34);
        stale.initial.last_mut().unwrap().1.value += 1;
        assert!(preview(&stale, Property::Focus).is_none());
        assert!(read(&Session::default(), Unit::new(0xe03, b"camera", 1)).is_err());
    }
}
