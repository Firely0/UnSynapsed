//! Load and validate the compiled catalog, one physical connection at a time.
//! Preserve control order. Some options depend on earlier controls, and a
//! model-specific endpoint can require an exact set before it adds its own.
use super::*;

pub(super) fn load() -> Result<BTreeMap<u16, Product>> {
    parse_table(include_str!("../../../../devices/catalog.tsv"))
}

fn parse_table(rows: &'static str) -> Result<BTreeMap<u16, Product>> {
    let mut all = BTreeMap::new();
    for line in rows.lines().filter(|r| !r.starts_with('#')) {
        let p = product(line)?;
        ensure!(all.insert(p.pid, p).is_none(), "Duplicate PID");
    }
    Ok(all)
}

fn product(line: &'static str) -> Result<Product> {
    let row = Row::parse(line)?;
    let mut controls = row.primary_controls()?;
    row.add_options(&mut controls)?;
    row.add_model_controls(&mut controls)?;
    row.finish(controls)
}

struct Row {
    pid: u16,
    model: u16,
    variant: &'static str,
    family: &'static str,
    interface: Option<i32>,
    max: u16,
    primary: &'static str,
    poll: &'static str,
    battery: &'static str,
    chroma: &'static str,
    options: &'static str,
    name: &'static str,
}

impl Row {
    fn parse(line: &'static str) -> Result<Self> {
        let fields: [&str; 12] = line
            .split('\t')
            .collect::<Vec<_>>()
            .try_into()
            .ok()
            .context("Catalog columns")?;
        let [
            pid,
            model,
            variant,
            family,
            interface,
            max,
            primary,
            poll,
            battery,
            chroma,
            options,
            name,
        ] = fields;
        let pid = u16::from_str_radix(pid, 16)?;
        let model = u16::from_str_radix(model, 16)?;
        let max = max.parse::<u16>()?;
        let interface = if interface == "-" {
            None
        } else {
            // Some keyboard generations expose a different collection to
            // HIDAPI on Windows. Never try other interfaces on failure.
            let endpoint = match interface.split_once('/') {
                Some((unix, windows)) => {
                    if cfg!(windows) {
                        windows
                    } else {
                        unix
                    }
                }
                None => interface,
            };
            Some(endpoint.parse::<i32>()?)
        };
        Ok(Self {
            pid,
            model,
            variant,
            family,
            interface,
            max,
            primary,
            poll,
            battery,
            chroma,
            options,
            name,
        })
    }

