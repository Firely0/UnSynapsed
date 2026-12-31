//! A Windows package family can survive an update. Only use the family and
//! application ID to suggest a new pick. A saved link still matches one
//! version-specific executable path and never follows an update on its own.
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

#[cfg(any(windows, test))]
mod discovery;
#[cfg(windows)]
mod native;

#[cfg(windows)]
pub(super) use native::scan;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageApp {
    pub aumid: String,
    pub full_name: String,
}

fn identifier(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
}

impl PackageApp {
    fn parts(&self) -> Option<(&str, &str, &str)> {
        // Name_Version_Architecture_ResourceId_PublisherId for a main
        // package. The AUMID is Name_PublisherId!ApplicationId.
        if self.full_name.len() > 127 || self.aumid.len() > 130 {
            return None;
        }
        let mut fields = self.full_name.split('_');
        let (name, version, arch, resource, publisher) = (
            fields.next()?,
            fields.next()?,
            fields.next()?,
            fields.next()?,
            fields.next()?,
        );
        let (family, id) = self.aumid.split_once('!')?;
        if fields.next().is_some()
            || !identifier(name, 50)
            || version.split('.').count() != 4
            || !version.split('.').all(|v| {
                !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) && v.parse::<u16>().is_ok()
            })
            || !identifier(arch, 16)
            || !resource.is_empty()
            || publisher.len() != 13
            || !publisher.bytes().all(|b| b.is_ascii_alphanumeric())
            || family != format!("{name}_{publisher}")
            || !identifier(id, 64)
        {
            return None;
        }
        Some((name, version, id))
    }

    /// Pure validation of saved preferences. Do not open any file or
    /// enumerate installed apps when a workspace is loaded.
    pub fn identifies(&self, file: &Path) -> bool {
        self.parts().is_some()
            && file.is_absolute()
            && file
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            && file
                .components()
                .all(|p| !matches!(p, Component::ParentDir))
            && file.ancestors().skip(1).any(|dir| {
                dir.file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(&self.full_name))
            })
    }
}
