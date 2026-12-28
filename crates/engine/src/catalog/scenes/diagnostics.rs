//! Opt-in lighting diagnostics shared by the engine and runtime.
//! The filter uses connection PIDs, not model IDs or serial numbers.
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    Off,
    All,
    Pid(u16),
}

fn parse(value: &str) -> Filter {
    let value = value.trim();
    match value {
        "1" | "all" => Filter::All,
        "" | "0" => Filter::Off,
        _ => u16::from_str_radix(value.strip_prefix("0x").unwrap_or(value), 16)
            .map_or(Filter::Off, Filter::Pid),
    }
}

/// Enable event diagnostics for all connections or one hexadecimal PID.
/// Read once per process; disabled by default.
pub fn frame_debug(pid: u16) -> bool {
    static FILTER: OnceLock<Filter> = OnceLock::new();
    match *FILTER
        .get_or_init(|| std::env::var("UNSYNAPSED_FRAME_DEBUG").map_or(Filter::Off, |v| parse(&v)))
    {
        Filter::Off => false,
        Filter::All => true,
        Filter::Pid(selected) => selected == pid,
    }
}

pub(super) fn frame_stats(pid: u16) -> bool {
    static LEGACY_STATS: OnceLock<bool> = OnceLock::new();
    frame_debug(pid)
        || *LEGACY_STATS
            .get_or_init(|| std::env::var("UNSYNAPSED_ARGB_FRAME_STATS").is_ok_and(|v| v == "1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_filter_is_opt_in_and_accepts_connection_pids() {
        assert_eq!(parse(""), Filter::Off);
        assert_eq!(parse("0"), Filter::Off);
        assert_eq!(parse("invalid"), Filter::Off);
        assert_eq!(parse("1"), Filter::All);
        assert_eq!(parse("all"), Filter::All);
        assert_eq!(parse("00CD"), Filter::Pid(0x00cd));
        assert_eq!(parse("0x0f1f"), Filter::Pid(0x0f1f));
    }
}
