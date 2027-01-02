use super::*;
use crate::i18n::trf;

#[test]
fn pending_sleep_translates_rejected_edits_reconnect_and_mixed_brightness() {
    let reason = crate::worker::LIGHTING_PAUSED;
    let previous = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        let translated = tr(reason);
        if lang != Language::English {
            assert_ne!(translated, reason, "{lang:?}");
        }
        assert_eq!(notice(reason), translated);
        assert_eq!(
            notice(format!("Couldn’t update lighting rules. {reason}")),
            trf!("Couldn’t update lighting rules. {0}", translated)
        );
        assert_eq!(
            notice(format!("Save · Check device settings. {reason}")),
            trf!("{0} · Check device settings. {1}", "Save", translated)
        );
        let report =
            format!("Brightness changed on 1 outputs. Naga V3 Pro · {reason} · Dock · {reason}");
        let errors = format!("Naga V3 Pro · {translated} · Dock · {translated}");
        assert_eq!(
            notice(report),
            trf!("Brightness changed on {0} outputs. {1}", 1, errors)
        );
    }
    previous.activate();
}

#[test]
fn imported_switch_warnings_translate_the_status_but_preserve_the_name_and_pid() {
    let previous = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        for pattern in [
            "{0} · Review the imported profile switch in Customize.",
            "{0} · Missing or ambiguous profile switch target. Choose a local profile in Customize.",
        ] {
            let source = "00E7 · Macro · Settings";
            assert_eq!(
                notice(pattern.replace("{0}", source)),
                tr(pattern).replace("{0}", source),
                "{lang:?}"
            );
        }
    }
    previous.activate();
}

#[test]
fn polling_import_retains_the_profile_name_and_the_activation_boundary() {
    let previous = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        for pattern in [
            "{0} · In-game switching was on in Synapse. Import did not start Smart Polling.",
            "{0} · Unrecognized in-game polling state. Check Smart Polling before use.",
        ] {
            let name = "Naga · Settings";
            assert_eq!(
                notice(pattern.replace("{0}", name)),
                tr(pattern).replace("{0}", name),
                "{lang:?}"
            );
        }
    }
    previous.activate();
}

#[test]
fn partial_fan_import_reports_preserve_descriptive_names_and_field_paths() {
    let previous = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        assert_eq!(
            notice("Settings · Fan 3 · Quiet · Name only. No usable fan plan."),
            trf!(
                "{0} · Fan {1} · {2} · Name only. No usable fan plan.",
                "Settings",
                3,
                "Quiet"
            ),
            "{lang:?}"
        );
        assert_eq!(
            notice("Pad · Night · Missing fixed fan speed · fixed.mid"),
            trf!(
                "{0} · Missing fixed fan speed · fixed.{1}",
                "Pad · Night",
                "mid"
            ),
            "{lang:?}"
        );
    }
    previous.activate();
}

#[test]
fn installed_profile_selection_warning_keeps_the_model_prefix() {
    let previous = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        for model in ["00E7", "Naga V2 Pro · 00A7"] {
            assert_eq!(
                notice(format!(
                    "{model} · Active profile unclear. Check the selection after import."
                )),
                trf!(
                    "{0} · Active profile unclear. Check the selection after import.",
                    model
                ),
                "{lang:?}"
            );
        }
    }
    previous.activate();
}

#[test]
fn turbo_import_warnings_keep_the_button_id_and_profile_name() {
    let previous = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        assert_eq!(
            notice(
                "Settings · Button ScrollButton · Keyboard Turbo rate missing. Using 7 per second."
            ),
            trf!(
                "{0} · Button {1} · Keyboard Turbo rate missing. Using 7 per second.",
                "Settings",
                "ScrollButton"
            ),
            "{lang:?}"
        );
        for reason in [
            "Turbo rate out of range",
            "Missing turbo rate",
            "Invalid turbo rate",
        ] {
            assert_eq!(
                notice(format!(
                    r#"Settings · skipped button "ScrollButton" · {reason}"#
                )),
                trf!(
                    "{0} · skipped button {1} · {2}",
                    "Settings",
                    r#""ScrollButton""#,
                    tr(reason)
                ),
                "{lang:?}"
            );
            assert_eq!(
                notice(format!(
                    r#"Skipped "Settings" · Button ScrollButton: {reason}"#
                )),
                trf!(
                    "Skipped {0} · {1}",
                    r#""Settings""#,
                    trf!("Button {0}: {1}", "ScrollButton", tr(reason))
                ),
                "{lang:?}"
            );
        }
    }
    previous.activate();
}

#[test]
fn blade_messages_translate_the_reason_without_losing_the_action() {
    let support = "HyperBoost requires a matching Blade model and USB controller.";
    for &lang in Language::ALL {
        lang.activate();
        for text in [
            "Windows denied access to display brightness. Use the brightness slider in Windows Settings.",
            "Quick effects change only the keyboard. The lid logo stays unchanged.",
            "Lid logo effect",
            "Chroma logo effect",
            "Read the charge settings again before editing. The one-time charge status is unavailable.",
            "This laptop has a single native display mode",
            "This display does not support local dimming",
            "Read the laptop to check for Mini LED local dimming.",
            "Battery Saver is unavailable. Check the laptop model and installed firmware.",
            support,
        ] {
            assert_eq!(notice(text), tr(text));
            if lang != Language::English {
                assert_ne!(tr(text), text, "{lang:?}");
            }
        }
        assert_eq!(
            notice(format!("Check the current performance settings. {support}")),
            trf!("Check the current performance settings. {0}", tr(support)),
            "{lang:?}"
        );
        let occupied = "The cooling pad is already managed by another controller.";
        assert_eq!(
            notice(format!(
                "Check the current performance settings. Last verified HyperBoost step · Cooling pad power and speed: {occupied}"
            )),
            trf!(
                "Check the current performance settings. {0}",
                trf!(
                    "Last verified HyperBoost step · {0}: {1}",
                    tr("Cooling pad power and speed"),
                    tr(occupied)
                )
            )
        );
    }
}

#[test]
fn game_lighting_and_audio_messages_keep_codes_and_filenames_intact() {
    for &lang in Language::ALL {
        lang.activate();
        for label in [
            "This app or its output changed. Refresh the app list.",
            "Windows did not confirm the app output. Check Volume Mixer.",
            "The previous default audio output could not be restored.",
            "Choose a stereo playback output.",
            "The animation library changed. Reload it and try again.",
            "WebSocket is unavailable. Check port 13337.",
            "Chroma animation exceeds 16 MiB.",
        ] {
            assert_eq!(notice(label), tr(label), "{lang:?}");
            if lang != Language::English {
                assert_ne!(tr(label), label, "{lang:?}");
            }
        }
        assert_eq!(
            notice(
                "Could not tap the selected playback stream (-50). Allow system audio recording in Privacy & Security."
            ),
            trf!(
                "Could not tap the selected playback stream ({0}). Allow system audio recording in Privacy & Security.",
                "-50"
            ),
            "{lang:?}"
        );
        let path = "C:/Games/雪_ON.chroma";
        assert!(trf!("Saved to {0}", path).contains(path));
        assert!(trf!("Source channels · {0}", 8).contains('8'));
        for reason in [
            "Haptic device disconnected.",
            "Could not verify an unlocked desktop session.",
        ] {
            assert_eq!(
                notice(format!("Game haptics stopped. {reason}")),
                trf!("Game haptics stopped. {0}", tr(reason)),
                "{lang:?}"
            );
        }
        for reason in [
            "Playback is too loud. Lower the volume.",
            "Haptic intensity changed. Read the levels again.",
            "Could not verify an unlocked desktop session.",
            "Haptic request expired.",
        ] {
            assert_eq!(
                notice(format!("Audio pulses stopped. {reason}")),
                trf!("Audio pulses stopped. {0}", tr(reason)),
                "{lang:?}"
            );
        }
    }
    Language::English.activate();
}

