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
        // The mouse switch button uses trf! directly. As a worker pattern
        // it would swallow the cause in “Check the previous surface: …”.
        if key == "Check {0}" {
            return None;
        }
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
                | "Onboard slot {0}"
                | "Unexpected sensitivity data at point {0}"
                | "Cannot read {0} in slot {1}"
                | "Cannot verify {0} in slot {1}"
                | "Could not store {0} in slot {1}"
                | "{0} was not retained in slot {1}"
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
        // Keep a preceding context or trailing cause out of control labels.
        // Literal labels like “THX Cinema: Bright Room” are valid as a whole.
        if values[0].contains(": ")
            && Language::current().translation(values[0]).is_none()
            && (self.first_argument_is_label()
                || matches!(
                    self.key,
                    "Profile {0}"
                        | "Check fan control immediately. Auto could not be confirmed for {0}"
                ))
        {
            return None;
        }
        // Match only the command at the end of a device error. A free-form
        // prefix would swallow the preceding recovery messages or a path.
        if matches!(
            self.key,
            "{0}/{1} device status {2}" | "{0}/{1} unsupported"
        ) && (!values
            .iter()
            .take(2)
            .all(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            || values
                .get(2)
                .is_some_and(|code| code.parse::<u8>().is_err()))
        {
            return None;
        }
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
                | "Could not store {0} in slot {1}"
                | "Unexpected zone settings for {0}"
                | "Could not restore {0}"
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
mod tests;
