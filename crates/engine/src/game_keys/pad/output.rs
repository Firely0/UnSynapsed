//! Aggregate an entire sensor report before sending changes. Opposing directions
//! cancel, releasing one restores the other, and focus loss clears both ports.
#[cfg(target_os = "linux")]
use super::linux as device;
#[cfg(target_os = "macos")]
use super::macos as device;
#[cfg(windows)]
use super::windows as device;
use super::*;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// Controller uses XInput bit positions. Generic button 1 maps to bit 0.
    pub buttons: u32,
    pub triggers: [u8; 2],
    /// LX, LY, RX, RY for controller. X,Y,Z,Rx,Ry,Rz for joystick.
    pub axes: [i16; 6],
}
pub fn physical(model: u16, value: u16) -> u16 {
    if value == 0 {
        return 0;
    }
    let (start, end) = limits(model);
    let mm = if end == 36000 {
        u32::from(start) + (u32::from(value) * 21000 + 32767) / 65535
    } else {
        (u32::from(value) * 1000 + 819) / 1638
    };
    (mm.min(u32::from(end))) as u16
}
#[derive(Default)]
struct Aggregate {
    frame: Frame,
    motion: [i32; 6],
}
impl Aggregate {
    fn add(&mut self, dest: Destination, value: u8) {
        let v = i32::from(value);
        match dest {
            Destination::Button(n) => {
                if v != 0 {
                    self.frame.buttons |= 1 << (n - 1)
                }
            }
            Destination::Axis(d) => {
                let (rotation, dir) = d.vector();
                for (axis, sign) in dir.into_iter().enumerate() {
                    self.motion[axis + if rotation { 3 } else { 0 }] += i32::from(sign) * v;
                }
            }
            Destination::Controller(c) => {
                use Control::*;
                match c {
                    Lt => self.frame.triggers[0] = value,
                    Rt => self.frame.triggers[1] = value,
                    Ll => self.motion[0] -= v,
                    Lr => self.motion[0] += v,
                    Ld => self.motion[1] -= v,
                    Lu => self.motion[1] += v,
                    Rl => self.motion[2] -= v,
                    Rr => self.motion[2] += v,
                    Rd => self.motion[3] -= v,
                    Ru => self.motion[3] += v,
                    _ if v != 0 => self.frame.buttons |= u32::from(c.bit()),
                    _ => {}
                }
            }
        }
    }
    fn finish(mut self, port: Port) -> Frame {
        let limit = if port == Port::Joystick { 128 } else { 32768 };
        for (out, v) in self.frame.axes.iter_mut().zip(self.motion) {
            let v = v.clamp(-255, 255);
            *out = (v * if v < 0 { limit } else { limit - 1 }).div_euclid(255) as i16;
        }
        // A D-pad is a single hat, even if two keys change in one packet.
        if port == Port::Controller {
            for mask in [3, 12] {
                if self.frame.buttons & mask == mask {
                    self.frame.buttons &= !mask;
                }
            }
        }
        self.frame
    }
}
pub fn frame(model: u16, port: Port, rows: &[(u8, Mapping)], values: &[u16; 256]) -> Frame {
    with_buttons(model, port, rows, values, &[])
}

pub fn with_buttons(
    model: u16,
    port: Port,
    rows: &[(u8, Mapping)],
    values: &[u16; 256],
    buttons: &[Destination],
) -> Frame {
    let mut a = Aggregate::default();
    for &(scan, rule) in rows {
        let mm = physical(model, values[usize::from(scan)]);
        a.add(rule.target, rule.value(model, mm));
    }
    for &d in buttons {
        if d.port() == port
            && !d.analog()
            && !matches!(d, Destination::Button(i) if !(1..=24).contains(&i))
        {
            a.add(d, 255);
        }
    }
    a.finish(port)
}
pub struct Output {
    port: Port,
    model: u16,
    rows: Vec<(u8, Mapping)>,
    last: Frame,
    device: device::Device,
}
impl Output {
    pub fn open(
        model: u16,
        rows: impl Iterator<Item = (u8, Mapping)>,
        buttons: impl Iterator<Item = Destination>,
    ) -> Result<Vec<Self>> {
        let mut groups = BTreeMap::<Port, Vec<_>>::new();
        let mut extra = BTreeMap::<Port, Vec<_>>::new();
        for d in buttons {
            ensure!(!d.analog(), "Choose a digital button for this stage.");
            Mapping::new(model, d).validate(model)?;
            groups.entry(d.port()).or_default();
            extra.entry(d.port()).or_default().push(d);
        }
        for (scan, mapping) in rows {
            mapping.validate(model)?;
            groups
                .entry(mapping.target.port())
                .or_default()
                .push((scan, mapping));
        }
        groups
            .into_iter()
            .map(|(port, rows)| {
                let mut targets = extra.remove(&port).unwrap_or_default();
                targets.extend(rows.iter().map(|(_, m)| m.target));
                let mut device = device::Device::open(port, &targets)?;
                let last = Frame::default();
                device.send(last)?;
                Ok(Self {
                    port,
                    model,
                    rows,
                    last,
                    device,
                })
            })
            .collect()
    }
    pub fn active(&self) -> bool {
        self.last != Frame::default()
    }
    pub fn update(
        &mut self,
        values: &[u16; 256],
        buttons: &[Destination],
        focused: impl FnOnce() -> bool,
    ) -> Result<()> {
        let next = with_buttons(self.model, self.port, &self.rows, values, buttons);
        if next == self.last {
            return Ok(());
        }
        if next != Frame::default() && !focused() {
            return self.clear();
        }
        self.device.send(next)?;
        self.last = next;
        Ok(())
    }
    pub fn clear(&mut self) -> Result<()> {
        if self.active() {
            self.device.send(Frame::default())?;
            self.last = Frame::default();
        }
        Ok(())
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.device.send(Frame::default());
    }
}