#[test]
fn lighting_failures_keep_each_device_and_its_readback_separate() {
    let levels = "[22, 15, 36]";
    let port = "Access to local port 54235 was denied. Close other Chroma servers and check for a reserved port before restarting game lighting. Ambient works independently.";
    for &lang in Language::ALL {
        lang.activate();
        assert_eq!(
            notice(format!("Game lighting stopped. {port}")),
            trf!("Game lighting stopped. {0}", tr(port))
        );
        assert_eq!(
            notice(format!(
                "Could not confirm lighting restoration.\n\nShared ARGB discovery failed: Inactive ARGB port\nStored wheel, logo and underglow brightness differ: {levels}\nTimeout"
            )),
            format!(
                "{}\n\n{}: {}\n{}\n{}",
                tr("Could not confirm lighting restoration."),
                tr("Shared ARGB discovery failed"),
                tr("Inactive ARGB port"),
                trf!(
                    "Stored wheel, logo and underglow brightness differ: {0}",
                    levels
                ),
                tr("Timeout"),
            )
        );
    }
    Language::English.activate();
}

#[test]
fn wheel_save_warning_keeps_the_slot_device_and_rgb_value() {
    let warning = "This mouse only acknowledges the command. UnSynapsed cannot read, verify or restore the stored color. To undo this change, select the old color and save it again.";
    let device = "Basilisk V3 X HyperSpeed (1532:00B9)";
    for &lang in Language::ALL {
        lang.activate();
        let text = notice(format!(
            "Save the static color from “Studio” to {device}, onboard slot 1 (Default)?\n\nWheel effect · Static #123ABC\n\n{warning}"
        ));
        assert!(
            text.starts_with(&trf!(
                "Save the static color from “{0}” to {1}, onboard slot {2} ({3})?",
                "Studio",
                device,
                1,
                "Default"
            )),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "{} · {}",
                tr("Wheel effect"),
                trf!("Static #{0}", "123ABC")
            )),
            "{text}"
        );
        assert!(text.ends_with(&tr(warning)), "{text}");
        assert_eq!(
            notice("Logo effect · Static #FFFFFF → Static #123ABC"),
            format!(
                "{} · {} → {}",
                tr("Logo effect"),
                trf!("Static #{0}", "FFFFFF"),
                trf!("Static #{0}", "123ABC")
            )
        );
        assert_eq!(
            notice("My effect · Static #123ABC"),
            "My effect · Static #123ABC"
        );
    }
    Language::English.activate();
}

#[test]
fn profile_directory_errors_keep_the_numeric_reply_summary() {
    Language::Japanese.activate();
    let report = "028D · 05/8A=5 · 05/80=0 · 05/81(1)=[0]";
    assert_eq!(
        notice(format!("Unexpected profile count\n{report}")),
        format!("{}\n{report}", tr("Unexpected profile count"))
    );
    Language::English.activate();
}

#[test]
fn studio_import_warnings_keep_the_original_product_and_unknown_effect_names() {
    for &lang in Language::ALL {
        lang.activate();
        let name = "BlackWidow Chroma V2";
        assert_eq!(
            notice(format!("{name} supports offline preview only in Studio.")),
            trf!("{0} supports offline preview only in Studio.", name)
        );
        assert_eq!(
            notice("Skipped lighting · Studio cannot map a lighting region on Chroma HDK."),
            trf!(
                "Skipped lighting · {0}",
                trf!("Studio cannot map a lighting region on {0}.", "Chroma HDK")
            )
        );
        assert_eq!(
            notice("Skipped lighting · Basilisk Ultimate contains a light outside layout 0."),
            trf!(
                "Skipped lighting · {0}",
                trf!(
                    "{0} contains a light outside layout {1}.",
                    "Basilisk Ultimate",
                    0
                )
            )
        );
        assert_eq!(
            notice("Skipped a layer. Unsupported Studio effect “Save”."),
            trf!(
                "Skipped a layer. {0}",
                trf!("Unsupported Studio effect “{0}”.", "Save")
            )
        );
        let reason = "Layered Reactive needs a per-key lighting layout";
        assert_eq!(
            notice(format!("Skipped Basilisk Ultimate. {reason}")),
            trf!("Skipped {0}. {1}", "Basilisk Ultimate", tr(reason))
        );
    }
    Language::English.activate();
}

#[test]
fn dock_lighting_notices_keep_the_paired_mouse_name() {
    let message = "Wake the paired Naga V3 Pro and select its dock connection to edit lighting.";
    for &lang in Language::ALL {
        lang.activate();
        assert_eq!(notice(message), tr(message));
        assert!(notice(message).contains("Naga V3 Pro"));
    }
    Language::English.activate();
}

#[test]
fn translate_each_import_line_once_without_changing_user_text() {
    Language::Japanese.activate();
    assert_eq!(
        notice(
            "Skipped macro Save · “Save” row 2 references a missing or ambiguous macro “Delete”"
        ),
        trf!(
            "Skipped macro {0} · {1}",
            "Save",
            trf!(
                "“{0}” row {1} references a missing or ambiguous macro “{2}”",
                "Save",
                2,
                "Delete"
            )
        )
    );
    let report = notice(
        "1 profile recognized across 1 device · 0 new profiles\nMacro · Save → {1}\nNew macro",
    );
    let mut lines = report.lines();
    let totals = lines.next().unwrap();
    assert!(totals.contains('1') && totals.contains('0') && !totals.contains("profile"));
    assert_eq!(lines.next(), Some("マクロ · Save → {1}"));
    assert_eq!(lines.next(), Some(tr("New macro")));
    assert!(lines.next().is_none());
    assert_eq!(
        notice("Turbo Left click"),
        trf!("Turbo {0}", tr("Left click"))
    );
    assert_eq!(
        notice("Hold   Left click + Back"),
        trf!(
            "Hold   {0}",
            format!("{} + {}", tr("Left click"), tr("Back"))
        )
    );
    assert_eq!(notice("DPI Next"), "次の DPI ステージ");
    assert_eq!(notice("Static #1F00AC"), trf!("Static #{0}", "1F00AC"));
    assert_eq!(
        notice("Save · 2 live button assignments and DPI verified"),
        trf!(
            "{0} · {1} live button assignments and DPI verified",
            "Save",
            2
        )
    );
    Language::English.activate();
}

#[test]
fn recovery_and_import_summaries_keep_paths_and_translate_appended_notices() {
    Language::Japanese.activate();
    let recovered = notice(
        "2 profiles and 3 macros can be restored.\nSave\n\nSkipped items, unresolved calls and selection changes\nInvalid catalog data",
    );
    assert_eq!(
        recovered,
        format!(
            "{}\n\n{}\n{}",
            trf!(
                "{0} profiles and {1} macros can be restored.\n{2}",
                2,
                3,
                "Save"
            ),
            tr("Skipped items, unresolved calls and selection changes"),
            tr("Invalid catalog data")
        )
    );
    let summary = notice(
        "2 profiles checked · 1 new profiles · 3 new macros\n5 button assignments · 6 unsupported, missing or duplicate assignments skipped.\n7 new connection settings · 8 new local preferences · 9 invalid or unsupported setting values skipped. Device unchanged.\n2 import warnings\nInvalid catalog data\nIncomplete profile index",
    );
    assert!(!summary.contains("profiles checked"));
    let warnings = trf!(
        "{0} import warnings\n{1}",
        2,
        format!(
            "{}\n{}",
            tr("Invalid catalog data"),
            tr("Incomplete profile index")
        )
    );
    assert!(summary.ends_with(&warnings), "{summary}");
    let single = notice(
        "No profiles or macros could be imported. Check the selected Synapse 4 database and categories. Nothing was saved.\n1 import warning\nInvalid catalog data",
    );
    assert!(single.ends_with(&trf!("1 import warning\n{0}", tr("Invalid catalog data"))));
    assert!(!single.contains("could be imported"));
    Language::English.activate();
}

