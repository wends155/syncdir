//! Application-level schedules and independent full-folder backups.
//! The sync projection keeps the legacy Config contract and on-disk format.

use crate::{
    config::Config,
    error::SyncError,
    net::{NetworkResolver, Win32NetworkResolver},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Schedule {
    frequency: String,
    time: String,
    day_of_month: Option<u32>,
    day_of_week: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Job {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(default = "yes")]
    enabled: bool,
    source_dir: PathBuf,
    pub(crate) destination_dir: PathBuf,
    #[serde(default = "pattern")]
    folder_pattern: String,
    #[serde(default = "yes")]
    skip_unchanged: bool,
    schedule: Schedule,
    #[serde(skip)]
    protected: Vec<PathBuf>,
}

fn yes() -> bool {
    true
}
fn pattern() -> String {
    "{year}/{month_name}/{source_name}_{MM}_{DD}_{YYYY}".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    max_concurrent_jobs: u32,
    bandwidth_limit_mbps: u32,
    retry_interval_minutes: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            max_concurrent_jobs: 1,
            bandwidth_limit_mbps: 0,
            retry_interval_minutes: 15,
        }
    }
}

/// Validated application settings support sync, scheduled backups, or both.
/// Use [Self::load] followed by [Self::validate] before starting the application.
#[derive(Debug)]
pub struct ApplicationConfig {
    sync: Option<Config>,
    jobs: Vec<Job>,
    settings: Settings,
}

fn decode<T: serde::de::DeserializeOwned>(value: toml::Value) -> Result<T, SyncError> {
    value
        .try_into()
        .map_err(|e: toml::de::Error| SyncError::config(e.message()))
}