    fn primary_controls(&self) -> Result<Vec<Control>> {
        let Self {
            pid,
            model,
            family,
            max,
            primary,
            poll,
            battery,
            ..
        } = *self;
        let mut controls = vec![];
        if max != 0 {
            ensure!(
                family == "Mouse" && (100..=50000).contains(&max),
                "Invalid DPI"
            );
            controls.push(Control::Dpi {
                tx: if primary == "00" && matches!(pid, 0x63 | 0x69 | 0x74 | 0x75 | 0x93 | 0xa22) {
                    0
                } else {
                    tx(primary)?
                },
                max,
            });
        } else if primary != "-" {
            ensure!(
                matches!(
                    family,
                    "Keyboard" | "Keypad" | "Accessory" | "Mouse mat" | "eGPU"
                ) || (matches!(
                    pid,
                    0x532 | 0x55a | 0x55c | 0x5a3 | 0x5b6 | 0x5b9 | 0x59f | 0x5ab | 0x5ad
                ) && primary == "E1F00"),
                "Invalid lighting definition"
            );
            controls.push(brightness(pid, primary)?);
        }
        // These direct mouse endpoints use the low transaction range.
        // The first sequence byte is 00. Do not extend that to other controls.
        let polling_tx = |value: &str| match (pid, value) {
            (0x46 | 0x63 | 0x69 | 0x74 | 0x75 | 0x93 | 0xa22, "00") => Ok(0),
            _ => tx(value),
        };
        if let Some(profile) = poll.strip_prefix('P') {
            // These specific USB endpoints use the profile polling
            // command, not the legacy or high-speed polling command.
            ensure!(
                family == "Mouse" || pid == 0x2b3,
                "Invalid profile polling route"
            );
            controls.push(Control::ProfilePolling(polling::Profile::new(
                model,
                polling_tx(profile)?,
            )?));
        } else if poll != "-" {
            let mut parts = poll.split('/');
            let address = polling_tx(parts.next().unwrap())?;
            if let Some(limit) = parts.next() {
                let max = limit.parse()?;
                let store_tx = parts.next().map(tx).transpose()?;
                ensure!(
                    (matches!(max, 1000 | 8000)
                        || max == 4000 && matches!(pid, 0x2c9 | 0x2d2 | 0x2d5 | 0x2b4))
                        && parts.next().is_none()
                        && (matches!(
                            (family, store_tx),
                            ("Keyboard", None) | ("Mouse", Some(0x1f | 0xff))
                        ) || (family == "Keypad" && pid == 0x2eb && store_tx.is_none())),
                    "Invalid extended polling route"
                );
                controls.push(Control::FastPolling {
                    tx: address,
                    max,
                    store_tx,
                    query: polling::Query::Standard,
                });
            } else {
                ensure!(family == "Mouse", "Invalid legacy polling route");
                controls.push(Control::Polling(address));
            }
        }
        if battery != "-" {
            ensure!(
                matches!(family, "Mouse" | "Keyboard")
                    || matches!(pid, 0x570 | 0x5a2)
                    || audio::valkyrie(pid),
                "Invalid power route"
            );
            let address = match battery::address(pid) {
                Some(base) => {
                    ensure!(
                        u8::from_str_radix(battery, 16)? == base,
                        "Invalid power route"
                    );
                    base
                }
                None => tx(battery)?,
            };
            controls.push(Control::Battery(address))
        }
        Ok(controls)
    }