#[test]
fn stand_action_reviews_translate_only_the_sensor_and_result() {
    let before = Language::current();
    for &language in Language::ALL {
        language.activate();
        let report = notice(
            "Base Station V3 Chroma · Save · Delete · Stand action · Lifting a headset · Chroma · Preview only · Wave\nSave · Stand action · Placing a headset back · Playback device · Conflicting actions",
        );
        assert!(report.starts_with("Base Station V3 Chroma · Save · Delete · "));
        assert!(report.contains(tr("Lifting a headset")));
        assert!(report.contains(tr("Preview only")) && report.contains(tr("Wave")));
        assert!(report.contains("\nSave · ") && report.contains(tr("Playback device")));
        assert!(
            report.ends_with(tr("Conflicting actions")),
            "{language:?} {report}"
        );
        let warning = notice(
            "1 import warning\nSave · Stand action · Automations · Unknown · Incomplete action",
        );
        assert!(warning.ends_with(tr("Incomplete action")) && warning.contains(tr("Stand action")));
        if language == Language::German {
            assert!(report.contains("Widersprüchliche Aktionen"));
        }
    }
    before.activate();
}

#[test]
fn skipped_assignments_keep_key_legends_and_names_with_separators() {
    Language::Japanese.activate();
    let report = notice(
        "Nothing to store. Kept locally:\nStandard · Delete → Save · Move → Settings · Special key · local playback\nHyperShift · Volume up → Home · Reserved by Function Key Primary",
    );
    let rows = format!(
        "{} · Delete → Save · Move → Settings · {}\nHyperShift · {} → Home · {}",
        tr("Standard"),
        tr("Special key · local playback"),
        tr("Volume up"),
        tr("Reserved by Function Key Primary")
    );
    assert_eq!(report, trf!("Nothing to store. Kept locally:\n{0}", rows));
    assert!(!report.contains("Special key"));
    Language::English.activate();
}

#[test]
fn assignment_reviews_only_translate_function_labels() {
    Language::Japanese.activate();
    assert_eq!(
        notice(
            "ROCCAT macro “Save” · Choose “Toggle continuous playback” when assigning it to match Swarm."
        ),
        trf!(
            "ROCCAT macro “{0}” · Choose “{1}” when assigning it to match Swarm.",
            "Save",
            tr("Toggle continuous playback")
        )
    );
    let warning = notice(
        "SteelSeries macro “Save” · repeat 4 times with a 65 ms interval on release is a separate binding option. Imported the original timeline.",
    );
    let mode = format!(
        "{} · {} · {}",
        trf!("repeat {0} times", 4),
        trf!("with a {0} ms interval", 65),
        tr("on release")
    );
    assert_eq!(
        warning,
        trf!(
            "SteelSeries macro “{0}” · {1} is a separate binding option. Imported the original timeline.",
            "Save",
            mode
        )
    );
    assert!(!warning.contains("repeat"));
    assert_eq!(
        notice("Skipped Standard · Scroll up · unsupported action 3"),
        trf!(
            "Skipped {0} · {1} · unsupported action {2}",
            tr("Standard"),
            tr("Scroll up"),
            3
        )
    );
    assert_eq!(
        notice("Invalid image for Key 3"),
        trf!("Invalid image for {0}", trf!("Key {0}", 3))
    );
    assert_eq!(
        notice("Wrong frame size for Trackpad LCD"),
        trf!("Wrong frame size for {0}", tr("Trackpad LCD"))
    );
    assert_eq!(
        notice("Delete is protected"),
        trf!("{0} is protected", "Delete")
    );
    assert_eq!(
        notice("Settings cannot store Macro on Scroll up"),
        trf!(
            "{0} cannot store {1} on {2}",
            "Settings",
            tr("Macro"),
            tr("Scroll up")
        )
    );
    Language::English.activate();
}

#[test]
fn shortcut_recovery_localizes_both_diagnostics() {
    let original = Language::current();
    let errors = [
        "Advanced Shortcut Control input closed",
        "Advanced Shortcut Control device lease lost",
    ];
    for &language in Language::ALL {
        language.activate();
        for pattern in [
            "Advanced Shortcut Control input release: {0}; restoration: {1}",
            "Advanced Shortcut Control input: {0}; restore: {1}",
            "{0}; Advanced Shortcut Control cleanup: {1}",
        ] {
            let actual = notice(render(pattern, &errors));
            assert_eq!(
                actual,
                render(tr(pattern), &[tr(errors[0]), tr(errors[1])]),
                "{language:?} · {pattern}"
            );
        }
    }
    original.activate();
}

#[test]
fn partial_onboard_save_keeps_the_profile_name_and_explains_exclusions() {
    let original = Language::current();
    for &language in Language::ALL {
        language.activate();
        let result = notice(
            "Saved and verified the reviewed changes for “Settings” in slot 2. Excluded items stayed local.\nChoose Activate to use it.",
        );
        assert_eq!(
            result,
            format!(
                "{}\n{}",
                trf!(
                    "Saved and verified the reviewed changes for “{0}” in slot {1}. Excluded items stayed local.",
                    "Settings",
                    2
                ),
                tr("Choose Activate to use it.")
            ),
            "{language:?}"
        );
        for text in [
            "To restore profile cycling on both layers, set the profile button to Cycle up on Standard and HyperShift, then review again.",
            "Both replies already show Cycle up. The profile button will stay unchanged.",
        ] {
            assert_eq!(notice(text), tr(text));
        }
    }
    original.activate();
}

#[test]
fn skipped_unverified_button_uses_the_localized_control_name() {
    let original = Language::current();
    for &language in Language::ALL {
        language.activate();
        let message =
            notice("Skipped Scroll click. The mouse did not distinguish Standard from HyperShift.");
        assert_eq!(
            message,
            trf!(
                "Skipped {0}. The mouse did not distinguish Standard from HyperShift.",
                tr("Scroll click")
            ),
            "{language:?}"
        );
    }
    original.activate();
}

#[test]
fn local_macro_diagnostics_keep_called_names_and_translate_editor_rows() {
    for &lang in Language::ALL {
        lang.activate();
        let reason = "Choose a desktop macro shortcut to type Unicode text.";
        assert_eq!(
            notice(format!("Macro Save · Row 2 · {reason}")),
            trf!(
                "Macro {0} · {1}",
                "Save",
                format!("{} · {}", trf!("Row {0}", 2), tr(reason))
            )
        );
    }
}

