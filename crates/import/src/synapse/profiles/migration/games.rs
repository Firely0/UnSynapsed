//! Retain a non-authoritative filename and references to rows in the
//! selected account. No launch strings, serials or directory hints survive.
use super::{doc::*, *};
use roxmltree::Node;
use std::ops::Range;

#[derive(Default)]
struct Links {
    profiles: BTreeMap<u16, Option<String>>,
    scene: Option<Option<String>>,
    skipped: usize,
}

#[derive(Default)]
pub(super) struct Index {
    links: BTreeMap<String, Links>,
    titles: BTreeMap<String, Option<String>>,
    records: usize,
}

fn basename(raw: &str) -> Option<String> {
    if raw.contains("://") || raw.contains(['?', '*', '"', '|', '<', '>']) {
        return None;
    }
    let name = raw.rsplit(['/', '\\']).next()?;
    let lower = name.to_ascii_lowercase();
    (name.len() <= 255
        && lower.ends_with(".exe")
        && name.len() > 4
        && !name.starts_with([' ', '.'])
        && !name.contains(':'))
    .then(|| name.into())
}

fn association(row: Node<'_, '_>, unit: bool) -> Result<(u16, String)> {
    ensure!(row.has_tag_name("Item"), INVALID);
    let key = section(row, "Key")?;
    let pid = if unit {
        number(section(key, "Device")?, "Product_ID")?
    } else {
        number(key, "unsignedInt")?
    };
    ensure!(PRODUCTS.get(&pid).is_some_and(can_import), INVALID);
    let editor = crate::profile_file::editor_pid(pid).context(INVALID)?;
    let profile = section(section(row, "Value")?, "Profile")?;
    Ok((editor, id(profile, "ProfileId")?.into()))
}

fn agree(slot: &mut Option<String>, value: &str) {
    if slot.as_deref() != Some(value) {
        *slot = None;
    }
}

impl Index {
    pub fn add(&mut self, bytes: &[u8]) -> Result<()> {
        let text = decode(bytes)?;
        let doc = doc::parse(&text)?;
        let root = doc.root_element();
        self.records += 1;
        ensure!(self.records <= 16_384, LIMIT);
        if root.has_tag_name("GameSignatureList") {
            for row in section(root, "GameSignatureList")?
                .children()
                .filter(Node::is_element)
            {
                self.records += 1;
                ensure!(self.records <= 16_384, LIMIT);
                if !row.has_tag_name("GameSignature") {
                    continue;
                }
                let Ok(guid) = id(row, "EntryGUID") else {
                    continue;
                };
                let file = label(row, "DefaultExe").ok().and_then(basename);
                self.titles
                    .entry(guid.into())
                    .and_modify(|old| {
                        if old
                            .as_ref()
                            .zip(file.as_ref())
                            .is_none_or(|(a, b)| !a.eq_ignore_ascii_case(b))
                        {
                            *old = None;
                        }
                    })
                    .or_insert(file);
            }
            return Ok(());
        }
        ensure!(
            root.has_tag_name("LinkedGames") || root.has_tag_name("LinkedLightPackGames"),
            INVALID
        );
        let game = id(root, "GameEntryGUID")?;
        let links = self.links.entry(game.into()).or_default();
        if root.has_tag_name("LinkedLightPackGames") {
            let scene = id(root, "LinkedLightPack")?;
            agree(links.scene.get_or_insert_with(|| Some(scene.into())), scene);
        } else {
            for (name, unit) in [
                ("LinkedDeviceProfile", false),
                ("LinkedDeviceProfileWithSN", true),
            ] {
                let Some(list) = one(root, name)? else {
                    continue;
                };
                for row in list.children().filter(Node::is_element) {
                    self.records += 1;
                    ensure!(self.records <= 16_384, LIMIT);
                    if let Ok((editor, guid)) = association(row, unit) {
                        links
                            .profiles
                            .entry(editor)
                            .and_modify(|old| agree(old, &guid))
                            .or_insert(Some(guid));
                    } else {
                        links.skipped += 1;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn resolve(
        self,
        items: &[DeviceProfile],
        scenes: &BTreeMap<String, Option<Range<usize>>>,
    ) -> Vec<Title> {
        let mut rows = BTreeMap::new();
        for (index, p) in items.iter().enumerate() {
            rows.entry((p.editor, p.id.as_str()))
                .and_modify(|r| *r = None)
                .or_insert(Some(index));
        }
        self.links
            .into_iter()
            .map(|(id, links)| {
                let mut title = Title {
                    filename: self.titles.get(&id).cloned().flatten(),
                    profiles: Vec::new(),
                    scenes: Vec::new(),
                    skipped: links.skipped,
                };
                for (editor, guid) in links.profiles {
                    if let Some(index) =
                        guid.and_then(|id| rows.get(&(editor, &id)).copied().flatten())
                    {
                        title.profiles.push(index);
                    } else {
                        title.skipped += 1;
                    }
                }
                if let Some(scene) = links.scene {
                    if let Some(indices) = scene.and_then(|s| scenes.get(&s).cloned().flatten()) {
                        title.scenes.extend(indices);
                    } else {
                        title.skipped += 1;
                    }
                }
                title
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_only_an_exact_executable_not_arguments_urls_or_patterns() {
        assert_eq!(
            basename(r"C:\private\Test A.exe").as_deref(),
            Some("Test A.exe")
        );
        for raw in [
            "test.exe --help",
            "*.exe",
            "app.txt:Run.exe",
            "../.exe",
            "app.bat",
            "https://invalid.invalid/test.exe",
        ] {
            assert!(basename(raw).is_none());
        }
    }
}
