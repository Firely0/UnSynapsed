//! The worker also serves the CLI and may finish a job after a language
//! switch. Translate its status at the point of display. Never use this for
//! user text, device names or IDs. Prefer trf! where the arguments are known.
use super::{Language, render, tr};
use std::{collections::HashMap, sync::OnceLock};

struct Pattern {
    key: &'static str,
    parts: Vec<&'static str>,
    literal_len: usize,
}

impl Pattern {
    fn parse(key: &'static str) -> Option<Self> {
        let (start, rest) = key.split_once("{0}")?;
        let mut parts = vec![start];
        let mut rest = rest;
        while let Some((literal, hole)) = rest.split_once('{') {
            let (index, after) = hole.split_once('}')?;
            if literal.is_empty() || index.parse::<usize>().ok()? != parts.len() {
                return None;
            }
            parts.push(literal);
            rest = after;
        }
        parts.push(rest);
        // A bare separator or unit doesn't identify a message.
        key.chars().filter(|c| c.is_ascii_alphabetic()).nth(2)?;
        let literal_len = parts.iter().map(|part| part.len()).sum();
        Some(Self {
            key,
            parts,
            literal_len,
        })
    }

    fn captures<'a>(&self, text: &'a str) -> Option<Vec<&'a str>> {
        let (prefix, parts) = self.parts.split_first()?;
        let (suffix, inside) = parts.split_last()?;
        let mut rest = text.strip_prefix(prefix)?.strip_suffix(suffix)?;
        if self.key == "Device {0}"
            && !(rest.len() == 4 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return None;
        }
        // Reject missing separators before reserving space for the captures.
        if let Some(first) = inside.first()
            && !rest.contains(first)
        {
            return None;
        }
        let mut values = Vec::with_capacity(parts.len());
        for &separator in inside {
            let (value, after) = rest.split_once(separator)?;
            // Do not guess the boundary between two free-form arguments.
            if separator.trim().is_empty() {
                let byte = matches!(
                    self.key,
                    "Power on · fan setting unavailable (0D/90 {0} {1} {2})"
                        | "Invalid cooling pad power status (00/{0} {1})"
                        | "No matching reply to {0} {1}/{2}. Wake the device and close other controllers"
                ) && value.len() == 2
                    && value.bytes().all(|b| b.is_ascii_hexdigit());
                if value.is_empty() || (!byte && !value.bytes().all(|b| b.is_ascii_digit())) {
                    return None;
                }
            }
            values.push(value);
            rest = after;
        }
        if matches!(
            self.key,
            "Row {0}"
                | "Key {0}"
                | "{0} · row {1}"
                | "profile {0}"
                | "Slot {0}"
                | "Image {0}"
                | "Animation {0}"
                | "Synapse 3 backup {0}"
                | "{0} · Account {1}"
                | "rate in profile {0}"
        ) && (rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        values.push(rest);
        Some(values)
    }

    // These arguments are known control labels, not profile names or
    // other free-form text. Only localize explicitly identified values.
    fn first_argument_is_label(&self) -> bool {
        matches!(
            self.key,
            "Turbo {0}"
                | "Last verified HyperBoost step · {0}: {1}"
                | "Perfect 180 · {0} · {1}"
                | "{0} calibration verified."
                | "Audio EQ · {0}"
                | "Dolby · {0}"
                | "Current tracking · {0}"
                | "Switch dead-zone · {0}"
                | "Macro & keystroke interruption · {0}"
                | "Dual-purpose modifier keys · {0}"
                | "Continuous Rapid Trigger · {0}"
                | "Reconnect the selected {0} input."
                | "Reconnect the selected {0} output."
                | "Reconnect the {0} input or select a new one."
                | "Reconnect the {0} output or select a new one."
                | "The {0} button left software mode"
                | "{0} button · {1}"
                | "Turn off HDR before changing {0}"
                | "Unconfirmed {0} edit"
                | "Unknown {0} value. Read the camera again."
                | "Unrecognized {0} value {1}. No safe baseline."
                | "{0} did not match after saving"
                | "Incomplete {0} response"
                | "Wrong profile in {0} response"
                | "Incomplete {0} response in slot {1}"
                | "{0} changed on the microphone. Refresh it before editing."
                | "{0} changed or was not confirmed. Read again."
                | "{0} changed while adjusting brightness"
                | "{0} changed. Review the profile again"
                | "{0} does not support this preset. Choose an individual zone or another effect."
                | "{0} has no hardware preset on this connection"
                | "{0} is unavailable on this connection"
                | "{0} is unavailable. Choose another reading."
                | "{0} was changed by another controller"
                | "{0} shares a source with another channel."
                | "{0} shares a source with another channel. Pick a different source."
                | "{0} would feed audio back into itself. Choose a different source."
                | "{0} would feed back into its own source."
                | "{0} · {1} Hz unavailable on this receiver"
                | "{0} reported with an unsupported palette (0F/82 slot {1}, zone {2}, ID {3}, flags {4}, rate {5}, colors {6}, {7} bytes)"
                | "{0} (button ID {1})"
                | "Skipped {0} lighting · {1}"
                | "Skipped {0} record {1} · {2}"
                | "{0} temperature curve"
                | "{0} on row {1} cannot run in local playback"
                | "{0} on row {1} cannot run on the mouse"
                | "{0} · {1} active bands"
                | "{0} · {1} stored"
                | "{0} · Target {1} RPM"
                | "{0} · {1}% brightness · {2}% contrast"
                | "{0} target {1} RPM"
                | "{0} · {1} dB · {2} ms attack · {3} ms hold · {4} ms release · {5} dB decay"
                | "{0} · {1} dB · {2}∶1 · {3} ms attack · {4} ms release"
                | "Could not read {0}"
                | "Could not read {0} · {1}"
                | "Could not read {0} after sending the change. Refresh before retrying"
                | "Could not read {0}. Wake the mouse and refresh its assignments."
                | "{0} was sent but read-back did not match."
                | "Inconsistent {0} on device. Read the wheel again."
                | "Cannot verify {0}"
                | "Cannot verify {0} in slot {1}"
                | "Cannot verify {0} in slot {1}. No color was stored"
                | "The microphone did not confirm {0}. Refresh the device."
                | "The charging pad did not confirm {0}"
                | "The cooler declined this {0} setting"
                | "Check the current {0} setting. The cooler did not confirm the change."
                | "Unavailable {0} or unsupported mode"
                | "Unexpected button mode for {0}"
                | "Invalid fan reading for {0}"
                | "Unexpected fan mode selector for {0}"
                | "The controller is forcing automatic cooling for {0}. Check power and refresh."
                | "{0} fan did not accept the mode"
                | "{0} did not accept the new setting"
                | "{0} changed in another controller"
                | "{0} changed outside UnSynapsed"
                | "{0} changed since review"
                | "{0} changed while reading"
                | "{0} changed. Refresh first."
                | "{0} did not confirm the live level"
                | "{0} includes unrecognized rows"
                | "{0} is unavailable"
                | "{0} mode requested. Refresh controls when your controller reconnects."
                | "{0} mouse button {1} · incomplete"
                | "{0} stopped."
                | "{0} stopped. {1}"
                | "{0} processing stopped. {1}"
                | "{0} switch was not confirmed"
                | "{0} was not confirmed"
                | "{0} was not restored"
                | "{0} was not retained in slot {1}"
                | "{0} write failed"
                | "{0} · {1} keys"
                | "Cannot read {0} in slot {1}"
                | "{0} failed (HRESULT 0x{1})"
        )
    }

    // A report can contain a second diagnostic, including a multi-line
    // import warning. Never feed a filename, profile name or device name
    // back into the translator merely because it follows a separator.
    fn ends_in_diagnostic(&self) -> bool {
        let [.., separator, ""] = self.parts.as_slice() else {
            return false;
        };
        self.key == "Refreshing onboard profile • {0}"
            || separator.ends_with(". ")
            || separator.ends_with(": ") && !self.key.starts_with("Unrecognized or changed IDs:")
            || separator.ends_with('\n')
                && !separator.ends_with("saved to\n")
                && !separator.ends_with("can be restored.\n")
            || separator.ends_with(" · ")
                && (self.key.starts_with("Skipped ")
                    || self.key.contains(" · skipped ")
                    || self.key.contains(" macro “{0}” · ")
                    || matches!(
                        self.key,
                        "Export failed · {0}"
                            | "Exporting the DPI stages only · {0}"
                            | "Could not read {0} · {1}"
                            | "Could not load macro folders · {0}"
                            | "Cannot apply “{0}” · {1}"
                            | "Macro {0} · {1}"
                            | "Keymap {0} · {1}"
                            | "{0} button · {1}"
                            | "Quick effect · slot {0} · {1}"
                    ))
    }
}