#[test]
fn nested_diagnostics_keep_names_and_identifiers_intact() {
    Language::Japanese.activate();
    let message = notice("Skipped Save · Row 7: Empty macro");
    let reason = format!("{}: {}", trf!("Row {0}", 7), tr("Empty macro"));
    assert_eq!(message, trf!("Skipped {0} · {1}", "Save", reason));
    assert!(!message.contains("Empty macro"));
    assert_eq!(
        notice("Digital · 46% · Rapid Trigger"),
        trf!("Digital · {0}% · Rapid Trigger", 46)
    );
    assert_eq!(
        notice("Audio EQ · Movie"),
        trf!("Audio EQ · {0}", tr("Movie"))
    );
    assert_eq!(
        notice("Charging brightness has changed. Check fast charging brightness before retrying."),
        trf!(
            "{0}. Check fast charging brightness before retrying.",
            tr("Charging brightness has changed")
        )
    );
    assert_eq!(
        notice("Switch profile · Save: Empty macro"),
        trf!("Switch profile · {0}", "Save: Empty macro")
    );
    assert_eq!(
        notice("Default microphone · Save"),
        trf!("Default microphone · {0}", "Save")
    );
    assert_eq!(notice("Row two"), "Row two");
    assert_eq!(
        notice("Could not check Gaming mode, zone-7. Left those settings alone."),
        trf!(
            "Could not check {0}. Left those settings alone.",
            format!("{}, zone-7", tr("Gaming mode"))
        )
    );
    let fan = notice(
        "Fan session stopped.\nFan settings changed outside UnSynapsed\nCheck the fan settings.",
    );
    assert_eq!(
        fan,
        format!(
            "{}\n{}\n{}",
            tr("Fan session stopped."),
            tr("Fan settings changed outside UnSynapsed"),
            tr("Check the fan settings.")
        )
    );
    assert!(!fan.contains("Fan "));
    let wanted = format!("{} · {}", tr("Manual"), trf!("{0} RPM", 1250));
    let got = format!("{} · 65%", tr("Quiet"));
    assert_eq!(
        notice("Fan 2 did not confirm Manual · 1250 RPM. Device reported Quiet · 65%."),
        trf!(
            "Fan {0} did not confirm {1}. Device reported {2}.",
            2,
            wanted,
            got
        )
    );
    assert_eq!(
        notice("Firmware setting Off preset · Software target 2250 RPM"),
        trf!(
            "Firmware setting {0} · Software target {1} RPM",
            tr("Off preset"),
            2250
        )
    );
    let reading = "Power on · fan setting unavailable (0D/90 EA 06 B5)";
    let state = trf!(
        "Power on · fan setting unavailable (0D/90 {0} {1} {2})",
        "EA",
        "06",
        "B5"
    );
    assert_eq!(
        notice(format!("The pad now reports {reading}.")),
        trf!("The pad now reports {0}.", state)
    );
    for cap in [
        "Up to 1,000 Hz while two devices are paired to the dock.",
        "Up to 2,000 Hz while two devices are paired to the dock.",
    ] {
        assert_eq!(
            notice(format!("Slot 2 saved rate 8000 Hz. {cap}")),
            format!(
                "{} {}",
                trf!("Slot {0} saved rate {1} Hz.", 2, 8000),
                tr(cap)
            )
        );
    }
    assert_eq!(
        notice(
            "Slot 2 saved rate 8000 Hz. With two devices paired, 2,000 Hz requires a live rate reading and mouse firmware 3.0.1.0 or later."
        ),
        format!(
            "{} {}",
            trf!("Slot {0} saved rate {1} Hz.", 2, 8000),
            trf!(
                "With two devices paired, 2,000 Hz requires a live rate reading and mouse firmware {0} or later.",
                "3.0.1.0"
            )
        )
    );
    assert_eq!(
        notice("Polling change unconfirmed. The rate in profile 2 now reads 8000 Hz"),
        trf!(
            "Polling change unconfirmed. The {0} now reads {1} Hz",
            trf!("rate in profile {0}", 2),
            8000
        )
    );
    assert_eq!(
        notice("Polling change unconfirmed. Could not read the live rate"),
        trf!(
            "Polling change unconfirmed. Could not read the {0}",
            tr("live rate")
        )
    );
    let plate = format!(
        "{}, {}, {}",
        trf!("profile {0}", 1),
        tr("Standard"),
        trf!("{0}-button plate, button {1} (ID {2})", 12, 3, 42)
    );
    assert_eq!(
        notice(
            "Skipped unsupported action on profile 1, Standard, 12-button plate, button 3 (ID 42)."
        ),
        trf!("Skipped unsupported action on {0}.", plate)
    );
    assert_eq!(
        notice(
            "Unknown action 0x9F in profile 1, Standard, 12-button plate, button 3 (ID 42). This assignment could use a macro slot that appears free. Review the assignment before uploading."
        ),
        trf!(
            "Unknown action 0x{0} in {1}. This assignment could use a macro slot that appears free. Review the assignment before uploading.",
            "9F",
            plate
        )
    );
    assert_eq!(
        notice("Select a local profile on row 3."),
        trf!("Select a local profile on row {0}.", 3)
    );
    assert_eq!(
        notice("Select a local lighting scene on row 4."),
        trf!("Select a local lighting scene on row {0}.", 4)
    );
    assert_eq!(
        notice("Reconnect the selected Microphone input."),
        trf!("Reconnect the selected {0} input.", tr("Microphone"))
    );
    assert_eq!(
        notice("Reconnect the Voice Chat output or select a new one."),
        trf!(
            "Reconnect the {0} output or select a new one.",
            tr("Voice Chat")
        )
    );
    assert_eq!(
        notice("Refreshing onboard profile • Empty macro"),
        trf!("Refreshing onboard profile • {0}", tr("Empty macro"))
    );
    Language::English.activate();
}

#[test]
fn worker_updates_localize_audio_actuation_and_optional_polling_warnings() {
    Language::Japanese.activate();
    assert_eq!(
        notice("Mic preview stopped. Device changed"),
        trf!("{0} stopped. {1}", tr("Mic preview"), tr("Device changed"))
    );
    assert_eq!(
        notice("Microphone processing stopped. Device changed"),
        trf!(
            "{0} processing stopped. {1}",
            tr("Microphone"),
            tr("Device changed")
        )
    );
    assert_eq!(
        notice("Dual-Keypress Priority · Off · 2 entries"),
        trf!(
            "{0} · {1} · {2} entries",
            tr("Dual-Keypress Priority"),
            tr("Off"),
            2
        )
    );
    assert_eq!(
        notice("Brightness was not retained in slot 2"),
        trf!("{0} was not retained in slot {1}", tr("Brightness"), 2)
    );
    let suffix = "Automatic polling stopped. Check the original profile's rate.";
    let saved = trf!("Saved “{0}” to the mouse", "Save");
    assert_eq!(
        notice(format!("Saved “Save” to the mouse {suffix}")),
        format!("{saved} {}", tr(suffix))
    );
    Language::English.activate();
}

#[test]
fn setting_warnings_translate_control_names_and_keep_values() {
    Language::Japanese.activate();
    assert_eq!(
        notice("Unknown Field of View value. Read the camera again."),
        trf!(
            "Unknown {0} value. Read the camera again.",
            tr("Field of View")
        )
    );
    assert_eq!(
        notice("Unrecognized Switch Dead-Zone value 17. No safe baseline."),
        trf!(
            "Unrecognized {0} value {1}. No safe baseline.",
            tr("Switch Dead-Zone"),
            17
        )
    );
    assert_eq!(
        notice("Wrong profile in Thumbstick Mapping response"),
        trf!("Wrong profile in {0} response", tr("Thumbstick Mapping"))
    );
    assert_eq!(
        notice("Stick Assignment did not match after saving"),
        trf!("{0} did not match after saving", tr("Stick Assignment"))
    );
    Language::English.activate();
}