/// Only a verified set of discrete sources can reach these ports.
/// Recompute from held actions so shared axes return cleanly to neutral.
#[derive(Default)]
pub struct Digital {
    devices: BTreeMap<Port, device::Device>,
    held: BTreeSet<Destination>,
    travel: BTreeMap<Destination, u8>,
}
impl Digital {
    pub fn open(targets: impl Iterator<Item = Destination>) -> Result<Self> {
        let mut groups = BTreeMap::<Port, Vec<_>>::new();
        for target in targets {
            ensure!(
                !matches!(target,Destination::Button(n) if !(1..=24).contains(&n)),
                "Invalid joystick button"
            );
            groups.entry(target.port()).or_default().push(target);
        }
        let mut result = Self::default();
        for (port, rows) in groups {
            let mut device = device::Device::open(port, &rows)?;
            device.send(Frame::default())?;
            result.devices.insert(port, device);
        }
        Ok(result)
    }
    pub fn send(&mut self, key: Destination, down: bool) -> Result<()> {
        let port = key.port();
        if down {
            self.held.insert(key);
        } else {
            self.held.remove(&key);
        }
        self.emit(port)
    }
    // A single virtual controller can have both digital directions and a
    // pressure-sensitive axis. Always send the complete state of that port.
    fn frame(&self, port: Port) -> Frame {
        let mut aggregate = Aggregate::default();
        for &d in self.held.iter().filter(|d| d.port() == port) {
            aggregate.add(d, 255);
        }
        for (&d, &v) in &self.travel {
            if d.port() == port && !self.held.contains(&d) {
                aggregate.add(d, v);
            }
        }
        aggregate.finish(port)
    }
    fn emit(&mut self, port: Port) -> Result<()> {
        let frame = self.frame(port);
        self.devices
            .get_mut(&port)
            .context("No controller selected")?
            .send(frame)
    }
    pub(crate) fn travel(&mut self, values: &BTreeMap<Destination, u8>) -> Result<()> {
        if self.travel == *values {
            return Ok(());
        }
        let ports = self
            .travel
            .keys()
            .chain(values.keys())
            .map(|k| k.port())
            .collect::<BTreeSet<_>>();
        self.travel.clone_from(values);
        for port in ports {
            self.emit(port)?;
        }
        Ok(())
    }
}
impl Drop for Digital {
    fn drop(&mut self) {
        for out in self.devices.values_mut() {
            let _ = out.send(Frame::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pressure_and_digital_bindings_share_one_controller_frame() {
        let mut output = Digital::default();
        let axis = Destination::Controller(Control::Lu);
        let button = Destination::Controller(Control::A);
        output.travel.insert(axis, 128);
        output.held.insert(button);
        let combined = output.frame(Port::Controller);
        assert_eq!(combined.buttons, 4096);
        assert!(combined.axes[1] > 0 && combined.axes[1] < i16::MAX);
        assert_eq!(output.frame(Port::Joystick), Frame::default());
        output.held.insert(axis);
        assert_eq!(output.frame(Port::Controller).axes[1], i16::MAX);
        output.held.remove(&axis);
        assert_eq!(output.frame(Port::Controller), combined);
        output.travel.clear();
        assert_eq!(
            output.frame(Port::Controller),
            Frame {
                buttons: 4096,
                ..Default::default()
            }
        );
    }

    #[test]
    fn opposing_directions_restore_and_digital_buttons_are_complete() {
        let mut a = Aggregate::default();
        use Control::*;
        a.add(Destination::Controller(Ll), 255);
        a.add(Destination::Controller(Lr), 255);
        a.add(Destination::Controller(Rd), 255);
        a.add(Destination::Controller(Rt), 117);
        a.add(Destination::Controller(A), 255);
        a.add(Destination::Controller(Up), 255);
        a.add(Destination::Controller(Down), 255);
        let f = a.finish(Port::Controller);
        assert_eq!(f.axes, [0, 0, 0, -32768, 0, 0]);
        assert_eq!(f.buttons, 4096);
        assert_eq!(f.triggers, [0, 117]);
        let mut values = [0; 256];
        let m = |c| Mapping::new(719, Destination::Controller(c));
        let rows = [(5, m(Lu)), (6, m(Ld))];
        values[5] = 65535;
        assert_eq!(frame(719, Port::Controller, &rows, &values).axes[1], 32767);
        values[6] = 65535;
        assert_eq!(frame(719, Port::Controller, &rows, &values).axes[1], 0);
        values[5] = 0;
        assert_eq!(frame(719, Port::Controller, &rows, &values).axes[1], -32768);
        values[6] = 0;
        assert_eq!(
            frame(719, Port::Controller, &rows, &values),
            Frame::default()
        );
    }
    #[test]
    fn six_axes_and_twenty_four_buttons() {
        use Direction::*;
        let mut a = Aggregate::default();
        for d in [Ne, Clockwise, Rx2, Ry1, Rz2] {
            a.add(Destination::Axis(d), 255);
        }
        for i in 1..=24 {
            a.add(Destination::Button(i), 255);
        }
        let f = a.finish(Port::Joystick);
        assert_eq!(f.axes, [127, -128, 127, -128, 127, -128]);
        assert_eq!(f.buttons, 0xffffff);
        assert_eq!(physical(614, 65535), 36000);
        assert_eq!(physical(614, 257), 15082);
        assert_eq!(physical(614, 0), 0);
        assert_eq!(physical(742, 65535), 28000);
    }
}
