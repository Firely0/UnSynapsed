//! Cross-check converted fields through the catalog's per-model reader.
use super::*;
use crate::{catalog::Value as Setting, product::Preference};

fn converted(pid: u16, texts: &[&str]) -> Result<(Value, usize)> {
    let mut skipped = 0;
    let mut d = json!({});
    for text in texts {
        let doc = doc::parse(text)?;
        for (name, value) in
            super::super::features::convert(&PRODUCTS[&pid], doc.root_element(), &mut skipped)?
        {
            ensure!(d.get(name).is_none(), "duplicate field");
            d[name] = value;
        }
    }
    Ok((d, skipped))
}

#[test]
fn mouse_motion_receiver_and_in_game_values_remain_separate() -> Result<()> {
    let dpi = "<DPIStages><State>1</State><Active>1</Active><Stages>
    <DPIStage><X>800</X><Y>800</Y></DPIStage>
    <DPIStage><X>1800</X><Y>900</Y><Independent>true</Independent></DPIStage>
    <DPIStage><X>4000</X><Y>4000</Y><Active>false</Active></DPIStage>
    </Stages></DPIStages>";
    let (d, skipped) = converted(
        0xb7,
        &[
            dpi,
            "<PollingRate><Value>500</Value></PollingRate>",
            "<HighSpeedPollingRate><Value>8000</Value></HighSpeedPollingRate>",
            "<InGamePollingRate><WiredValue>1000</WiredValue><DongleValue>4000</DongleValue><State>true</State></InGamePollingRate>",
            "<ScrollWheel><Mode>FreeSpin</Mode><ScrollAcceleration>0</ScrollAcceleration><ScrollSmartReel>1</ScrollSmartReel></ScrollWheel>",
            "<SmartDimming><State>1</State><SmartDimmingLevel>Quarter</SmartDimmingLevel></SmartDimming>",
            "<LedBrightness><Brightness>48</Brightness><State>1</State></LedBrightness>",
            "<LedPowerSettings><IdleStateValue>420</IdleStateValue><DisplayState>0</DisplayState><IdleState>1</IdleState></LedPowerSettings>",
            "<LightingEffects><Effect>static</Effect><Colors><RzColor><Green>160</Green></RzColor></Colors></LightingEffects>",
        ],
    )?;
    assert_eq!(skipped, 0);
    assert_eq!(d["dpiStages"]["active"], 2);
    assert_eq!(d["dpiStages"]["count"], 2);
    assert_eq!(d["dpiStages"]["stages"][1]["y"], 900);
    assert_eq!(d["smartDimming"]["value"], 25);
    assert_eq!(d["scrollWheel"]["smartReelEnabled"], true);
    assert_eq!(d["switchOffLighting"]["idleMinutes"], 7);
    assert_eq!(
        d["quickEffects"]["selectedEffectSetting"]["color1"],
        "#00a000"
    );
    let p = &PRODUCTS[&0xb7];
    let draft = settings::Settings::read(p, &d);
    let mut set = crate::product::Profiles::default();
    draft.merge(&mut set, "Test", Layers::default());
    assert_eq!(
        set.settings["Test"][&0xb7]["Polling"],
        Setting::Polling(8000)
    );
    assert_eq!(
        set.settings["Test"][&p.model]["Polling"],
        Setting::Polling(500)
    );
    assert_eq!(
        set.preferences["Test"][&crate::catalog::polling::imported_switch()],
        Preference::Toggle(true)
    );
    for bad in [
        dpi.replace("<Active>1", "<Active>2"),
        dpi.replace("true", "false"),
        dpi.replace("<X>800", "<X>600</X><X>800"),
        dpi.replace("<X>800", "<Active>false</Active><X>800"),
    ] {
        assert!(converted(0xb7, &[&bad]).is_err());
    }
    Ok(())
}

#[test]
fn modern_rotation_does_not_fill_a_bluetooth_route() -> Result<()> {
    let (d, _) = converted(
        0xe2,
        &[
            "<MouseRotation><State>true</State><Value>-27</Value></MouseRotation>",
            "<SensorAcceleration><Enable>true</Enable><AccelerationMode>Natural</AccelerationMode></SensorAcceleration>",
        ],
    )?;
    let draft = settings::Settings::read(&PRODUCTS[&0xe2], &d);
    let mut set = crate::product::Profiles::default();
    draft.merge(&mut set, "Test", Layers::default());
    for pid in [0xe2, 0xe3] {
        assert_eq!(
            set.settings["Test"][&pid]["Rotation"],
            Setting::Rotation(true, -27)
        );
        let Setting::Dynamic(curve) = set.settings["Test"][&pid]["Dynamic Sensitivity"] else {
            panic!()
        };
        assert_eq!(curve.mode, 1);
        assert!(curve.enabled);
    }
    assert!(!set.settings["Test"].contains_key(&0xe4));
    Ok(())
}