#[test]
fn mac_permissions_keep_iohid_codes_and_the_name_of_the_affected_device() {
    let exclusive = "macOS refused exclusive input access. The original controls remain active.";
    let shared = "macOS denied device access. Run without sudo and check Input Monitoring in Settings → Devices.";
    let approved = "macOS denied device access. Run without sudo and reconnect the device.";
    let post = "To send local shortcuts, request Accessibility in Settings → Devices.";
    for lang in [Language::Japanese, Language::German] {
        lang.activate();
        for (action, code, hint) in [
            ("Cannot open HID device", "0xE00002C1", exclusive),
            ("IOHID feature request failed", "0xE00002E2", shared),
            ("IOHID feature read failed", "0xE00002C1", approved),
        ] {
            assert_ne!(tr(hint), hint);
            assert_eq!(
                notice(format!(
                    "Tartarus Pro · Assignments saved. Local playback stopped. {action}: IOHID {code}: {hint}"
                )),
                trf!(
                    "{0} · Assignments saved. Local playback stopped. {1}",
                    "Tartarus Pro",
                    format!("{}: IOHID {code}: {}", tr(action), tr(hint))
                )
            );
        }
        assert_ne!(tr(post), post);
        assert_eq!(
            notice(format!(
                "Tartarus Pro · Assignments saved. Local playback stopped. {post}"
            )),
            trf!(
                "{0} · Assignments saved. Local playback stopped. {1}",
                "Tartarus Pro",
                tr(post)
            )
        );
    }
    Language::English.activate();
}

#[test]
fn keypad_errors_explain_missing_windows_support_in_the_selected_language() {
    let missing = "No compatible filter found. This remap needs an installed Razer filter. UnSynapsed Controls is not available for download.";
    let context = "Could not isolate the selected keypad inputs";
    for lang in [Language::Japanese, Language::German] {
        lang.activate();
        let detail = format!("{}: {}", tr(context), tr(missing));
        assert_ne!(tr(missing), missing);
        assert_eq!(
            notice(format!(
                "Tartarus V2 · Assignments saved. Local playback stopped. {context}: {missing}"
            )),
            trf!(
                "{0} · Assignments saved. Local playback stopped. {1}",
                "Tartarus V2",
                detail
            )
        );
        assert_eq!(
            notice(format!("Keypad, wheel and thumbstick\n{missing}")),
            format!("{}\n{}", tr("Keypad, wheel and thumbstick"), tr(missing))
        );
    }
    Language::English.activate();
}

#[test]
fn keypad_restore_errors_keep_the_device_id_and_the_desktop_interruption() {
    let desktop = "The Windows desktop changed. Local playback stopped.";
    let failure = "Input connection changed";
    for lang in [Language::Japanese, Language::German] {
        lang.activate();
        let cause = trf!(
            "Could not confirm the original mode on 1532:{0}. Reconnect the device. {1}",
            "022B",
            tr(failure)
        );
        let recovery = trf!(
            "Could not verify restoration of the original input mode. Reconnect the device before trying again. {0}",
            cause
        );
        let detail = format!("{}\n{}", recovery, tr(desktop));
        assert_eq!(
            notice(format!(
                "Tartarus V2 · Assignments saved. Local playback stopped. Could not verify restoration of the original input mode. Reconnect the device before trying again. Could not confirm the original mode on 1532:022B. Reconnect the device. {failure}\n{desktop}"
            )),
            trf!(
                "{0} · Assignments saved. Local playback stopped. {1}",
                "Tartarus V2",
                detail
            )
        );
    }
    Language::English.activate();
}

#[test]
fn windows_keypad_link_hint_preserves_individual_filter_results() {
    let details = "Keypad and thumbstick\nRazer filter detected. Synapse can stay closed.\n\nWheel\nNo compatible filter found. This remap needs an installed Razer filter. UnSynapsed Controls is not available for download.\n\nThis check reads device information only. Use Test replacement to verify your selected controls.";
    for &lang in Language::ALL {
        lang.activate();
        let message = notice(format!(
            "{details}\n\nLinked Games → Local profiles can remap ordinary keys without a device filter. Review this profile first. These mappings affect all keyboards while the linked app has focus. Some games ignore software input."
        ));
        assert_eq!(
            message,
            trf!(
                "{0}\n\nLinked Games → Local profiles can remap ordinary keys without a device filter. Review this profile first. These mappings affect all keyboards while the linked app has focus. Some games ignore software input.",
                notice(details)
            )
        );
        assert!(message.contains(tr("Keypad and thumbstick")));
        assert!(message.contains(tr("Wheel")));
        assert!(message.contains(tr("Linked Games")));
        assert!(message.contains(tr("Local profiles")));
    }
    Language::English.activate();
}

#[test]
fn grouped_checks_translate_device_status_and_readback_details() {
    Language::Japanese.activate();
    assert_eq!(
        notice("Unexpected headset response header for 0568 command 2A"),
        trf!(
            "Unexpected headset response header for {0} command {1}",
            "0568",
            "2A"
        )
    );
    let body = format!(
        "{}\n{}",
        tr("Keyboard wheel"),
        tr("UnSynapsed Controls detected.")
    );
    assert_eq!(
        notice(
            "Keyboard wheel\nUnSynapsed Controls detected.\n\nThis check reads device information only. Use Test replacement to verify your selected controls."
        ),
        trf!(
            "{0}\n\nThis check reads device information only. Use Test replacement to verify your selected controls.",
            body
        )
    );
    assert_eq!(
        notice(
            "Sleep after inactivity returned 1 min 50 sec after requesting 2 min 0 sec. Refresh to check the device."
        ),
        trf!(
            "{0} returned {1} after requesting {2}. Refresh to check the device.",
            tr("Sleep after inactivity"),
            trf!("{0} min {1} sec", 1, 50),
            trf!("{0} min {1} sec", 2, 0)
        )
    );
    assert_eq!(
        notice(
            "Device changed Automatic polling is off. Refresh the mouse and check the original profile's rate."
        ),
        trf!(
            "{0} Automatic polling is off. Refresh the mouse and check the original profile's rate.",
            tr("Device changed")
        )
    );
    assert_eq!(
        notice(
            "Device changed. Could not confirm recovery (Keyboard wheel disconnected). Read the headset again."
        ),
        trf!(
            "{0}. Could not confirm recovery ({1}). Read the headset again.",
            tr("Device changed"),
            tr("Keyboard wheel disconnected")
        )
    );
    assert_eq!(
        notice("Macro Save is missing from the mouse. Reassign it in Customize"),
        trf!(
            "{0} is missing from the mouse. Reassign it in Customize",
            "Macro Save"
        )
    );
    assert_eq!(
        notice(
            "Delete already has a game action. Choose one assignment or disable its local trigger."
        ),
        trf!(
            "{0} already has a game action. Choose one assignment or disable its local trigger.",
            "Delete"
        )
    );
    Language::English.activate();
}

#[test]
fn fan_and_charging_reports_translate_modes_and_preserve_hardware_codes() {
    Language::Japanese.activate();
    let prompt = notice(
        "Use “Save” on Blade and follow power changes?\n\nPlugged In    Custom · Auto · CPU Boost / GPU High\nOn Battery    Balanced · Auto\n\nThe current preset applies now. Manual curves use local sensors while UnSynapsed runs. Slower speeds can increase temperatures. Stopping returns managed fans to Auto. The performance mode may persist.",
    );
    assert!(prompt.contains(&format!("CPU {} / GPU {}", tr("Boost"), tr("High"))));
    assert!(prompt.contains("Save") && prompt.contains("Blade"));
    assert_eq!(
        notice("Battery 1 fan reported mode 2 (manual) instead of 0 (auto)"),
        trf!(
            "{0} fan reported mode {1} ({2}) instead of {3} ({4})",
            tr("Battery 1"),
            2,
            tr("manual"),
            0,
            tr("auto")
        )
    );
    assert_eq!(
        notice("The microphone did not confirm Automatic Gain Control. Refresh the device."),
        trf!(
            "The microphone did not confirm {0}. Refresh the device.",
            tr("Automatic Gain Control")
        )
    );
    assert_eq!(
        notice("The charging pad did not confirm Charging brightness"),
        trf!(
            "The charging pad did not confirm {0}",
            tr("Charging brightness")
        )
    );
    assert_eq!(
        notice("Check fan control immediately. Auto could not be confirmed for CPU, Battery 2"),
        trf!(
            "Check fan control immediately. Auto could not be confirmed for {0}",
            format!("CPU, {}", tr("Battery 2"))
        )
    );
    Language::English.activate();
}

