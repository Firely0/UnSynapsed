//! Synapse 3 scalar fields have one exact parent. Descendant searches or
//! first-match selection can silently join different records in a file.
use super::*;
use roxmltree::{Document, Node, ParsingOptions};

pub(super) const INVALID: &str = "Invalid Synapse 3 record.";

pub(super) fn decode(bytes: &[u8]) -> Result<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    let text = if matches!(bytes, [0xff, 0xfe, ..] | [0xfe, 0xff, ..]) {
        Cow::Owned(String::from_utf8(synapse::vendors::text_bytes(
            bytes.to_vec(),
        )?)?)
    } else {
        Cow::Borrowed(std::str::from_utf8(
            bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes),
        )?)
    };
    // Attribute and namespace counts are not covered by the node limit.
    // These schemas are element based, with optional XML declarations.
    ensure!(
        text.matches('=').take(8193).count() <= 8192
            && text.matches("xmlns").take(257).count() <= 256,
        INVALID
    );
    Ok(text)
}

pub(super) fn parse(text: &str) -> Result<Document<'_>> {
    Ok(Document::parse_with_options(
        text,
        ParsingOptions {
            nodes_limit: 200_000,
            ..Default::default()
        },
    )?)
}

pub(super) fn one<'a, 'i>(root: Node<'a, 'i>, name: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut matches = root.children().filter(|n| n.has_tag_name(name));
    let node = matches.next();
    ensure!(matches.next().is_none(), INVALID);
    Ok(node)
}
pub(super) fn section<'a, 'i>(root: Node<'a, 'i>, name: &str) -> Result<Node<'a, 'i>> {
    one(root, name)?.context(INVALID)
}
pub(super) fn opt<'a>(root: Node<'a, '_>, name: &str) -> Result<Option<&'a str>> {
    let Some(node) = one(root, name)? else {
        return Ok(None);
    };
    ensure!(
        !node.children().any(|n| n.is_element())
            && node.children().filter(|n| n.is_text()).count() <= 1,
        INVALID
    );
    let text = node.text().map(str::trim).unwrap_or_default();
    ensure!(
        text.len() <= 1024 && !text.chars().any(char::is_control),
        INVALID
    );
    Ok((!text.is_empty()).then_some(text))
}
pub(super) fn field<'a>(root: Node<'a, '_>, name: &str) -> Result<&'a str> {
    opt(root, name)?.context(INVALID)
}
pub(super) fn number(root: Node<'_, '_>, name: &str) -> Result<u16> {
    let s = field(root, name)?;
    ensure!(s.bytes().all(|b| b.is_ascii_digit()), INVALID);
    Ok(s.parse()?)
}
pub(super) fn flag(s: &str) -> Result<bool> {
    match s {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => bail!(INVALID),
    }
}
pub(super) fn id<'a>(root: Node<'a, '_>, name: &str) -> Result<&'a str> {
    let id = field(root, name)?;
    ensure!(switches::identifier(id), INVALID);
    Ok(id)
}
pub(super) fn label<'a>(root: Node<'a, '_>, name: &str) -> Result<&'a str> {
    let text = field(root, name)?;
    ensure!(text.len()<=512 && !text.chars().any(|c|matches!(c,
        '\u{061c}'|'\u{200b}'|'\u{200e}'|'\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}')),INVALID);
    Ok(text)
}