fn absolute(path: &Path) -> bool {
    let Some(s) = path.to_str() else { return false };
    let raw = s.replace('/', "\\");
    path.is_absolute()
        && !raw.starts_with(r"\\?\")
        && !raw.starts_with(r"\\.\")
        && !raw
            .split('\\')
            .any(|p| matches!(p, "." | "..") || p.ends_with([' ', '.']))
        && !raw.get(2..).unwrap_or_default().contains(':')
}

fn aliases(path: &Path, resolver: &dyn NetworkResolver) -> Vec<PathBuf> {
    let mut result = vec![path.to_owned(), resolver.try_resolve_unc_path(path)];
    for ancestor in path.ancestors() {
        if let Ok(canonical) = ancestor.canonicalize() {
            if let Ok(suffix) = path.strip_prefix(ancestor) {
                result.push(canonical.join(suffix));
            }
            break;
        }
    }
    result
        .into_iter()
        .map(|p| PathBuf::from(p.to_string_lossy().to_uppercase()))
        .collect()
}

fn overlaps(a: &Path, b: &Path, resolver: &dyn NetworkResolver) -> bool {
    let right = aliases(b, resolver);
    aliases(a, resolver)
        .iter()
        .any(|a| right.iter().any(|b| a.starts_with(b) || b.starts_with(a)))
}

fn validate_runtime(job: &Job) -> Result<(), String> {
    if std::iter::once(&job.source_dir)
        .chain(&job.protected)
        .any(|p| overlaps(&job.destination_dir, p, &Win32NetworkResolver))
    {
        return Err(format!("Unsafe backup destination overlap for {}", job.id));
    }
    Ok(())
}

fn state_dir() -> Result<PathBuf, SyncError> {
    let path = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| absolute(p) && !p.starts_with(r"\\"))
        .ok_or_else(|| SyncError::validation("LOCALAPPDATA must identify local storage"))?;
    Ok(path.join("syncdir"))
}

impl Job {
    fn validate(&self) -> Result<(), SyncError> {
        let s = &self.schedule;
        let valid = match s.frequency.as_str() {
            "monthly" => matches!(s.day_of_month, Some(1..=31)) && s.day_of_week.is_none(),
            "weekly" => {
                s.day_of_month.is_none()
                    && s.day_of_week
                        .as_deref()
                        .is_some_and(|d| d.parse::<chrono::Weekday>().is_ok())
            }
            "daily" => s.day_of_month.is_none() && s.day_of_week.is_none(),
            _ => false,
        };
        let reserved = matches!(
            self.id.to_ascii_uppercase().as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "ARCHIVE"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        );
        if reserved
            || self.id.is_empty()
            || self.id.len() > 80
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || self.name.trim().is_empty()
            || self.name.chars().any(char::is_control)
        {
            return Err(SyncError::validation("Invalid backup id or display name"));
        }
        if !valid
            || s.time.len() != 5
            || chrono::NaiveTime::parse_from_str(&s.time, "%H:%M").is_err()
        {
            return Err(SyncError::validation(format!(
                "Invalid schedule for {}",
                self.id
            )));
        }
        if !absolute(&self.source_dir)
            || !absolute(&self.destination_dir)
            || self.source_dir.file_name().is_none()
        {
            return Err(SyncError::validation(
                "Backups require absolute folder paths",
            ));
        }
        Ok(())
    }
}

impl ApplicationConfig {
    /// Read the entire TOML document, preserving required legacy mirror keys.
    /// # Errors
    /// Returns I/O or configuration errors for unreadable or malformed input.
    pub fn load(path: &Path) -> Result<Self, SyncError> {
        let text = std::fs::read_to_string(path)?;
        let parsed = crate::config::preprocess_config_toml(&text);
        let mut table =
            toml::from_str::<toml::Table>(&parsed).map_err(|e| SyncError::config(e.message()))?;
        let settings = table
            .remove("backup_settings")
            .map(decode)
            .transpose()?
            .unwrap_or_default();
        let mut jobs: Vec<Job> = table
            .remove("backups")
            .map(decode)
            .transpose()?
            .unwrap_or_default();
        let sync: Option<Config> = if table.is_empty() {
            None
        } else {
            Some(decode(toml::Value::Table(table))?)
        };
        if !jobs.is_empty() {
            let mut common = vec![Config::default_app_dir()?, state_dir()?];
            if let Some(c) = &sync {
                common.push(c.source_dir().into());
                common.extend(c.resolved_dest_dirs());
            }
            common.extend(jobs.iter().map(|j| j.source_dir.clone()));
            let roots: Vec<_> = jobs.iter().map(|j| j.destination_dir.clone()).collect();
            for job in &mut jobs {
                job.protected = common.clone();
                job.protected
                    .extend(roots.iter().filter(|p| **p != job.destination_dir).cloned());
            }
        }
        Ok(Self {
            sync,
            jobs,
            settings,
        })
    }

    /// Check all roles and schedule constraints without starting any worker.
    /// # Errors
    /// Returns a validation error for incompatible roots, jobs, or invalid settings.
    pub fn validate(&self) -> Result<(), SyncError> {
        self.validate_with(&Win32NetworkResolver)
    }

    pub(crate) fn validate_with(&self, resolver: &dyn NetworkResolver) -> Result<(), SyncError> {
        if self.settings.max_concurrent_jobs != 1
            || !(1..=525600).contains(&self.settings.retry_interval_minutes)
        {
            return Err(SyncError::validation(
                "Use one backup worker and a retry interval of 1–525600 minutes",
            ));
        }
        if let Some(c) = &self.sync {
            c.validate()?;
            crate::daemon::SyncDaemon::validate_target_loops(c, resolver)?;
        } else if !self.jobs.iter().any(|j| j.enabled) {
            return Err(SyncError::validation(
                "Configure a mirror or enable at least one backup job",
            ));
        }
        let mut ids = std::collections::HashSet::new();
        for j in &self.jobs {
            j.validate()?;
            if !ids.insert(j.id.to_ascii_lowercase()) {
                return Err(SyncError::validation("Duplicate backup id"));
            }
            validate_runtime(j).map_err(SyncError::validation)?;
            if let Some(c) = &self.sync
                && c.resolved_dest_dirs()
                    .iter()
                    .any(|d| overlaps(d, &j.source_dir, resolver))
            {
                return Err(SyncError::validation(
                    "A mirror destination overlaps a backup source",
                ));
            }
        }
        Ok(())
    }
}