#[test]
fn sensor_recovery_keeps_the_original_status_and_the_reason_in_each_language() {
    let previous = Language::current();
    let context = "Change could not be verified. Read the device again";
    for &language in Language::ALL {
        language.activate();
        for (outcome, translated, class, command) in [
            (
                "Previous sensitivity restored",
                tr("Previous sensitivity restored").to_string(),
                "0B",
                "13",
            ),
            (
                "Previous thumbstick mode restored",
                tr("Previous thumbstick mode restored").to_string(),
                "02",
                "38",
            ),
            (
                "Could not verify restoration. Check the previous surface",
                trf!(
                    "Could not verify restoration. {0}",
                    tr("Check the previous surface")
                ),
                "0B",
                "05",
            ),
            (
                "Could not verify recovery of the previous sensitivity. Another curve is now present",
                trf!(
                    "Could not verify recovery of the previous sensitivity. {0}",
                    tr("Another curve is now present")
                ),
                "0B",
                "13",
            ),
            (
                "Could not verify restoration of the previous thumbstick mode. Another controller changed the thumbstick mode",
                trf!(
                    "Could not verify restoration of the previous thumbstick mode. {0}",
                    tr("Another controller changed the thumbstick mode")
                ),
                "02",
                "39",
            ),
        ] {
            for (cause, status) in [
                (
                    format!("{class}/{command} device status 3"),
                    trf!("{0}/{1} device status {2}", class, command, 3),
                ),
                (
                    format!("{class}/{command} unsupported"),
                    trf!("{0}/{1} unsupported", class, command),
                ),
            ] {
                assert_eq!(
                    notice(format!("{context}: {outcome}: {cause}")),
                    format!("{}: {translated}: {status}", tr(context)),
                    "{language:?}"
                );
            }
        }
    }
    previous.activate();
}

#[test]
fn a_failed_fan_restore_keeps_the_warning_and_device_status_in_every_language() {
    let previous = Language::current();
    let setting = "Check the current performance settings. ";
    let count = "Could not confirm restoration on 2 fan(s). Check power and refresh the controller immediately";
    let warning = "Check fan control immediately. Auto could not be confirmed for GPU, Battery 2";
    for &language in Language::ALL {
        language.activate();
        let detail = trf!(
            "Check fan control immediately. Auto could not be confirmed for {0}",
            format!("GPU, {}", tr("Battery 2"))
        );
        let header = trf!(
            "Could not confirm restoration on {0} fan(s). Check power and refresh the controller immediately",
            2
        );
        let status = trf!("{0}/{1} unsupported", "0D", "01");
        let prefix = trf!("Check the current performance settings. {0}", &header);
        assert_eq!(
            notice(format!("{setting}{count}\n{warning}: 0D/01 unsupported")),
            format!("{prefix}\n{detail}: {status}"),
            "{language:?}"
        );
        assert_eq!(
            notice(format!("{setting}{count}: 0D/01 unsupported")),
            format!("{prefix}: {status}"),
            "{language:?}"
        );
        assert_eq!(
            notice(format!("{warning}: 0D/01 unsupported")),
            format!("{detail}: {status}"),
            "{language:?}"
        );
    }
    previous.activate();
}

#[test]
fn an_incomplete_slot_or_switch_edit_keeps_the_next_step_and_diagnostic() {
    let previous = Language::current();
    for &language in Language::ALL {
        language.activate();
        for (outcome, translated, class, command) in [
            (
                "Onboard slot 2 may be incomplete. Inspect it before retrying",
                trf!(
                    "Onboard slot {0} may be incomplete. Inspect it before retrying",
                    2
                ),
                "05",
                "08",
            ),
            (
                "Could not confirm creation. Inspect onboard slot 2 before retrying",
                trf!(
                    "Could not confirm creation. Inspect onboard slot {0} before retrying",
                    2
                ),
                "05",
                "02",
            ),
            (
                "Could not restore 2 actuation reports. Read the device again",
                trf!(
                    "Could not restore {0} actuation reports. Read the device again",
                    2
                ),
                "02",
                "1A",
            ),
        ] {
            assert_eq!(
                notice(format!("{outcome}: {class}/{command} unsupported")),
                format!(
                    "{translated}: {}",
                    trf!("{0}/{1} unsupported", class, command)
                ),
                "{language:?}"
            );
        }
        let stale = "Device profiles changed. Review again";
        let title = |field| trf!("Could not restore {0}", tr(field));
        assert_eq!(
            notice(format!(
                "Could not restore Stick Assignment: {stale}\nCould not restore Response: {stale}: 02/45 device status 3"
            )),
            format!(
                "{}: {}\n{}: {}: {}",
                title("Stick Assignment"),
                tr(stale),
                title("Response"),
                tr(stale),
                trf!("{0}/{1} device status {2}", "02", "45", 3)
            ),
            "{language:?}"
        );
    }
    previous.activate();
}

#[test]
fn recovery_details_keep_field_labels_separate_from_error_context() {
    let previous = Language::current();
    let context = "Change could not be verified. Read the device again";
    for &language in Language::ALL {
        language.activate();
        let named = "Save: Escape · 1";
        assert_eq!(
            notice(format!("Onboard slot 2 · {named}")),
            trf!("Onboard slot {0} · {1}", 2, named),
            "{language:?}"
        );
        // Some literal control names include a colon too.
        let display = "THX Cinema: Bright Room";
        assert_eq!(
            notice(format!("Unconfirmed {display} edit")),
            trf!("Unconfirmed {0} edit", tr(display)),
            "{language:?}"
        );
        let restored = "Previous sensitivity restored";
        for cause in [
            "Sensitivity was not confirmed",
            "Sensitivity changed while reading",
        ] {
            assert_eq!(
                notice(format!("{context}: {restored}: {cause}")),
                format!("{}: {}: {}", tr(context), tr(restored), tr(cause)),
                "{language:?}"
            );
        }
        assert_eq!(
            notice("Could not restore Stick Assignment: Response did not match after saving"),
            format!(
                "{}: {}",
                trf!("Could not restore {0}", tr("Stick Assignment")),
                trf!("{0} did not match after saving", tr("Response"))
            ),
            "{language:?}"
        );
        assert_eq!(
            notice("Unexpected sensitivity data at point 24: 0B/13 unsupported"),
            format!(
                "{}: {}",
                trf!("Unexpected sensitivity data at point {0}", 24),
                trf!("{0}/{1} unsupported", "0B", "13")
            ),
            "{language:?}"
        );
    }
    previous.activate();
}