    fn add_options(&self, controls: &mut Vec<Control>) -> Result<()> {
        let Self {
            pid,
            model,
            family,
            variant,
            interface,
            max,
            primary,
            options,
            ..
        } = *self;
        for opt in options.split(',') {
            let (feature, arg) = opt.split_once('=').unwrap_or((opt, ""));
            ensure!(
                matches!(
                    feature,
                    "hand" | "timers" | "stages" | "sleep" | "threshold" | "indicator" | "led"
                ) || opt == feature,
                "Unexpected argument on {pid:04X}"
            );
            match feature {
                "-" if options == "-" => (),
                "auto-sleep"
                    if matches!((pid, family), (0x55e, "Speaker") | (0xf64 | 0xf66, "Chair")) =>
                {
                    controls.extend([Control::SilenceDetection, Control::SilenceTimeout]);
                }
                "haptics"
                    if interface == Some(0)
                        && matches!((pid, family), (0xf45, "Accessory") | (0xf6d, "Chair")) =>
                {
                    controls.push(Control::Haptics);
                    if pid == 0xf6d {
                        controls.extend([Control::SilenceDetection, Control::SilenceTimeout]);
                    }
                }
                "asrock" if pid == 0x30a && family == "Mainboard" && variant == "Main" => {
                    #[cfg(not(target_os = "macos"))]
                    controls.extend([
                        Control::BoardLeds,
                        Control::BoardColor(2),
                        Control::BoardColor(3),
                    ]);
                }
                "stream"
                    if stream::known(pid) && family == "Stream controller" && variant == "Main" =>
                {
                    controls.extend([Control::StreamFirmware, Control::StreamBrightness]);
                }
                "ble-accessory"
                    if family == "Accessory"
                        && variant == "Main"
                        && matches!(pid, 0xf36 | 0x566) =>
                {
                    controls.push(if pid == 0x566 {
                        Control::PodBattery
                    } else {
                        Control::BluetoothLight
                    });
                }
                "ble-battery" if variant == "BLE" && matches!(family, "Mouse" | "Keyboard") => {
                    controls.push(Control::BluetoothBattery);
                }
                "ble-sleep" if variant == "BLE" && family == "Mouse" => {
                    controls.push(Control::BluetoothMouseSleep);
                }
                "ble-threshold" if variant == "BLE" && family == "Mouse" => {
                    controls.push(Control::BluetoothThreshold);
                }
                "ble-stages" if variant == "BLE" && family == "Mouse" => {
                    controls.push(Control::BluetoothStages { editable: true });
                }
                "ble-presets"
                    if variant == "BLE" && matches!(family, "Keyboard" | "Argb controller") =>
                {
                    ble::lighting::register(pid, model, controls)?;
                }
                "kitty-v3-ble"
                    if (pid, model, family, variant) == (ble::KITTY_V3, 0x05a4, "Audio", "BLE") =>
                {
                    controls.push(Control::BluetoothBattery);
                }
                "kitty-ble"
                    if family == "Audio"
                        && variant == "Main"
                        && matches!(pid, 0x309 | 0x530 | 0x534 | 0x562 | 0x57e | 0x57f) =>
                {
                    controls.extend([Control::BluetoothLight, Control::BluetoothSleep]);
                    if pid == model && ble::equalizer::supported(pid) {
                        controls
                            .extend(ble::equalizer::Side::ALL.map(ble::equalizer::Side::control));
                    }
                }
                "mixer" if pid == 0x53e && family == "Mixer" && interface == Some(6) => {
                    controls.extend(mixer::controls())
                }
                "nxp"
                    if nxp::known(pid)
                        && family == "Audio"
                        && model == 0x52d
                        && variant == if pid == 0x52c { "Receiver" } else { "Main" } =>
                {
                    controls.extend(nxp::controls(pid))
                }
                "microphone"
                    if microphone::known(pid)
                        && model == pid
                        && interface.is_none()
                        && match microphone::usb_family(pid) {
                            Some(expected) => variant == "Other" && family == expected,
                            None => variant == "Main" && matches!(family, "Audio" | "Microphone"),
                        } =>
                {
                    if microphone::supported(pid) {
                        controls.extend(microphone::fields(pid));
                    }
                }
                "fiver" if pid == 0xf51 && family == "eGPU" && interface == Some(0) => controls
                    .push(Control::Brightness {
                        tx: 0,
                        extended: false,
                        zone: 0,
                    }),
                "seiren-controls"
                    if pid == seiren::PID
                        && family == "Microphone"
                        && interface == Some(3)
                        && variant == "Main"
                        && model == pid =>
                {
                    controls.extend(seiren::controls());
                }
                "mic-mute" if pid == 0x56a && family == "Microphone" => {
                    controls.push(Control::MicMute)
                }
                "sound"
                    if family == "Audio" && sound::audio_route(pid, model, variant)
                        || family == "Game capture card" && variant == "Main" =>
                {
                    controls.extend(sound::controls(pid, interface)?)
                }
                "gamepad" => {
                    controls.extend(gamepad::controls(pid, model, family, variant, interface)?)
                }
                "headset" if family == "Audio" => {
                    controls.extend(audio::headset_controls(pid, variant)?)
                }
                "earbuds" if audio::earbuds(pid) => {
                    controls.extend([Control::DoNotDisturb, Control::EarbudLevels])
                }
                "camera" if family == "Camera" && variant == "Main" && camera::known(pid) => {
                    if camera::supported(pid) {
                        controls.extend(camera::controls(pid));
                    }
                }
                "kraken" if family == "Audio" && model == pid => {
                    let (_, control) = kraken::route(pid).context("Unknown Kraken connection")?;
                    controls.push(control);
                }
                "hanbo"
                    if pid == 0xf35 && interface == Some(0) && family == "Liquid controller" =>
                {
                    controls.extend(hanbo::controls());
                }
                "pwm-rpm" if pid == 0xf3c && interface == Some(0) && family == "Fan controller" => {
                    controls.extend((1..=8).map(Control::Fan));
                }
                "stages" if max != 0 => controls.push(Control::Stages {
                    tx: if arg == "00" && stages::middleware_table(pid) {
                        0
                    } else {
                        tx(arg)?
                    },
                    max,
                }),
                "hand" if family == "Mouse" && matches!(variant, "Main" | "Receiver") => {
                    controls.push(Control::Handedness(tx(arg)?));
                }
                "timers" if matches!(family, "Keyboard" | "Mouse") => {
                    let address = if arg == "00" && matches!(pid, 0x75 | 0xa22) {
                        0
                    } else {
                        tx(arg)?
                    };
                    timers::add(controls, model, address)?
                }
                "sleep" if family == "Mouse" => controls.push(Control::Sleep(tx(arg)?)),
                "carol" if power::clio(pid) => {
                    controls.extend([Control::SilenceDetection, Control::SilenceTimeout])
                }
                "valkyrie" if matches!(pid, 0x5a4 | 0x5b2 | 0x5b3) => {
                    controls.extend([Control::SilenceDetection, Control::SilenceTimeout])
                }
                "valkyrie" if audio::valkyrie(pid) => controls.extend([
                    Control::DoNotDisturb,
                    Control::SilenceDetection,
                    Control::SilenceTimeout,
                ]),
                "threshold" if matches!(pid, 0x75 | 0xa22) && arg == "00" => {
                    controls.push(Control::Threshold(0))
                }
                "cell" if matches!(pid, 0xb8 | 0xe0) => controls.push(Control::DischargeCurve),
                "flux" if matches!(pid, 0x68 | 0x69) => controls.extend([
                    Control::FluxIndicator(23),
                    Control::FluxIndicator(22),
                    Control::FluxColor,
                ]),
                "threshold" if matches!(family, "Mouse" | "Keyboard") => {
                    controls.push(Control::Threshold(tx(arg)?))
                }
                "indicator" if matches!(pid, 0x9f | 0xb3 | 0xc1 | 0xc3) => {
                    controls.push(Control::Indicator(tx(arg)?))
                }
                "receiver-leds" if receiver_leds::supported(pid) => {
                    controls.extend([Control::ReceiverLeds, Control::ReceiverQuality]);
                }
                "switches" if keyswitch::Timings::for_pid(pid).is_some() => {
                    controls.push(Control::SwitchOptimization)
                }
                "profile-leds" if matches!(pid, 0x111 | 0x113 | 0x201 | 0x207 | 0x208 | 0x22b) => {
                    // Orbweaver Chroma and Tartarus Chroma use a different
                    // order for the same three profile indicators.
                    let ids = if matches!(pid, 0x207 | 0x208) {
                        [14, 12, 13]
                    } else {
                        [12, 13, 14]
                    };
                    controls.extend(
                        (1..=3)
                            .zip(ids)
                            .map(|(number, led)| Control::ProfileLed { number, led }),
                    );
                }
                "led" if family == "Mouse" => controls.push(brightness(pid, arg)?),
                "fn-swap" if family == "Keyboard" && matches!(variant, "Main" | "Receiver") => {
                    controls.push(Control::FunctionRow {
                        selector: None,
                        tx: if variant == "Receiver" { 0x9f } else { 0x1f },
                    });
                }
                "fn-state" | "fn-stored" if family == "Laptop" => {
                    controls.push(Control::FunctionRow {
                        selector: Some(u8::from(opt == "fn-stored")),
                        tx: 0xff,
                    });
                }
                "blade-game" if family == "Laptop" => controls.push(Control::BladeGame),
                "game" | "game-live" if matches!(family, "Keyboard" | "Keypad") => {
                    controls.push(Control::GameMode {
                        live: opt == "game-live",
                    })
                }
                "scroll" if family == "Mouse" => scroll::register(model, controls),
                "blade" if matches!(family, "Laptop" | "Keyboard") => {
                    controls.push(Control::BladeBrightness)
                }
                "logo" | "logo-inverted" if controls.contains(&Control::BladeBrightness) => {
                    if !system::has_logo(pid) {
                        controls.push(Control::BladeLogo {
                            inverted: opt == "logo-inverted",
                        })
                    }
                }
                "argb" if pid == 0x0f1f => {
                    controls.extend((0x1a..=0x1f).map(|zone| Control::Brightness {
                        tx: 0x3f,
                        extended: true,
                        zone,
                    }));
                }
                "smart-dim"
                    if family == "Mouse"
                        && matches!(variant, "Main" | "Receiver")
                        && interface.is_some()
                        && primary == "1F" =>
                {
                    controls.push(Control::SmartDimming);
                }
                _ => bail!("Unknown option {opt} on {pid:04X}"),
            }
        }
        Ok(())
    }