fn patterns() -> &'static HashMap<Option<char>, Vec<Pattern>> {
    static PATTERNS: OnceLock<HashMap<Option<char>, Vec<Pattern>>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let mut groups = HashMap::<_, Vec<_>>::new();
        for key in Language::English.rows() {
            if let Some(p) = Pattern::parse(key) {
                groups.entry(p.parts[0].chars().next()).or_default().push(p);
            }
        }
        for group in groups.values_mut() {
            group.sort_by_key(|p| std::cmp::Reverse(p.literal_len));
        }
        groups
    })
}

// Compare both kinds of template. For example, a profile warning can start
// with "Macro A" and still be more specific than the caption "Macro {0}".
// Both lists are sorted by decreasing literal length.
fn matching_pattern(text: &str) -> Option<(&'static Pattern, Vec<&str>)> {
    let mut best = None;
    let mut matched = 0;
    let multiline = text.contains('\n');
    let groups = patterns();
    for initial in [Some(text.chars().next()?), None] {
        let Some(group) = groups.get(&initial) else {
            continue;
        };
        for pattern in group {
            let len = pattern.literal_len;
            if len <= matched {
                break;
            }
            if len > text.len() || (multiline && !pattern.key.contains('\n')) {
                continue;
            }
            if let Some(values) = pattern.captures(text) {
                best = Some((pattern, values));
                matched = len;
                break;
            }
        }
    }
    best
}