#[test]
fn a_slot_error_translates_the_setting_and_both_thumbstick_failures() {
    let previous = Language::current();
    let context = "Profile storage could not be verified. Partial changes may remain. Refresh before retrying";
    let peer = "Controller or active profile changed. Read controls again";
    for &language in Language::ALL {
        language.activate();
        assert_eq!(
            notice(format!(
                "{context}: Could not store Right trigger in slot 2: Trigger recovery incomplete. Trigger was edited by another controller: 0C/16 device status 4"
            )),
            format!(
                "{}: {}: {}: {}",
                tr(context),
                trf!("Could not store {0} in slot {1}", tr("Right trigger"), 2),
                trf!(
                    "Trigger recovery incomplete. {0}",
                    tr("Trigger was edited by another controller")
                ),
                trf!("{0}/{1} device status {2}", "0C", "16", 4)
            ),
            "{language:?}"
        );
        assert_eq!(
            notice(format!(
                "{context}: Could not store Prevent double deadzones in slot 2: Could not restore both thumbsticks. Right Thumbstick: {peer}\nLeft Thumbstick: Unexpected zone settings for Left Thumbstick: 0C/05 device status 4"
            )),
            format!(
                "{}: {}: {}\n{}: {}: {}",
                tr(context),
                trf!(
                    "Could not store {0} in slot {1}",
                    tr("Prevent double deadzones"),
                    2
                ),
                trf!(
                    "Could not restore both thumbsticks. {0}",
                    format!("{}: {}", tr("Right Thumbstick"), tr(peer))
                ),
                tr("Left Thumbstick"),
                trf!("Unexpected zone settings for {0}", tr("Left Thumbstick")),
                trf!("{0}/{1} device status {2}", "0C", "05", 4)
            ),
            "{language:?}"
        );
    }
    previous.activate();
}

#[test]
fn controller_recovery_translates_the_failed_field_and_command() {
    let previous = Language::current();
    let context = "Change could not be verified. Read the device again";
    for &language in Language::ALL {
        language.activate();
        for (outcome, translated, op) in [
            (
                "Trigger recovery incomplete. Trigger was edited by another controller",
                trf!(
                    "Trigger recovery incomplete. {0}",
                    tr("Trigger was edited by another controller")
                ),
                "16",
            ),
            (
                "Could not restore both thumbsticks. Left Thumbstick: Controller or active profile changed. Read controls again",
                trf!(
                    "Could not restore both thumbsticks. {0}",
                    format!(
                        "{}: {}",
                        tr("Left Thumbstick"),
                        tr("Controller or active profile changed. Read controls again")
                    )
                ),
                "05",
            ),
            (
                "Check vibration motors [5] in profile 1. Recovery could not be verified",
                trf!(
                    "Check vibration motors {0} in profile {1}. Recovery could not be verified",
                    "[5]",
                    "1"
                ),
                "06",
            ),
        ] {
            let status = trf!("{0}/{1} device status {2}", "0C", op, 4);
            assert_eq!(
                notice(format!("{context}: {outcome}: 0C/{op} device status 4")),
                format!("{}: {translated}: {status}", tr(context)),
                "{language:?}"
            );
        }
    }
    previous.activate();
}

#[test]
fn lighting_recovery_translates_the_whole_chain_and_preserves_the_command() {
    let previous = Language::current();
    let context = "Lighting could not be verified. Partial changes may remain. Read controls again";
    for &language in Language::ALL {
        language.activate();
        for (warning, translated) in [
            (
                "Lighting changed during recovery",
                tr("Lighting changed during recovery").to_string(),
            ),
            (
                "Lighting recovery incomplete. Check the affected zones (1)",
                trf!(
                    "Lighting recovery incomplete. Check the affected zones ({0})",
                    "1"
                ),
            ),
        ] {
            for (cause, status) in [
                (
                    "0F/02 device status 4",
                    trf!("{0}/{1} device status {2}", "0F", "02", "4"),
                ),
                ("0F/02 unsupported", trf!("{0}/{1} unsupported", "0F", "02")),
            ] {
                assert_eq!(
                    notice(format!("{context}: {warning}: {cause}")),
                    format!("{}: {translated}: {status}", tr(context)),
                    "{language:?}"
                );
            }
        }
        assert_eq!(notice("themes/demo unsupported"), "themes/demo unsupported");
    }
    previous.activate();
}

#[test]
fn stopped_cooling_keeps_the_model_and_translates_the_tick_and_release_failures() {
    let previous = Language::current();
    let model = crate::catalog::PRODUCTS[&0x02e0].name;
    let message = format!(
        "{model} (2)\nAutomatic fan control stopped.\nTemperature sampling was interrupted\nCheck fan control immediately. Auto could not be confirmed for CPU, Battery 2\nRead the current fan settings."
    );
    for &language in Language::ALL {
        language.activate();
        assert_eq!(
            notice(&message),
            format!(
                "{model} (2)\n{}\n{}\n{}\n{}",
                tr("Automatic fan control stopped."),
                tr("Temperature sampling was interrupted"),
                trf!(
                    "Check fan control immediately. Auto could not be confirmed for {0}",
                    format!("{}, {}", tr("CPU"), tr("Battery 2"))
                ),
                tr("Read the current fan settings.")
            ),
            "{language:?}"
        );
    }
    previous.activate();
}

#[test]
fn audio_report_errors_keep_the_command_and_status_in_all_languages() {
    let previous = Language::current();
    for &language in Language::ALL {
        language.activate();
        for (message, translated) in [
            (
                "Unconfirmed Audio Equalizer edit: Headset equalizer changed. Read again.",
                format!(
                    "{}: {}",
                    trf!("Unconfirmed {0} edit", tr("Audio Equalizer")),
                    tr("Headset equalizer changed. Read again.")
                ),
            ),
            (
                "Unexpected haptic response (8C/89 [01, 00, D8, 00, 13])",
                trf!(
                    "Unexpected haptic response (8C/89 {0})",
                    "[01, 00, D8, 00, 13]"
                ),
            ),
            (
                "Audio reply 0F/80 declares 80 data bytes, but only 54 fit",
                trf!(
                    "Audio reply {0}/{1} declares {2} data bytes, but only {3} fit",
                    "0F",
                    "80",
                    80,
                    54
                ),
            ),
            (
                "Invalid checksum for audio reply 08/87 (transaction 1E, status 02)",
                trf!(
                    "Invalid checksum for audio reply {0}/{1} (transaction {2}, status {3})",
                    "08",
                    "87",
                    "1E",
                    "02"
                ),
            ),
        ] {
            assert_eq!(notice(message), translated, "{language:?}");
            if language != Language::English {
                assert_ne!(translated, message, "{language:?}");
            }
        }
    }
    previous.activate();
}

#[test]
fn translate_readback_values_and_keep_hexadecimal_identifiers() {
    Language::Japanese.activate();
    let error =
        notice("No matching reply to 1F 04/85. Wake the device and close other controllers");
    assert!(error.contains("1F 04/85") && !error.contains("No matching reply"));
    let power = notice("Invalid cooling pad power status (00/B7 [06])");
    assert!(power.contains("00/B7 [06]") && !power.contains("Invalid cooling"));
    let hint = "If the mouse is on the charging pad, lift it off and move it to wake it.";
    let message = notice(format!(
        "Requested Tactile, Free-Spin for enabled wheel modes. The mouse reported Tactile. {hint}"
    ));
    assert!(message.contains(tr("Free-Spin")) && message.contains(tr("enabled wheel modes")));
    assert!(message.ends_with(tr(hint)) && !message.contains("lift it off"));
    assert_eq!(
        notice(
            "Requested level 3 of 5 for scroll acceleration level. The mouse reported level 2 of 5."
        ),
        trf!(
            "Requested {0} for {1}. The mouse reported {2}.{3}",
            trf!("level {0} of 5", 3),
            tr("scroll acceleration level"),
            trf!("level {0} of 5", 2),
            ""
        )
    );
    Language::English.activate();
}

#[test]
fn installed_library_titles_translate_the_backup_and_account() {
    Language::Japanese.activate();
    assert_eq!(
        notice("Synapse 3 backup 2 · Account 4"),
        trf!("{0} · Account {1}", trf!("Synapse 3 backup {0}", 2), 4)
    );
    assert_eq!(
        notice("Synapse 2 · Account 7"),
        trf!("{0} · Account {1}", "Synapse 2", 7)
    );
    assert_eq!(notice("Logitech G HUB"), "Logitech G HUB");
    Language::English.activate();
}

