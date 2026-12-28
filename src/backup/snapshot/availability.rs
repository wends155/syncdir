//! Read-only checks for tray shortcuts. Never create a Store or take a writer lock here.
use super::{LocalIntent, VERSION, intent_file, paths, read_record};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Availability {
    Missing,
    Denied,
    Offline,
    Unknown,
}

impl From<io::Error> for Availability {
    fn from(error: io::Error) -> Self {
        if matches!(error.raw_os_error(), Some(53 | 64 | 67 | 1231 | 1232)) {
            return Self::Offline;
        }
        match error.kind() {
            io::ErrorKind::PermissionDenied => Self::Denied,
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Self::Missing,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Revision {
    // Cloned menu selections share only a read-only observation, never a writer binding.
    pub(in crate::backup) observed: std::sync::Arc<std::sync::OnceLock<paths::Identity>>,
    pub(in crate::backup) root: PathBuf,
    pub(in crate::backup) identity: Option<String>,
    pub(in crate::backup) state: PathBuf,
    pub(in crate::backup) job: String,
    pub(in crate::backup) generation: String,
    pub(in crate::backup) snapshot: Option<(PathBuf, String, u32)>,
}

impl Revision {
    /// Keep directory handles alive through the launch. A probe cannot be used
    /// as a substitute for rechecking the path when the command is dispatched.
    pub(crate) fn with_folder(&self, open: impl FnOnce(&Path)) -> Result<(), Availability> {
        let root_pins = paths::ancestors(&self.root)?;
        let root = &root_pins.last().ok_or(Availability::Unknown)?.identity;
        if let Some(expected) = &self.identity
            && serde_json::to_string(root).map_err(|_| Availability::Unknown)? != *expected
        {
            return Err(Availability::Unknown);
        }
        if self.identity.is_none() && self.observed.get_or_init(|| root.clone()) != root {
            return Err(Availability::Unknown);
        }
        let Some((path, operation, intent)) = &self.snapshot else {
            open(&self.root);
            return Ok(());
        };
        if !paths::component(operation) || !paths::component(&self.job) {
            return Err(Availability::Unknown);
        }
        let receipt_path = self
            .state
            .join("backup-intents")
            .join(&self.job)
            .join(operation);
        let _pins = paths::ancestors(&receipt_path).map_err(|_| Availability::Unknown)?;
        // Migrated v1 completions lack a journaled intent number. Consult the
        // last persisted local receipt without creating or modifying anything.
        let number = if *intent == 0 {
            let paths = super::read_dir_paths(&receipt_path).map_err(|_| Availability::Unknown)?;
            let latest = paths
                .iter()
                .filter(|p| p.extension().is_none_or(|x| x != "tmp"))
                .max()
                .ok_or(Availability::Unknown)?;
            super::json_stem(latest)
                .map_err(|_| Availability::Unknown)?
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or(Availability::Unknown)?
        } else {
            *intent
        };
        let receipt_path = receipt_path.join(intent_file(number));
        let receipt: LocalIntent = read_record(&receipt_path).map_err(|_| Availability::Unknown)?;
        let relative =
            paths::published_relative(&receipt.final_path).map_err(|_| Availability::Unknown)?;
        if receipt.version != VERSION
            || receipt.operation_id != *operation
            || receipt.intent != number
            || receipt.job_id != self.job
            || receipt.destination_id != *root
            || self.root.join(relative) != *path
        {
            return Err(Availability::Unknown);
        }
        let pins = paths::ancestors(path)?;
        if pins
            .last()
            .is_none_or(|pin| pin.identity != receipt.directory_id)
        {
            return Err(Availability::Unknown);
        }
        open(path);
        Ok(())
    }
}