// Only the Flash assignment formatter uses this structure. Splitting every
// comma would corrupt user-provided names and paths in unrelated messages.
fn assignment(text: &str, depth: u8) -> Option<String> {
    let (slot, rest) = text.split_once(", ")?;
    if !(slot == "live profile (slot 0)" || slot.strip_prefix("profile ")?.parse::<u8>().is_ok()) {
        return None;
    }
    let (layer, button) = rest.split_once(", ")?;
    if !matches!(layer, "Standard" | "Hypershift")
        || !button.contains("ID ")
        || !button.contains("button")
    {
        return None;
    }
    Some(format!(
        "{}, {}, {}",
        translate(slot, depth + 1),
        tr(layer),
        translate(button, depth + 1)
    ))
}

/// A key legend like “Delete” must stay identifiable on the keyboard. Other
/// input labels describe the function of a control and follow the UI language.
pub(crate) fn input_caption(label: &str) -> String {
    input_at_depth(label, 0)
}

fn input_at_depth(label: &str, depth: u8) -> String {
    use crate::bindings::{KEYS, MODS};
    if Language::current() == Language::English || KEYS.contains(&label) || MODS.contains(&label) {
        label.to_owned()
    } else {
        translate(label, depth)
    }
}

// Onboard storage reviews include actions kept on the computer. The action
// may be a user-defined macro name, even one containing dots or arrows.
fn kept_local(line: &str, depth: u8) -> Option<String> {
    let (layer, rest) = line.split_once(" · ")?;
    if !matches!(layer, "Standard" | "HyperShift") {
        return None;
    }
    let (input, assignment) = rest.split_once(" → ")?;
    let end = assignment
        .strip_suffix(" · local playback")
        .unwrap_or(assignment);
    let (action, _) = end.rsplit_once(" · ")?;
    let reason = assignment.strip_prefix(action)?.strip_prefix(" · ")?;
    let input = input_at_depth(input, depth + 1);
    Some(format!(
        "{} · {input} → {action} · {}",
        tr(layer),
        tr(reason)
    ))
}

// SteelSeries stores the trigger and interval separately from the timeline.
// The importer includes them in the assignment warning, never in the name.
fn steelseries_option(text: &str, depth: u8) -> String {
    let base = text.strip_suffix(" on release").unwrap_or(text);
    let (mode, interval) = base
        .split_once(" with a ")
        .map_or((base, None), |(mode, rest)| {
            (mode, rest.strip_suffix(" ms interval"))
        });
    let mut parts = vec![if mode == "repeat" {
        tr("repeat").to_owned()
    } else {
        translate(mode, depth + 1)
    }];
    if let Some(ms) = interval {
        parts.push(super::trf!("with a {0} ms interval", ms));
    }
    if base != text {
        parts.push(tr("on release").to_owned());
    }
    parts.join(" · ")
}

