//! A single, user-requested view of applications attached to a running
//! virtual endpoint. Report only display names, never paths or titles.
use crate::catalog::levels::Flow;
use anyhow::Result;

#[cfg(target_os = "linux")]
pub(super) fn node_name(mic: bool) -> String {
    let kind = if mic { "input" } else { "output" };
    format!("unsynapsed.{kind}.{}", std::process::id())
}

fn names(mut names: Vec<String>) -> Vec<String> {
    names.retain(|name| {
        !name.is_empty()
            && name.trim() == name
            && name.chars().count() <= 96
            && !name.chars().any(|ch| {
                ch.is_control() || matches!(ch, '/' | '\\' | ':' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
    });
    names.sort();
    names.dedup();
    names.truncate(16);
    names
}

/// The snapshot is informational. Missing permissions, shared sessions
/// and indirect routes may hide clients. It cannot authorize a stream.
pub fn snapshot(
    flow: Flow,
    #[cfg(any(windows, target_os = "macos"))] cable: &super::cable::Cable,
) -> Result<Vec<String>> {
    if crate::TEST_SUPPORT {
        return Ok(vec![]);
    }
    #[cfg(any(windows, target_os = "macos"))]
    let id = cable.verified_target(flow)?;
    #[cfg(windows)]
    let found = super::system::apps::clients(id, flow)?;
    #[cfg(target_os = "macos")]
    let found = super::backend::clients(id, flow)?;
    #[cfg(target_os = "linux")]
    let found = super::backend::clients(&node_name(flow == Flow::Capture), flow)?;
    Ok(names(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_check_never_publishes_paths_hidden_text_or_an_unbounded_list() {
        let raw = [
            "call.exe",
            "a/b",
            "",
            r"C:\Users\name\file.exe",
            "call.exe",
            "a\n",
            "ab\u{202e}cd",
            "com.chat.app",
        ];
        assert_eq!(
            names(raw.map(String::from).into()),
            ["call.exe", "com.chat.app"]
        );
        assert_eq!(
            names((0..200).map(|n| format!("app-{n}")).collect()).len(),
            16
        );
    }
}