    fn add_model_controls(&self, controls: &mut Vec<Control>) -> Result<()> {
        let Self {
            pid,
            model,
            family,
            variant,
            interface,
            chroma,
            primary,
            battery,
            options,
            ..
        } = *self;
        if calibration::Family::model(model).is_some() && matches!(variant, "Main" | "Receiver") {
            ensure!(
                family == "Mouse" && controls.iter().any(|c| matches!(c, Control::Dpi { .. })),
                "Invalid calibration route {pid:04X}"
            );
            controls.push(Control::Tracking);
        }
        if calibration::surfaces::spec(model).is_some_and(|s| !s.focus())
            && matches!(variant, "Main" | "Receiver")
        {
            ensure!(
                family == "Mouse" && controls.iter().any(|c| matches!(c, Control::Dpi { .. })),
                "Invalid mat sensor route {pid:04X}"
            );
            controls.push(calibration::surfaces::control(model));
        }
        if advanced::supported(pid) {
            ensure!(
                family == "Mouse" && matches!(variant, "Main" | "Receiver"),
                "Invalid sensor route"
            );
            controls.extend([Control::Dynamic, Control::Rotation]);
        }
        if !vent::ports(pid).is_empty() {
            ensure!(
                pid == model
                    && interface == Some(0)
                    && match pid {
                        vent::PAD => family == "Accessory" && tx(chroma)? == 31,
                        vent::CORE => family == "eGPU",
                        vent::PWM => family == "Fan controller",
                        _ => false,
                    },
                "Invalid fan controller route"
            );
            controls.extend(vent::ports(pid).map(Control::Vent));
        }
        if pid == pad::PID {
            ensure!(
                family == "Accessory" && interface == Some(0) && tx(chroma)? == 0x1f,
                "Unexpected charging pad route"
            );
            controls.extend(pad::FIELDS.map(Control::Pad));
        }
        if strips::spec(pid).is_some() {
            controls.push(Control::Ports);
        }
        if chroma != "-" {
            controls.push(Control::Chroma(tx(chroma)?))
        }
        if let Some((expected, control)) = kraken::route(pid) {
            ensure!(
                options == "kraken"
                    && interface == Some(expected)
                    && controls.as_slice() == [control]
                    && (pid != kraken::INLINE || variant == "Main"),
                "Incorrect Kraken route for {pid:04X}"
            );
        }
        if let Some(layout) = audio::layout(pid) {
            let valid = if matches!(pid, 0x55e | 0xf66) {
                options == "auto-sleep"
                    && variant == "Main"
                    && controls.as_slice() == [Control::SilenceDetection, Control::SilenceTimeout]
            } else if power::clio(pid) {
                family == "Speaker" && options == "carol" && battery == "1F" && variant == "Main"
            } else if options == "headset" {
                family == "Audio" && controls.as_slice() == audio::headset_controls(pid, variant)?
            } else if audio::earbuds(pid) {
                family == "Earbuds"
                    && variant == "Main"
                    && options == "earbuds"
                    && controls.as_slice() == [Control::DoNotDisturb, Control::EarbudLevels]
            } else if matches!(pid, 0x5b6 | 0x5b9 | 0x59f) {
                variant == "Main" && primary == "E1F00" && options == "-"
            } else if audio::valkyrie(pid) {
                family == "Audio"
                    && options == "valkyrie"
                    && battery == "1F"
                    && variant
                        == if audio::headset_receiver(pid) {
                            "Receiver"
                        } else {
                            "Main"
                        }
            } else {
                matches!(family, "Speaker" | "Microphone") && variant == "Main"
            };
            ensure!(
                interface == Some(layout.interface) && valid,
                "Incorrect numbered audio interface for {pid:04X}"
            );
        }
        if matches!(pid, 0xf64 | 0xf66) {
            controls.push(Control::Timer(timers::Field::GlobalDim, 0x1f));
        }
        if pid == 0xf66 {
            controls.extend([Control::Haptics, Control::Chroma(0x1f)]);
        } else if pid == 0x59f {
            controls.extend([Control::Haptics, Control::HapticProfile]);
        }
        if freyja::supported(pid) {
            controls.extend(freyja::Zone::ALL.map(Control::HapticZone));
        }
        controls.extend(speakers::controls(pid));
        if pid == speakers::nommo::PID {
            controls.extend([Control::BassBoost, Control::AudioEnhancement]);
        }
        if bands::v4::supports(pid)
            || speakers::v2::supported(pid)
            || speakers::leviathan::supported(pid)
        {
            controls.push(Control::PlaybackEq);
        }
        controls.extend(valkyrie::controls(pid));
        if pid == 0x5b6 {
            controls.push(Control::Sound(sound::Setting::Cosplay));
        }
        controls.extend(oled::controls(pid));
        controls.extend(prompts::controls(pid));
        controls.extend(sidetone::controls(pid));
        controls.extend(listening::controls(pid));
        controls.extend(dsp::controls(pid));
        controls.extend(system::controls(pid));
        if family == "Laptop" && variant == "Main" {
            use system::panel::Field::*;
            controls.extend(
                [Gpu, Resolution, LocalDimming, Trackpad, Startup]
                    .into_iter()
                    .filter(|s| s.available(pid))
                    .map(Control::Laptop),
            );
        }
        controls.extend(display::controls(pid));
        if !system::cooling::modes(pid).is_empty() {
            ensure!(
                family == "Laptop" && variant == "Main",
                "Invalid cooling interface"
            );
            controls.extend([Control::PerformanceMode, Control::SystemFans]);
        }
        if audio::earbuds(pid) || matches!(pid, 0x548 | 0x54a | 0x55a | 0x55c | 0x5ab | 0x5ad) {
            if pid != 0x54a {
                controls.push(Control::SilenceDetection);
            }
            controls.push(Control::SilenceTimeout);
        }
        if noise::modern(pid) {
            controls.push(Control::Cancellation);
        }
        if pid == mode_slider::PID {
            controls.insert(0, Control::KeyboardMode);
        }
        Ok(())
    }