fn render_pattern(pattern: &Pattern, fields: Vec<&str>, depth: u8) -> String {
    // Borrow any translated fields just for this render.
    let mut values = fields;
    if pattern.first_argument_is_label() {
        values[0] = tr(values[0]);
    }
    // Physical legends can also occur within button verification errors.
    let input;
    match pattern.key {
        "Invalid image for {0}"
        | "Wrong frame size for {0}"
        | "Stopped at {0} after {1} complete image(s). The last image may be incomplete. No retries were sent"
        | "{0} is protected"
        | "{0} has no editable onboard HyperShift layer"
        | "{0} has no stored mapping address"
        | "Cannot safely restore {0}"
        | "Skipped {0}. The mouse did not distinguish Standard from HyperShift."
        | "Choose a named local macro for {0}"
        | "Unexpected macro on {0}"
        | "{0} exceeds the analog assignment payload"
        | "{0} already has a game action. Choose one assignment or disable its local trigger."
        | "{0} has no native keyboard input here"
        | "{0} is already assigned to a different key"
        | "{0} is reserved during local playback. Choose another key for a desktop shortcut."
        | "{0} is already used by a keyboard rule"
        | "{0} is already used by another game key"
        | "{0} is assigned to {1}. Reassign that key first."
        | "{0} is already assigned to {1}. Reassign that key first."
        | "{0} cannot store this action."
        | "{0} has no local keyboard output"
        | "{0} · Assign a Standard key to Hypershift first"
        | "{0} · No linked action uses Hypershift"
        | "{0} · Choose a local keymap bank first."
        | "{0} · No matching local input on this device or plate"
        | "{0} · No temporary mapping for this action or plate"
        | "{0} · This key normally sends a shortcut and cannot be identified separately."
        | "Review the desktop macro on {0} in Customize and save its shortcut before writing this profile" =>
        {
            input = input_at_depth(values[0], depth + 1);
            values[0] = &input;
        }
        "Hold   {0}" => {
            let buttons = values[0]
                .split(" + ")
                .map(tr)
                .collect::<Vec<_>>()
                .join(" + ");
            return render(tr(pattern.key), &[buttons]);
        }
        "{0} · {1} · {2} entries" => {
            values[0] = tr(values[0]);
            values[1] = tr(values[1]);
        }
        "{0} already uses {1}. Reassign that key first." => values[1] = tr(values[1]),
        "{0} cannot store {1} on {2}" => {
            values[1] = tr(values[1]);
            input = input_at_depth(values[2], depth + 1);
            values[2] = &input;
        }
        "Skipped {0} · {1} · unsupported action {2}" => {
            values[0] = tr(values[0]);
            input = input_at_depth(values[1], depth + 1);
            values[1] = &input;
        }
        "SteelSeries macro “{0}” · {1} is a separate binding option. Imported the original timeline." =>
        {
            return render(
                tr(pattern.key),
                &[values[0], &steelseries_option(values[1], depth)],
            );
        }
        "ROCCAT macro “{0}” · Choose “{1}” when assigning it to match Swarm."
        | "Unknown control value {0} for {1}"
        | "Skipped {0} more unreadable {1} records" => values[1] = tr(values[1]),
        "{0} returned {1} after requesting {2}. Refresh to check the device." => {
            let actual = translate(values[1], depth + 1);
            let target = translate(values[2], depth + 1);
            return render(tr(pattern.key), &[tr(values[0]), &actual, &target]);
        }
        "{0} fan reported mode {1} ({2}) instead of {3} ({4})" => {
            for index in [0, 2, 4] {
                values[index] = tr(values[index]);
            }
        }
        _ => (),
    }
    // The scene worker appends an anyhow cause after the catalog model.
    // Translate the cause separately and leave the model name untouched.
    if pattern.key == "Stopped lighting for {0}"
        && let Some((name, cause)) = values[0].split_once(": ")
    {
        let context = render(tr(pattern.key), &[name]);
        let cause = translate(cause, depth + 1);
        return format!("{context}: {cause}");
    }
    // Report::record pairs each hardware name with its diagnostic. A dial
    // turn can skip several sleeping outputs while changing another.
    if pattern.key == "Brightness changed on {0} outputs. {1}" && values[1].contains(" · ") {
        let errors = values[1]
            .split(" · ")
            .enumerate()
            .map(|(i, value)| {
                if i % 2 == 1 {
                    translate(value, depth + 1)
                } else {
                    value.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(" · ");
        return render(tr(pattern.key), &[values[0], &errors]);
    }
    // The restore worker reports a list of known control labels
    // and zone IDs, which must stay unchanged on disk.
    if matches!(
        pattern.key,
        "Could not check {0}. Left those settings alone."
            | "Check fan control immediately. Auto could not be confirmed for {0}"
    ) {
        let fields = values[0].split(", ").map(tr).collect::<Vec<_>>().join(", ");
        return render(tr(pattern.key), &[&fields]);
    }
    // Review prompts contain fixed, translatable descriptions alongside
    // profile names, hardware model names and opaque identifiers.
    let location;
    if matches!(
        pattern.key,
        "Skipped unsupported action on {0}." | "Skipped {0} · {1}"
    ) || pattern.key.starts_with("Unknown action 0x{0} in {1}.")
    {
        let index = usize::from(pattern.key.starts_with("Unknown action"));
        if let Some(localized) = assignment(values[index], depth) {
            location = localized;
            values[index] = &location;
        }
    }
    if pattern
        .key
        .starts_with("Use “{0}” on {1} and follow power changes?")
    {
        let bank = |s: &str| {
            s.split(" · ")
                .map(|v| {
                    if let Some((cpu, gpu)) =
                        v.strip_prefix("CPU ").and_then(|s| s.split_once(" / GPU "))
                    {
                        return format!("CPU {} / GPU {}", tr(cpu), tr(gpu));
                    }
                    translate(v, depth + 1)
                })
                .collect::<Vec<_>>()
                .join(" · ")
        };
        return render(
            tr(pattern.key),
            &[values[0], values[1], &bank(values[2]), &bank(values[3])],
        );
    }
    // The optional sentence includes its leading space when present.
    // Only translate the sentence. Keep USB IDs and filenames literal.
    let extra;
    if (pattern
        .key
        .starts_with("Replace the three System Info slide backgrounds")
        || pattern.key.starts_with("Linux denied access to USB 1532:")
        || pattern.key == "Requested {0} for {1}. The mouse reported {2}.{3}")
        && let Some(sentence) = values.last_mut()
        && let Some(content) = sentence.strip_prefix(' ')
    {
        extra = format!(" {}", tr(content));
        *sentence = &extra;
    }
    if pattern.key == "Requested {0} for {1}. The mouse reported {2}.{3}" {
        // A stage mask is reported as a comma-separated list of wheel modes.
        let modes = |s: &str| {
            s.split(", ")
                .map(|v| translate(v, depth + 1))
                .collect::<Vec<_>>()
                .join(", ")
        };
        return render(
            tr(pattern.key),
            &[
                &modes(values[0]),
                tr(values[1]),
                &modes(values[2]),
                values[3],
            ],
        );
    }
    if pattern
        .key
        .starts_with("Replace {0} on the display with this ")
        || pattern.key == "{0} · Account {1}"
        || pattern.key.starts_with("Polling change unconfirmed.")
    {
        let label = translate(values[0], depth + 1);
        values[0] = &label;
        return render(tr(pattern.key), &values);
    }
    if pattern
        .key
        .starts_with("Replace the display’s menu graphics with ")
    {
        values[0] = tr(values[0]);
    }
    if pattern.key == "Firmware setting {0} · Software target {1} RPM" {
        let preset = translate(values[0], depth + 1);
        return render(tr(pattern.key), &[&preset, values[1]]);
    }
    if pattern.key == "Fan {0} did not confirm {1}. Device reported {2}." {
        let want = translate(values[1], depth + 1);
        let got = translate(values[2], depth + 1);
        return render(tr(pattern.key), &[values[0], &want, &got]);
    }
    // A rollback can wrap a failure or the last reported value.
    let failure;
    if pattern.key.starts_with("{0}. ")
        || pattern
            .key
            .starts_with("Cooling pad command unacknowledged. ")
        || pattern.key == "{0} Refresh before retrying."
        || pattern.key.starts_with("{0} Automatic polling is off.")
        || pattern
            .key
            .starts_with("{0}\n\nThis check reads device information only.")
        || pattern
            .key
            .starts_with("{0}\n\nLinked Games → Local profiles can remap ordinary keys")
        || matches!(
            pattern.key,
            "The pad now reports {0}."
                | "Game lighting stopped. {0}"
                | "Could not read the current setting ({0})."
                | "Advanced Shortcut Control input release: {0}; restoration: {1}"
                | "Advanced Shortcut Control input: {0}; restore: {1}"
                | "{0}; Advanced Shortcut Control cleanup: {1}"
        )
    {
        failure = translate(values[0], depth + 1);
        values[0] = &failure;
    }
    let recovery;
    if matches!(
        pattern.key,
        "{0}. Could not confirm recovery ({1}). Read the headset again."
            | "{0}. Recovery incomplete. {1}. Read the microphone again."
    ) {
        recovery = translate(values[1], depth + 1);
        values[1] = &recovery;
    }
    let nested;
    let last = values.len() - 1;
    if pattern.ends_in_diagnostic() {
        nested = translate(values[last], depth + 1);
        values[last] = &nested;
    }
    render(tr(pattern.key), &values)
}

fn translate(text: &str, depth: u8) -> String {
    // A literal may intentionally have identical spelling in both languages.
    // Do not reinterpret such labels as a less specific pattern.
    if let Some(exact) = Language::current().translation(text) {
        return exact.to_owned();
    }
    if text.is_empty() || depth >= 5 {
        return text.to_owned();
    }
    if let Some((row, cause)) = text.split_once(" · ")
        && row
            .strip_prefix("Row ")
            .is_some_and(|n| n.parse::<usize>().is_ok())
    {
        return format!(
            "{} · {}",
            translate(row, depth + 1),
            translate(cause, depth + 1)
        );
    }
    // A device-specific warning may start with a placeholder for the
    // product. Keep the lighting import prefix out of the device name.
    if let Some(reason) = text.strip_prefix("Skipped lighting · ") {
        return render(
            tr("Skipped lighting · {0}"),
            &[&translate(reason, depth + 1)],
        );
    }
    // The worker can append this to any successful update, including a macro
    // confirmation containing its user-supplied name.
    use crate::worker::POLLING_STOPPED;
    if let Some(before) = text
        .strip_suffix(POLLING_STOPPED)
        .and_then(|v| v.strip_suffix(' '))
    {
        return format!("{} {}", translate(before, depth + 1), tr(POLLING_STOPPED));
    }
    if !text.contains('\n')
        && text.contains(" → ")
        && let Some(row) = kept_local(text, depth)
    {
        return row;
    }
    if (text.starts_with("profile ") || text.starts_with("live profile (slot 0), "))
        && !text.contains(": ")
        && let Some(location) = assignment(text, depth)
    {
        return location;
    }
    // Static color reviews have no previous value on an acknowledgement-only
    // connection. Match a known zone and a complete RGB value in either form.
    if !text.contains('\n')
        && let Some((zone, changes)) = text.split_once(" · ")
        && zone.ends_with(" effect")
        && let Some(label) = Language::current().translation(zone)
    {
        let (before, after) = changes
            .split_once(" → ")
            .map_or((None, changes), |(a, b)| (Some(a), b));
        if let Some(rgb) = after.strip_prefix("Static #")
            && rgb.len() == 6
            && rgb.bytes().all(|b| b.is_ascii_hexdigit())
        {
            let after = translate(after, depth + 1);
            return match before {
                Some(value) => format!("{label} · {} → {after}", translate(value, depth + 1)),
                None => format!("{label} · {after}"),
            };
        }
    }
    // Only the fixed suffix after the last marker belongs to the app.
    // Setup may prefix it with both the device and the profile name.
    if !text.contains('\n')
        && let Some((name, detail)) = text.rsplit_once(" · Stand action · ")
        && let Some((
            edge @ ("Lifting a headset" | "Placing a headset back" | "Automations"),
            action,
        )) = detail.split_once(" · ")
        && let Some((kind, state)) = action.split_once(" · ")
        && (crate::product::stand::Kind::ALL
            .into_iter()
            .any(|k| k.label() == kind)
            || kind == "Unknown")
    {
        let state = match state.strip_prefix("Preview only · ") {
            Some(hint) => format!("{} · {}", tr("Preview only"), tr(hint)),
            None => tr(state).to_owned(),
        };
        let marker = tr("Stand action");
        let edge = tr(edge);
        let kind = if kind == "Chroma" { kind } else { tr(kind) };
        return format!("{name} · {marker} · {edge} · {kind} · {state}");
    }
    // Automatic and PWM fan reports put the mode before a numeric reading.
    if let Some((mode, reading)) = text.split_once(" · ")
        && matches!(
            mode,
            "Manual" | "Auto" | "Quiet" | "Normal" | "Performance" | "Unknown"
        )
        && reading
            .strip_suffix(" RPM")
            .or_else(|| reading.strip_suffix('%'))
            .is_some_and(|n| n.parse::<u16>().is_ok())
    {
        return format!("{} · {}", tr(mode), translate(reading, depth + 1));
    }
    // A polling hint may append a second complete sentence about limits.
    if (text.starts_with("Slot ") && text.contains(" saved rate ")
        || text.starts_with("Editing onboard profile "))
        && let Some(end) = [" Hz. ", "Live polling rate unavailable. "]
            .iter()
            .find_map(|sep| text.find(sep).map(|i| i + sep.len() - 1))
    {
        return format!(
            "{} {}",
            translate(&text[..end], depth + 1),
            translate(&text[end + 1..], depth + 1)
        );
    }
    // Migration can append a count and a list to either a single-line or
    // multiline summary. Keep those headers out of the last summary field.
    if text.contains(" import warning") {
        for (offset, _) in text.match_indices('\n') {
            let rest = &text[offset + 1..];
            if let Some((heading, _)) = rest.split_once('\n')
                && (heading == "1 import warning"
                    || heading
                        .strip_suffix(" import warnings")
                        .is_some_and(|count| count.parse::<usize>().is_ok()))
            {
                return format!(
                    "{}\n{}",
                    translate(&text[..offset], depth + 1),
                    translate(rest, depth + 1)
                );
            }
        }
    }
    // Only the first line after the totals is a recovery path. Keep even a
    // path named like an app command literal, and translate the omissions.
    if text.contains(" macros can be restored.\n")
        && let Some((totals, skipped)) =
            text.split_once("\n\nSkipped items, unresolved calls and selection changes\n")
    {
        return format!(
            "{}\n\n{}\n{}",
            translate(totals, depth + 1),
            tr("Skipped items, unresolved calls and selection changes"),
            translate(skipped, depth + 1)
        );
    }
    // Match the entire source, including both ends. Values are opaque,
    // except for a complete diagnostic at the end of an error chain.
    if let Some((pattern, values)) = matching_pattern(text) {
        return render_pattern(pattern, values, depth);
    }
    if text.contains('\n') {
        return text
            .split('\n')
            .map(|line| translate(line, depth + 1))
            .collect::<Vec<_>>()
            .join("\n");
    }
    // anyhow renders context and its cause as separate messages.
    if let Some((context, cause)) = text.split_once(": ") {
        let context = translate(context, depth + 1);
        let cause = translate(cause, depth + 1);
        return format!("{context}: {cause}");
    }
    text.to_owned()
}

pub(crate) fn notice(text: impl AsRef<str>) -> String {
    let text = text.as_ref();
    if text == "Hybrid restoration unconfirmed. Reconnect the device." {
        return tr("Advanced Shortcut Control restoration unconfirmed. Reconnect the device.")
            .to_owned();
    }
    if Language::current() == Language::English {
        text.to_owned()
    } else {
        translate(text, 0)
    }
}

#[cfg(test)]
mod tests {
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
            let report = format!(
                "Brightness changed on 1 outputs. Naga V3 Pro · {reason} · Dock · {reason}"
            );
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
        let message =
            "Wake the paired Naga V3 Pro and select its dock connection to edit lighting.";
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
            assert!(
                warning.ends_with(tr("Incomplete action")) && warning.contains(tr("Stand action"))
            );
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
    fn skipped_unverified_button_uses_the_localized_control_name() {
        let original = Language::current();
        for &language in Language::ALL {
            language.activate();
            let message = notice(
                "Skipped Scroll click. The mouse did not distinguish Standard from HyperShift.",
            );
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
            notice(
                "Charging brightness has changed. Check fast charging brightness before retrying."
            ),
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
        let exclusive =
            "macOS refused exclusive input access. The original controls remain active.";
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
        let other =
            "Linux denied access to this mouse’s button reports. Check USB input permissions.";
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
}