const ANALOG:&str="<Mappings><MappingList><Mapping><InputType>KeyInputAnalog</InputType>
    <KeyInputAnalog><HID_Page>7</HID_Page><HID_Id>4</HID_Id><Actuations>
    <AnalogActuationPoint><Value>19656</Value></AnalogActuationPoint>
    <AnalogActuationPoint><Value>32760</Value></AnalogActuationPoint></Actuations></KeyInputAnalog>
    <RapidTriggerSetting><DownStrokeValue>3276</DownStrokeValue><UpstrokeValue>6552</UpstrokeValue>
    <SeparatedStroke>true</SeparatedStroke></RapidTriggerSetting>
    <ActuationMappingList><Mapping><Level>1</Level><IsDefault>false</IsDefault>
    <MappingGroup>Keyboard</MappingGroup><KeyGroup><KeyAssignment><VirtualKey>66</VirtualKey><Scancode>48</Scancode>
    <Modifier>Left_Ctrl Right_Shift</Modifier></KeyAssignment><TurboMode><IsTurbo>true</IsTurbo></TurboMode></KeyGroup></Mapping>
    <Mapping><Level>2</Level><IsDefault>true</IsDefault></Mapping></ActuationMappingList></Mapping>
    </MappingList></Mappings>";

#[test]
fn analog_actions_keep_their_exact_level_and_switch_overrides() -> Result<()> {
    let (d, skipped) = converted(719, &[ANALOG])?;
    assert_eq!(skipped, 0);
    let first = catalog_action(&d["mappings"][0]).unwrap();
    assert_eq!(first["rapidTrigger"]["makeSensitivity"], 2);
    assert_eq!(first["rapidTrigger"]["breakSensitivity"], 4);
    assert_eq!(first["actuationPoint"]["1"], 18018);
    assert_eq!(first["keyboardGroup"]["turboMode"]["keysPerSecond"], 7);
    let binding = actions::shortcut(&first["keyboardGroup"])?;
    assert_eq!(binding.value, 5);
    assert_eq!(binding.mods, 33);
    let two = ANALOG.replace(
        "<Level>2</Level><IsDefault>true</IsDefault>",
        "<Level>2</Level><IsDefault>false</IsDefault><MappingGroup>Disable</MappingGroup>",
    );
    let (d, _) = converted(719, &[&two])?;
    assert!(catalog_action(&d["mappings"][0]).is_none());
    for bad in [
        ANALOG.replace(">48</Scancode>", ">30</Scancode>"),
        ANALOG.replace(">66</VirtualKey>", ">33</VirtualKey>"),
        ANALOG.replace(">2</Level>", ">1</Level>"),
        ANALOG.replace(">6552</UpstrokeValue>", ">0</UpstrokeValue>"),
    ] {
        let (d, n) = converted(719, &[&bad])?;
        assert_eq!(n, 1);
        assert!(d["mappings"].as_array().unwrap().is_empty());
    }
    Ok(())
}

#[test]
fn preserve_keymap_slots_and_clutch_without_inferring_direction_mode() -> Result<()> {
    let data="<Keymappings><KeymapList><Keymapping><Name>Map 3</Name><Id>a</Id><Slot>3</Slot>
        <MappingList><Mapping><IsDefault>false</IsDefault><InputType>KeyInput</InputType>
        <KeyInput><HID_Page>7</HID_Page><HID_Id>30</HID_Id></KeyInput><MappingGroup>Keymap</MappingGroup>
        <KeymapGroup><Id>b</Id><IsClutch>true</IsClutch></KeymapGroup></Mapping></MappingList></Keymapping>
        <Keymapping><Name>Map 5</Name><Id>b</Id><Slot>5</Slot><MappingList/></Keymapping>
        </KeymapList><ActiveKeymapId>a</ActiveKeymapId></Keymappings>";
    for pid in [0x22b, 0x244] {
        let (d, n) = converted(pid, &[data])?;
        assert_eq!(n, 0);
        assert_eq!(d["keymaps"][0]["slot"], 3);
        assert_eq!(d["keymaps"][1]["slot"], 5);
        assert_eq!(
            d["keymaps"][0]["mappings"][0]["keymapGroup"]["isClutch"],
            true
        );
        assert_eq!(d["activeKeymapId"], "a");
        assert!(d.get("directionMode").is_none());
    }
    Ok(())
}

#[test]
fn audio_bands_microphone_gate_and_pwm_have_distinct_units() -> Result<()> {
    let (d,_)=converted(0xf43,&[
        "<PWM><FanSettings><FanSetting/><FanSetting><FanMode>Advanced</FanMode><FanName>Rear</FanName>
        <RPMPercentage>40</RPMPercentage><FanCurve><Item><Key><int>32</int></Key><Value><int>20</int></Value>
        </Item></FanCurve></FanSetting></FanSettings></PWM>",
        "<MicrophoneVoiceGate><State>1</State><Value>90</Value></MicrophoneVoiceGate>",
        "<SpeakerVoiceClarity><State>0</State><Volume>27</Volume></SpeakerVoiceClarity>",
        "<MicrophoneEqualizer><Mode>custom</Mode><CustomBands><MicrophoneBand><Frequency>63</Frequency><Decibel>-2</Decibel>
            </MicrophoneBand></CustomBands></MicrophoneEqualizer>",
        "<GameChatBalance><Value>55</Value></GameChatBalance>",
    ])?;
    assert_eq!(d["ports"][0]["id"], 26);
    assert_eq!(
        d["ports"][0]["thermal"]["advancedSetting"][0],
        json!({"temperature":32,"fanSpeedValue":20})
    );
    assert_eq!(d["micSensitivity"]["value"], 5);
    assert_eq!(d["voiceClarity"]["value"], 27);
    assert_eq!(d["micEqualizer"]["customBands"][0]["decibel"], -2);
    assert_eq!(d["gameChatBalance"]["balanceMode"], 9);
    Ok(())
}
