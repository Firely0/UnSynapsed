//! Macro-only share files use the same conversion choices as profile
//! imports. Hold the reviewed bytes for each share across the dialog.
//! Reparse one file at a time to keep the memory bound independent of
//! the number of densely encoded editor records in the selection.
use super::*;
use crate::profile_file::Options;

pub struct Prepared {
    pub(super) paths: Vec<PathBuf>,
    pub(super) shares: BTreeMap<usize, Share>,
    pub(super) budget: usize,
}

pub(super) struct Share {
    bytes: Vec<u8>,
    options: Options,
}

impl Prepared {
    pub fn open(paths: &[PathBuf], cancelled: impl Fn() -> bool) -> Result<Self> {
        ensure!(!cancelled(), "Import cancelled");
        let paths = sources::expand(paths)?;
        let mut budget = 2 * store::LIMIT;
        let mut shares = BTreeMap::new();
        let mut count = 0;
        for (i, path) in paths.iter().enumerate() {
            ensure!(!cancelled(), "Import cancelled");
            ensure!(
                paths.len() == 1 || !path.is_dir(),
                "Import one Synapse database at a time"
            );
            if path.is_dir()
                || !path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("synapse4"))
            {
                continue;
            }
            let mut options = Options::default();
            let bytes = vendors::read(path, &mut budget)?;
            let (records, skipped) = profiles::package::macro_records(&bytes, &mut options)
                .with_context(|| {
                    format!(
                        "Could not import {}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    )
                })?;
            count += records.len() + skipped;
            ensure!(count <= sources::MAX_FILES, "Too many macros in one import");
            profiles::package::suggest_display(&mut options);
            shares.insert(i, Share { bytes, options });
        }
        Ok(Self {
            paths,
            shares,
            budget,
        })
    }

    pub fn shares(&mut self) -> impl ExactSizeIterator<Item = (&Path, &mut Options)> {
        self.shares
            .iter_mut()
            .map(|(&i, share)| (self.paths[i].as_path(), &mut share.options))
    }

    pub fn read(self, cancelled: impl Fn() -> bool) -> Result<Group> {
        read_prepared(self, cancelled)
    }
}

impl Share {
    pub(super) fn read(
        mut self,
        batch: &mut batch::Batch,
        folders: &mut Folders,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<Sequence>> {
        let (mut records, skipped) =
            profiles::package::macro_records(&self.bytes, &mut Options::default())?;
        warnings.append(&mut self.options.warnings);
        if self.options.movement {
            warnings.push("Verify the recording display. The file cannot tell us the monitor origin, mixed scaling or device counts.".to_owned());
        }
        profiles::package::apply_choices(&mut records, &self.options)?;
        batch.skipped += skipped;
        review_records(batch, &records, folders, warnings)
    }
}