#[test]
fn linux_dpi_reports_explain_the_driver_or_the_separate_permission() {
    let driver = "OpenRazer converts the DPI buttons to function keys. Local playback needs the original button reports.";
    let denied = "Linux denied access to the DPI buttons. Open Settings > Devices > Linux device permissions and expand DPI button access.";
    let other = "Linux denied access to this mouse’s button reports. Check USB input permissions.";
    for &language in Language::ALL {
        language.activate();
        for message in [driver, denied, other] {
            let shown = notice(message);
            assert_eq!(shown, tr(message));
            if language != Language::English {
                assert_ne!(shown, message);
            }
        }
        assert!(notice(driver).contains("OpenRazer"));
        assert!(notice(denied).contains(tr("Linux device permissions")));
        assert!(notice(denied).contains(tr("DPI button access")));
    }
    Language::English.activate();
}

#[test]
fn linux_permissions_keep_usb_identifiers_and_the_optional_rules_path() {
    Language::French.activate();
    let warning = "Linux denied access to USB 1532:05A0 interface 3. Open Settings > Devices > Linux device permissions for setup instructions.";
    let hint = "Or use devices/70-unsynapsed-audio.rules.";
    let localized = notice(warning);
    assert!(localized.contains("1532:05A0") && localized.contains('3'));
    assert!(localized.contains(tr("Linux device permissions")));
    let audio = notice(format!("{warning} {hint}"));
    assert_eq!(audio, format!("{localized} {}", tr(hint)));
    assert!(audio.contains("devices/70-unsynapsed-audio.rules"));
    Language::English.activate();
}

#[test]
fn complete_matches_preserve_opaque_values() {
    let pattern = Pattern::parse("Could not read “{0}” ({1})!").unwrap();
    assert_eq!(
        pattern
            .captures("Could not read “{1} · Save” (0D/90)!")
            .unwrap(),
        ["{1} · Save", "0D/90"]
    );
    assert_eq!(
        pattern.captures("Could not read “Save” (0D/90)! extra"),
        None
    );
    assert_eq!(pattern.captures("Other text “Save” (0D/90)!"), None);
    assert!(Pattern::parse("{0}: {1}").is_none());
}

#[test]
fn wayland_playback_errors_include_the_localized_settings_path() {
    let previous = Language::current();
    for &language in Language::ALL {
        language.activate();
        for cause in [
            "More than one keyboard interface matches. Identify the keyboard in Settings > Devices > Linux device permissions.",
            "Linux dropped input events. Start playback again.",
            "Paired keys must share a Linux input interface",
            "This Linux input also controls an unsupported device.",
            "Could not release the Linux input device",
            "Two devices use the same source key",
            "Linux key playback stopped",
            "Invalid Linux switch state",
            "Invalid paired key transition",
        ] {
            let error = format!("Local key playback stopped. {cause}");
            let translated = trf!("Local key playback stopped. {0}", tr(cause));
            assert_eq!(notice(&error), translated, "{language:?}");
            if language != Language::English {
                assert_ne!(tr(cause), cause, "{language:?}");
            }
            if cause.contains("Identify the keyboard") {
                for label in ["Settings", "Devices", "Linux device permissions"] {
                    assert!(translated.contains(tr(label)), "{language:?} {label}");
                }
            }
        }
    }
    previous.activate();
}

#[test]
fn wayland_screencast_errors_translate_context_and_cause() {
    let previous = Language::current();
    for &language in Language::ALL {
        language.activate();
        for cause in [
            "This desktop needs the ScreenCast portal",
            "This desktop needs an app ID. Go to Settings > Devices > Wayland, add the portal entry and retry.",
            "Wayland Ambient needs an unlocked, active desktop session with logind.",
            "Wayland Ambient requires PipeWire 0.3.50 or later.",
            "Desktop permission denied or cancelled.",
            "The desktop portal could not start this feature.",
            "The desktop portal did not respond in time. Try again.",
            "The desktop closed the session.",
            "Desktop portal disconnected",
            "Could not read the selected screen region.",
        ] {
            let error = format!("Ambient screen capture failed. {cause}");
            let translated = trf!("Ambient screen capture failed. {0}", tr(cause));
            assert_eq!(notice(&error), translated);
            if language != Language::English {
                assert_ne!(tr(cause), cause, "{language:?}");
            }
            let name = "Chroma Wireless ARGB Controller";
            let context = trf!("Stopped lighting for {0}", name);
            assert_eq!(
                notice(format!("Stopped lighting for {name}: {error}")),
                format!("{context}: {translated}"),
                "{language:?}"
            );
        }
    }
    previous.activate();
}

#[test]
fn paired_headset_check_and_mode_verification_keep_their_causes_translated() {
    let previous = Language::current();
    let lost = "Headset lighting could not be verified. Check the headset before trying again.";
    for &language in Language::ALL {
        language.activate();
        for message in [
            "Check headset lighting again.",
            "Select Spectrum Cycling on the headset and close other lighting apps first.",
            "Bluetooth device or value changed",
            "All lighting zones are off",
        ] {
            assert_eq!(notice(message), tr(message));
            assert_eq!(
                notice(format!("{lost}: {message}")),
                format!("{}: {}", tr(lost), tr(message))
            );
            if language != Language::English {
                assert_ne!(tr(lost), lost);
                assert_ne!(tr(message), message);
            }
        }
    }
    previous.activate();
}

#[test]
fn color_picker_labels_are_translated_in_every_language() {
    let previous = Language::current();
    let keys = [
        "Shade",
        "Drag to darken or lighten the active color. 50 keeps the selected color.",
        "Eyedropper",
        "Ambient preview",
        "Click the preview to pick a color.",
        "Open the Ambient preview to use the eyedropper.",
        "Swatches",
        "Save the active color as a swatch.",
        "Click a swatch to use its color. Right-click to remove it.",
    ];
    for &language in Language::ALL {
        language.activate();
        for key in keys {
            assert!(!tr(key).is_empty(), "{language:?} {key}");
            if language != Language::English {
                assert_ne!(tr(key), key, "{language:?} {key}");
            }
        }
    }
    previous.activate();
}

#[test]
fn studio_canvas_extras_are_translated_in_every_language() {
    let previous = Language::current();
    let keys = [
        "Selector",
        "Paint Bucket",
        "Clear Selection",
        "Canvas shortcuts",
        "C · Remove the applied effect from selected lights",
        "Copy Selected Effect",
        "Reset to Default",
        "Make all devices repositionable. Press ESC to exit this mode.",
        "Undo — Ctrl+Z · Redo — Ctrl+Shift+Z or Ctrl+Y",
        "Copy — Ctrl+C · Copy all layers — Ctrl+Shift+C",
        "Paste — Ctrl+V · Paste all layers — Ctrl+Shift+V",
        "Duplicate layer — Ctrl+D · Delete layer — Delete",
        "Save — Ctrl+S or Enter · Rename layer — Ctrl+E",
        "Selector S · Pen P · Paint Bucket B · Move M · Clear Selection C",
        "Exit Move — Esc · Fit all — Ctrl+Shift+F · Actual size — Ctrl+F",
        "Device names — Ctrl+L · Pan — Space + drag · Zoom — Ctrl + wheel",
        "Select lights — drag or Ctrl-click · Shift-drag adds · Alt-drag removes",
        "Select all or invert — All and Invert above the canvas",
        "Move device — drag the handle",
    ];
    for &language in Language::ALL {
        language.activate();
        for key in keys {
            assert!(!tr(key).is_empty(), "{language:?} {key}");
            if language != Language::English
                && !(language == Language::Spanish && key == "Selector")
            {
                assert_ne!(tr(key), key, "{language:?} {key}");
            }
        }
    }
    previous.activate();
}
