//! Confirm the active compositor connector against DRM before checking
//! the built-in panel manufacturer. Retain neither the EDID nor any serial.
use super::{built_in, panel_notice};
use std::{fs, io::Read, path::Path};

pub(super) fn boe(pid: u16, name: &str) -> bool {
    !crate::TEST_SUPPORT
        && panel_notice(pid)
        && identify(Path::new("/sys/class/drm"), name) == Some(true)
}

fn identify(root: &Path, name: &str) -> Option<bool> {
    if !built_in(name) {
        return None;
    }
    let mut active = None;
    for entry in root.read_dir().ok()? {
        let entry = entry.ok()?;
        let file = entry.file_name();
        let Some((card, connector)) = file
            .to_str()?
            .strip_prefix("card")
            .and_then(|s| s.split_once('-'))
        else {
            continue;
        };
        if card.is_empty() || !card.bytes().all(|c| c.is_ascii_digit()) || connector != name {
            continue;
        }
        let path = entry.path();
        if fs::read_to_string(path.join("status")).ok()?.trim() == "connected"
            && fs::read_to_string(path.join("enabled")).ok()?.trim() == "enabled"
            && active.replace(path).is_some()
        {
            return None;
        }
    }
    let mut block = [0u8; 128];
    fs::File::open(active?.join("edid"))
        .ok()?
        .read_exact(&mut block)
        .ok()?;
    if block[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || block.iter().copied().fold(0, u8::wrapping_add) != 0
    {
        return None;
    }
    Some(u16::from_be_bytes([block[8], block[9]]) == super::BOE)
}

#[test]
fn only_one_active_built_in_connector_with_valid_edid_identifies_the_panel() -> std::io::Result<()>
{
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut block = [0u8; 128];
    block[..10].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0, 9, 0xe5]);
    block[127] = 0u8.wrapping_sub(block.iter().copied().fold(0, u8::wrapping_add));
    for name in ["card0-HDMI-1", "card0-eDP-1", "card1-eDP-1"] {
        let path = root.join(name);
        fs::create_dir(&path)?;
        fs::write(path.join("status"), "connected\n")?;
        fs::write(path.join("enabled"), "enabled\n")?;
        fs::write(path.join("edid"), block)?;
    }
    assert_eq!(identify(root, "HDMI-1"), None);
    assert_eq!(identify(root, "eDP-1"), None);
    fs::write(root.join("card1-eDP-1/enabled"), "disabled\n")?;
    assert_eq!(identify(root, "eDP-1"), Some(true));
    let edid = root.join("card0-eDP-1/edid");
    block[8] += 1;
    fs::write(&edid, block)?;
    assert_eq!(identify(root, "eDP-1"), None);
    block[127] = block[127].wrapping_sub(1);
    fs::write(&edid, block)?;
    assert_eq!(identify(root, "eDP-1"), Some(false));
    fs::write(&edid, &block[..64])?;
    assert_eq!(identify(root, "eDP-1"), None);
    Ok(())
}