    fn finish(self, controls: Vec<Control>) -> Result<Product> {
        let Self {
            pid,
            model,
            family,
            name,
            variant,
            interface,
            options,
            ..
        } = self;
        let p = Product {
            pid,
            model,
            name,
            variant,
            family,
            bluetooth: matches!(variant, "Bluetooth" | "BLE")
                || matches!(options, "kitty-ble" | "ble-accessory"),
            interface,
            controls,
        };
        if variant == "Monitor" || display::port(pid).is_some() {
            ensure!(
                family == "Monitor"
                    && variant == "Monitor"
                    && display::port(pid).is_some_and(|(owner, _)| owner == model)
                    && interface.is_none()
                    && p.controls.is_empty(),
                "Invalid display identifier {pid:04X}"
            );
        }
        // Some transports find an endpoint by usage, class or service ID.
        // They never fall through to the generic numbered HID interface.
        let custom_endpoint = match options {
            "asrock" => !cfg!(target_os = "macos"),
            "stream" => stream::known(pid),
            "kitty-ble"
            | "kitty-v3-ble"
            | "ble-accessory"
            | "ble-battery"
            | "ble-presets"
            | "ble-battery,ble-sleep"
            | "ble-battery,ble-sleep,ble-threshold"
            | "ble-battery,ble-sleep,ble-stages"
            | "ble-battery,ble-sleep,ble-threshold,ble-stages"
            | "ble-battery,ble-presets" => true,
            "microphone" => microphone::supported(pid),
            "nxp" => nxp::known(pid),
            "camera" => camera::supported(pid),
            "sound" => pid == 0xd03,
            _ => false,
        };
        let valid_interface = interface.is_none_or(|i| {
            let allowed = (0..=3).contains(&i)
                || (pid == 0x548 && i == 4)
                || (pid == 0x53e && i == 6)
                || (pid == kraken::INLINE && i == 5)
                || (options == "sound" && i == 5)
                || (options == "headset" && audio::layout(pid).is_some() && matches!(i, 4 | 5));
            allowed && !p.dedicated() && !p.bluetooth && variant != "Shared" && !custom_endpoint
        });
        ensure!(
            (interface.is_some() || custom_endpoint) != p.controls.is_empty() && valid_interface,
            "Conflicting route {pid:04X}"
        );
        Ok(p)
    }
}

