//! The visible mDNS name is opt-in and separate from the private label.
//! Both network envelopes carry a one-byte UTF-8 length before the name.
use super::*;
use std::io::{Read, Write};

const UNCONFIRMED: &str = "The light did not confirm its network name. Read it again.";
pub const NETWORK_NAME_HINT: &str =
    "Use 1–32 bytes. Letters, numbers, spaces, hyphens and underscores are allowed.";

pub fn valid_network_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.trim() == name
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
}

fn decode(reply: &[u8]) -> Option<&str> {
    let (&len, tail) = reply.split_first()?;
    let (name, padding) = tail.split_at_checked(usize::from(len))?;
    let text = std::str::from_utf8(name).ok()?;
    (reply.len() <= 128
        && (1..=63).contains(&len)
        && padding.iter().all(|&v| v == 0)
        && !text.trim().is_empty()
        && inventory::printable(text))
    .then_some(text)
}

impl<T: Read + Write> Session<T> {
    pub(super) fn network_name(&mut self) -> Result<String> {
        let bytes = self.command(0x12, 0x88, &[]).context(UNCONFIRMED)?;
        Ok(decode(&bytes).context(UNCONFIRMED)?.to_owned())
    }
    pub(super) fn rename_network(
        &mut self,
        light: Light,
        expected: &str,
        name: &str,
    ) -> Result<String> {
        ensure!(
            light.saved() && self.verified == Some(light) && self.owner.is_none(),
            "No saved Wi-Fi light"
        );
        ensure!(valid_network_name(name), NETWORK_NAME_HINT);
        ensure!(
            expected != name && self.network_name()? == expected,
            UNCONFIRMED
        );
        if light.pid == KEY_LIGHT {
            self.check_key_write()?;
        } else {
            self.verify(light)?;
            self.status()?;
        }
        let mut bytes = vec![name.len() as u8];
        bytes.extend_from_slice(name.as_bytes());
        self.command(0x12, 8, &bytes).context(UNCONFIRMED)?;
        self.verify(light).context(UNCONFIRMED)?;
        let confirmed = self.network_name()?;
        ensure!(confirmed == name, UNCONFIRMED);
        Ok(confirmed)
    }
}

#[test]
fn network_name_is_length_delimited_without_control_text_or_a_guessed_terminator() {
    assert_eq!(decode(&[3, b'A', b' ', b'B', 0, 0]), Some("A B"));
    for reply in [
        &[][..],
        &[0],
        &[1, 255],
        &[1, 0],
        &[1, 10],
        &[1, b'X', b'Y'],
        &[3, b'Z'],
        &[1; 129],
    ] {
        assert_eq!(decode(reply), None);
    }
    assert!(valid_network_name("Vanity-1 A"));
    assert!(valid_network_name("Lamp_右"));
    assert!(valid_network_name(&"a".repeat(32)));
    for name in [
        "",
        " ",
        "a ",
        " bad",
        "a\nb",
        "a.b",
        "a\\b",
        "a/b",
        "a:b",
        "\u{200f}a",
        &"字".repeat(11),
    ] {
        assert!(!valid_network_name(name));
    }
}
