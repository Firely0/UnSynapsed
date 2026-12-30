//! Audio draft conversions keep speaker and microphone presets separate.
use super::*;

fn bands(root: Node<'_, '_>, element: &str) -> Result<Value> {
    let mut list = Vec::new();
    for row in section(root, "CustomBands")?
        .children()
        .filter(Node::is_element)
    {
        ensure!(row.has_tag_name(element) && list.len() < 64, INVALID);
        list.push(json!({"frequency":number(row,"Frequency")?,
            "decibel":field(row,"Decibel")?.parse::<i16>()?}));
    }
    Ok(list.into())
}

fn preset_name<'a>(root: Node<'a, '_>, tag: &str) -> Result<&'a str> {
    Ok(match field(root, tag)? {
        "Apex Legends" => "apexLegends",
        "Call Of Duty" => "callOfDuty",
        "CSGO" => "csgo",
        "Game" => "game",
        "Movie" => "movie",
        "Music" => "music",
        "Custom" => "custom",
        "Fortnite" => "fortnite",
        "Valorant" => "valorant",
        s => s,
    })
}

fn presets(rows: Node<'_, '_>, element: &str) -> Result<Value> {
    let mut list = Vec::new();
    for row in rows.children().filter(Node::is_element) {
        ensure!(row.has_tag_name(element) && list.len() < 256, INVALID);
        let mut values = Vec::new();
        for band in section(row, "Custom")?.children().filter(Node::is_element) {
            ensure!(band.has_tag_name("Band") && values.len() < 64, INVALID);
            values.push(field(band, "Decibel")?.parse::<i16>()?);
        }
        list.push(json!({"name":preset_name(row,"Mode")?,"current":values}));
    }
    Ok(list.into())
}

fn equalizer(root: Node<'_, '_>) -> Result<Value> {
    let mode = match field(root, "ActiveMode")? {
        "Standard" => "standard",
        "Esports" => "esports",
        _ => bail!(INVALID),
    };
    let mut table = json!({});
    let headphones = one(root, "StandardEQs")?;
    if let Some(rows) = one(root, "SystemEQs")?.or(headphones) {
        table["standard"] = presets(rows, "StandardEQ")?;
        table["selectedPreset"]["standard"] = preset_name(root, "ActiveStandardMode")?.into();
        if let Some(headphones) = headphones
            && rows != headphones
        {
            table["headphones"] = presets(headphones, "StandardEQ")?;
        }
    }
    if let Some(rows) = one(root, "EsportsEQs")? {
        table["esports"] = presets(rows, "EsportsEQ")?;
        table["selectedPreset"]["esports"] = preset_name(root, "ActiveEsportsMode")?.into();
    }
    ensure!(table[mode].is_array(), INVALID);
    Ok(json!({"selectedMode":mode,"presets":table}))
}

pub(super) fn convert(name: &str, root: Node<'_, '_>) -> Result<Fields> {
    let state = || flag(field(root, "State")?);
    let pair = match name {
        "VirtualSurround" => ("thxSpatialAudio", json!({"isEnabled":state()?})),
        "GameChatBalance" => {
            let value = number(root, "Value")?;
            ensure!(value <= 100, INVALID);
            ("gameChatBalance", json!({"balanceMode":(100-value)/5}))
        }
        "EqualizerV3" => ("audioEqualizer", equalizer(root)?),
        "Equalizer" => {
            let mode = match field(root, "Mode")?.to_ascii_lowercase().as_str() {
                "custom" => "custom",
                "default" => "default",
                "amplified" => "amplified",
                "vocal" => "vocals",
                "enhancedbass" => "bassboost",
                "enhancedclarity" => "enhancedclarity",
                _ => bail!(INVALID),
            };
            (
                "equalizer",
                json!({"mode":mode,"customBands":bands(root,"Band")?}),
            )
        }
        "MicrophoneEqualizer" => (
            "micEqualizer",
            json!({"mode":field(root,"Mode")?,
            "customBands":bands(root,"MicrophoneBand")?}),
        ),
        _ => {
            let key = match name {
                "MicrophoneVolumeNormalization" => "micVolumeNormalization",
                "MicrophoneAmbientNoiseReduction" => "micAmbientNoiseReduction",
                "MicrophoneSidetone" => "micSideTone",
                "MicrophoneVoiceGate" => "micSensitivity",
                "SpeakerBassBoost" => "bassBoost",
                "SpeakerSoundNormalization" => "soundNormalization",
                "SpeakerVoiceClarity" => "voiceClarity",
                "MicrophoneVocalClarity" => "micVoiceClarity",
                "HapticIntensity" => "hapticIntensity",
                _ => return Ok(vec![]),
            };
            let mut value = number(
                root,
                if name == "SpeakerVoiceClarity" {
                    "Volume"
                } else {
                    "Value"
                },
            )?;
            if name == "MicrophoneVoiceGate" {
                ensure!(value <= 100, INVALID);
                value = ((value + 10) / 20).max(1);
            }
            (key, json!({"isEnabled":state()?,"value":value}))
        }
    };
    Ok(vec![pair])
}