fn tx(s: &str) -> Result<u8> {
    let id = u8::from_str_radix(s, 16)?;
    ensure!(matches!(id, 0x1f | 0x3f | 0x9f | 0xff), "Unknown address");
    Ok(id)
}

fn brightness(pid: u16, code: &str) -> Result<Control> {
    ensure!(
        code.len() == 5 && code.is_ascii() && code.starts_with(['E', 'S']),
        "Invalid lighting definition"
    );
    let zone = u8::from_str_radix(&code[3..], 16)?;
    ensure!(
        matches!(zone, 0 | 1 | 4 | 5 | 16 | 17) || (pid == 0xa4 && code == "EFF0F"),
        "Invalid lighting zone"
    );
    Ok(Control::Brightness {
        tx: tx(&code[1..3])?,
        extended: code.starts_with('E'),
        zone,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_require_unique_connection_ids_and_exact_columns() {
        let duplicate = concat!(
            "FFFE\tFFFE\tMain\tMouse\t0\t16000\t1F\t-\t-\t-\t-\tWired\n",
            "FFFE\tFFFE\tReceiver\tMouse\t1\t8000\t3F\t-\t-\t-\t-\tReceiver",
        );
        for row in duplicate.lines() {
            assert!(product(row).is_ok());
        }
        assert!(parse_table(duplicate).is_err());
        assert!(product("FFFE\tFFFE\tMain\tMouse\t0\t16000\t1F\t-\t-\t-\tWired").is_err());
        assert!(product("FFFE\tFFFE\tMain\tMouse\t0\t16000\t1F\t-\t-\t-\t-\tA\tB").is_err());
    }

    #[test]
    fn a_control_requires_a_compatible_route_and_all_its_options() -> Result<()> {
        let row = product("FFFE\tFFFE\tMain\tMouse\t0/2\t16000\t1F\t3F\t-\t-\t-\tWired")?;
        assert_eq!(row.interface, Some(if cfg!(windows) { 2 } else { 0 }));
        assert_eq!(
            row.controls,
            [
                Control::Dpi {
                    tx: 0x1f,
                    max: 16000
                },
                Control::Polling(0x3f)
            ]
        );
        for invalid in [
            "FFFE\tFFFE\tMain\tMouse\t-\t16000\t1F\t-\t-\t-\t-\tMissing interface",
            "FFFE\tFFFE\tBLE\tMouse\t0\t16000\t1F\t-\t-\t-\t-\tWrong transport",
            "FFFE\tFFFE\tMain\tMouse\t0\t16000\t00\t-\t-\t-\t-\tUnapproved address",
            "FFFE\tFFFE\tMain\tMouse\t0\t16000\t1F\t1F/8000\t-\t-\t-\tMissing storage route",
            "FFFE\tFFFE\tMain\tMouse\t0\t16000\t1F\t-\t-\t-\tled=E1F04,unknown\tUnsupported option",
        ] {
            assert!(product(invalid).is_err(), "{invalid}");
        }
        Ok(())
    }
}
