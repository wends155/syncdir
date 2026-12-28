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
    #[serde(skip)]
    writers: Vec<PathBuf>,
}

fn yes() -> bool {
    true
}
fn pattern() -> String {
    "{year}/{month_name}/{source_name}_{MM}_{DD}_{YYYY}".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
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

fn decode<T: serde::de::DeserializeOwned>(
    section: &str,
    value: toml::Value,
) -> Result<T, SyncError> {
    value.try_into().map_err(|error: toml::de::Error| {
        // The decoder's type errors can include the supplied value. Keep only
        // field names and the kind of problem in the public diagnostic.
        let message = error.message();
        let display = error.to_string();
        let context = display
            .strip_prefix(message)
            .and_then(|tail| tail.strip_prefix("\nin `"))
            .and_then(|tail| tail.strip_suffix("`\n"))
            .filter(|path| path.split('.').all(field_name));
        let location = match context {
            Some(path) => format!("{section}.{path}"),
            None => section.into(),
        };
        for (prefix, kind) in [
            ("missing field `", "Missing"),
            ("unknown field `", "Unknown"),
        ] {
            if let Some(tail) = message.strip_prefix(prefix) {
                let field = tail.split_once('`').filter(|(field, rest)| {
                    field_name(field) && (rest.is_empty() || rest.starts_with(", expected "))
                });
                return SyncError::config(match field {
                    Some((field, _)) => format!("{kind} field {location}.{field}"),
                    None => format!("{kind} field in {location}"),
                });
            }
        }
        SyncError::config(format!("Invalid value for {location}"))
    })
}

fn field_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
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

// A UNC ancestor walk ends at the share root. An exported subfolder can
// therefore hide a protected local parent. Query only this computer and
// verify the export identity before equating a remote name with a local path.
#[cfg(windows)]
fn local_share_path(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    #[repr(C)]
    struct ShareInfo {
        name: *const u16,
        kind: u32,
        remark: *const u16,
        permissions: u32,
        max_uses: u32,
        current_uses: u32,
        path: *const u16,
        password: *const u16,
    }
    #[link(name = "Netapi32")]
    unsafe extern "system" {
        fn NetShareGetInfo(
            server: *const u16,
            name: *const u16,
            level: u32,
            info: *mut *mut ShareInfo,
        ) -> u32;
        fn NetApiBufferFree(info: *mut std::ffi::c_void) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn lstrlenW(value: *const u16) -> i32;
    }
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    let Prefix::UNC(server, share) = prefix.kind() else {
        return None;
    };
    let name: Vec<_> = share.encode_wide().chain(Some(0)).collect();
    let mut info = std::ptr::null_mut();
    // SAFETY: null server selects the local machine, name is terminated,
    // and level 2 returns a system-allocated SHARE_INFO_2 on success.
    if unsafe { NetShareGetInfo(std::ptr::null(), name.as_ptr(), 2, &mut info) } != 0
        || info.is_null()
    {
        return None;
    }
    // SAFETY: copy the UTF-16 path from the live level-2 buffer, then free
    // that buffer exactly once. No references to it escape this block.
    let backing = unsafe {
        let raw = (*info).path;
        let length = if raw.is_null() { 0 } else { lstrlenW(raw) };
        let value = (length > 0)
            .then(|| String::from_utf16_lossy(std::slice::from_raw_parts(raw, length as usize)));
        NetApiBufferFree(info.cast());
        PathBuf::from(value?)
    };
    let root = path.ancestors().last()?;
    if !server.eq_ignore_ascii_case("localhost") && server != "127.0.0.1" {
        let local = snapshot::paths::directory(&backing).ok()?;
        if snapshot::paths::directory(root).ok()?.identity != local.identity {
            return None;
        }
    }
    Some(backing.join(path.strip_prefix(root).ok()?))
}

fn aliases(path: &Path, resolver: &dyn NetworkResolver) -> Vec<PathBuf> {
    let mut result = vec![path.to_owned(), resolver.try_resolve_unc_path(path)];
    #[cfg(windows)]
    if let Some(backing) = local_share_path(&result[1]) {
        if let Ok(canonical) = backing.canonicalize() {
            result.push(canonical);
        }
        result.push(backing);
    }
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

// A local directory and its SMB export can have unrelated canonical names.
// Compare directory handles as well, including a not-yet-created leaf below
// the nearest existing parent. Sharing only a common ancestor is safe.
fn physical_overlap(a: &Path, b: &Path) -> bool {
    fn existing(path: &Path) -> Option<(snapshot::paths::Directory, &Path)> {
        for parent in path.ancestors().filter(|p| p.is_absolute()) {
            match snapshot::paths::directory(parent) {
                Ok(pin) => return Some((pin, parent)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return None,
            }
        }
        None
    }
    let (Some((left, l)), Some((right, r))) = (existing(a), existing(b)) else {
        return false;
    };
    if left.identity == right.identity {
        let suffix = |path: &Path, parent: &Path| {
            PathBuf::from(
                path.strip_prefix(parent)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .to_uppercase(),
            )
        };
        let x = suffix(a, l);
        let y = suffix(b, r);
        return x.starts_with(&y) || y.starts_with(&x);
    }
    let ancestor = |root: &snapshot::paths::Directory, child: &Path| {
        child
            .ancestors()
            .skip(1)
            .filter(|p| p.is_absolute())
            .any(|path| {
                snapshot::paths::directory(path).is_ok_and(|pin| root.identity == pin.identity)
            })
    };
    (a == l && ancestor(&left, r)) || (b == r && ancestor(&right, l))
}

fn overlaps(a: &Path, b: &Path, resolver: &dyn NetworkResolver) -> bool {
    let right = aliases(b, resolver);
    aliases(a, resolver)
        .iter()
        .any(|a| right.iter().any(|b| a.starts_with(b) || b.starts_with(a)))
        || physical_overlap(a, b)
}

#[cfg(windows)]
fn fixed_local_drive(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
    {
        return false;
    }
    let Some(root) = path.ancestors().last() else {
        return false;
    };
    let wide: Vec<_> = root.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: wide contains the NUL-terminated drive root for this call.
    unsafe { GetDriveTypeW(wide.as_ptr()) == 3 }
}

// Only tolerate an unreachable network path for a job that operates
// entirely on fixed disks. Mirrors can delete files, so they must verify
// every protected path even when the active target is a local disk.
#[cfg(windows)]
fn offline_sibling(path: &Path, backup_roots: Option<[&Path; 2]>, error: &std::io::Error) -> bool {
    use std::path::{Component, Prefix};
    matches!(error.raw_os_error(), Some(53 | 64 | 67 | 1231 | 1232))
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(..)))
        && backup_roots.is_some_and(|roots| roots.into_iter().all(fixed_local_drive))
}

// Resolve missing leaves from the nearest existing parent. An error opening
// any ancestor of that parent must not be mistaken for disjoint storage.
fn identifiable(path: &Path, backup_roots: Option<[&Path; 2]>) -> bool {
    for parent in path.ancestors().filter(|p| p.is_absolute()) {
        match parent.canonicalize() {
            Ok(_) => return snapshot::paths::ancestors(parent).is_ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            #[cfg(windows)]
            Err(e) if offline_sibling(path, backup_roots, &e) => return true,
            Err(_) => return false,
        }
    }
    false
}

pub(crate) fn mirror_isolated(
    target: &Path,
    protected: &[PathBuf],
    resolver: &dyn NetworkResolver,
) -> bool {
    protected.is_empty()
        || (identifiable(target, None)
            && protected
                .iter()
                .all(|root| identifiable(root, None) && !overlaps(target, root, resolver)))
}

fn validate_runtime(job: &Job) -> Result<(), String> {
    let roots = [job.source_dir.as_path(), job.destination_dir.as_path()];
    if !job
        .protected
        .iter()
        .map(PathBuf::as_path)
        .chain(roots)
        .all(|path| identifiable(path, Some(roots)))
    {
        return Err(format!("Cannot verify root isolation for {}", job.id));
    }
    validate_roles(job, &Win32NetworkResolver)
}

fn validate_roles(job: &Job, resolver: &dyn NetworkResolver) -> Result<(), String> {
    if job
        .writers
        .iter()
        .any(|p| overlaps(&job.source_dir, p, resolver))
    {
        return Err(format!("Unsafe backup source overlap for {}", job.id));
    }
    if std::iter::once(&job.source_dir)
        .chain(&job.protected)
        .any(|p| overlaps(&job.destination_dir, p, resolver))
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
    let state = path.join("syncdir");
    #[cfg(windows)]
    {
        if !fixed_local_drive(&path) {
            return Err(SyncError::validation(
                "Backup journal requires a fixed local drive",
            ));
        }
        for ancestor in state.ancestors() {
            match ancestor.symlink_metadata() {
                Ok(meta) if crate::sync::path_safety::is_reparse_or_symlink_meta(&meta) => {
                    return Err(SyncError::validation(
                        "Backup state cannot use a redirected directory",
                    ));
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
    }
    Ok(state)
}

impl Job {
    fn validate(&self) -> Result<(), SyncError> {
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
        {
            return Err(SyncError::validation("Invalid backups.id"));
        }
        if self.name.trim().is_empty() || self.name.chars().any(char::is_control) {
            return Err(SyncError::validation("Invalid backups.name"));
        }
        self.schedule.validate()?;
        if !absolute(&self.source_dir) || self.source_dir.file_name().is_none() {
            return Err(SyncError::validation(
                "backups.source_dir must identify an absolute folder below the drive or share root",
            ));
        }
        if !absolute(&self.destination_dir) {
            return Err(SyncError::validation(
                "backups.destination_dir must be absolute",
            ));
        }
        Ok(())
    }
}

impl Schedule {
    fn validate(&self) -> Result<(), SyncError> {
        let invalid = match self.frequency.as_str() {
            "monthly" if self.day_of_week.is_some() => {
                Some("backups.schedule.day_of_week is only allowed for weekly schedules")
            }
            "monthly" if !matches!(self.day_of_month, Some(1..=31)) => {
                Some("backups.schedule.day_of_month must be 1–31 for monthly schedules")
            }
            "weekly" | "daily" if self.day_of_month.is_some() => {
                Some("backups.schedule.day_of_month is only allowed for monthly schedules")
            }
            "weekly"
                if self
                    .day_of_week
                    .as_deref()
                    .is_none_or(|d| d.parse::<chrono::Weekday>().is_err()) =>
            {
                Some("backups.schedule.day_of_week must be a weekday for weekly schedules")
            }
            "daily" if self.day_of_week.is_some() => {
                Some("backups.schedule.day_of_week is only allowed for weekly schedules")
            }
            "monthly" | "weekly" | "daily" => None,
            _ => Some("backups.schedule.frequency must be monthly, weekly or daily"),
        };
        if let Some(message) = invalid {
            return Err(SyncError::validation(message));
        }
        if !matches!(
            self.time.as_bytes(),
            [b'0'..=b'9', b'0'..=b'9', b':', b'0'..=b'9', b'0'..=b'9']
        ) || chrono::NaiveTime::parse_from_str(&self.time, "%H:%M").is_err()
        {
            return Err(SyncError::validation(
                "backups.schedule.time must be HH:MM in 24-hour time",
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
        let mut table = toml::from_str::<toml::Table>(&parsed).map_err(|error| {
            let Some(span) = error.span() else {
                return SyncError::config("Invalid TOML");
            };
            let line = 1 + parsed.as_bytes()[..span.start.min(parsed.len())]
                .iter()
                .filter(|&&byte| byte == b'\n')
                .count();
            SyncError::config(format!("Invalid TOML at line {line}"))
        })?;
        let settings = table
            .remove("backup_settings")
            .map(|value| decode("backup_settings", value))
            .transpose()?
            .unwrap_or_default();
        let mut jobs: Vec<Job> = table
            .remove("backups")
            .map(|value| decode("backups", value))
            .transpose()?
            .unwrap_or_default();
        // The legacy mirror intentionally ignores other applications' settings.
        // A misspelled backup table, however, could silently park all schedules.
        if table.iter().any(|(key, value)| {
            key.to_ascii_lowercase().starts_with("backup")
                && (value.is_table()
                    || value
                        .as_array()
                        .is_some_and(|rows| rows.iter().any(toml::Value::is_table)))
        }) {
            return Err(SyncError::config(
                "Unknown backup table. Use [[backups]] or [backup_settings]",
            ));
        }
        let sync: Option<Config> = if table.is_empty() {
            None
        } else {
            Some(decode("mirror", toml::Value::Table(table))?)
        };
        if !jobs.is_empty() {
            let mut writers = vec![Config::default_app_dir()?, state_dir()?];
            if let Some(c) = &sync {
                writers.extend(c.resolved_dest_dirs());
            }
            let mut common = writers.clone();
            if let Some(c) = &sync {
                common.push(c.source_dir().into());
            }
            common.extend(jobs.iter().map(|j| j.source_dir.clone()));
            let roots: Vec<_> = jobs.iter().map(|j| j.destination_dir.clone()).collect();
            for job in &mut jobs {
                job.writers = writers.clone();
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
        if self.settings.max_concurrent_jobs != 1 {
            return Err(SyncError::validation(
                "backup_settings.max_concurrent_jobs must be 1",
            ));
        }
        if !(1..=525600).contains(&self.settings.retry_interval_minutes) {
            return Err(SyncError::validation(
                "backup_settings.retry_interval_minutes must be 1–525600",
            ));
        }
        if let Some(c) = &self.sync {
            c.validate()?;
            crate::daemon::SyncDaemon::validate_target_loops(c, resolver)?;
            if !self.jobs.is_empty() {
                let internal = [Config::default_app_dir()?, state_dir()?];
                if c.resolved_dest_dirs()
                    .iter()
                    .map(PathBuf::as_path)
                    .chain([c.source_dir()])
                    .any(|p| internal.iter().any(|root| overlaps(p, root, resolver)))
                {
                    return Err(SyncError::validation(
                        "Mirror folders must be separate from application settings, logs and backup state",
                    ));
                }
            }
        } else if !self.jobs.iter().any(|j| j.enabled) {
            return Err(SyncError::validation(
                "Configure a mirror or set backups.enabled to true for at least one job",
            ));
        }
        let mut ids = std::collections::HashSet::new();
        for j in &self.jobs {
            j.validate()?;
            snapshot::validate_pattern(j)
                .map_err(|_| SyncError::validation("Invalid backups.folder_pattern"))?;
            if !ids.insert(j.id.to_ascii_lowercase()) {
                return Err(SyncError::validation("Duplicate backups.id"));
            }
            validate_roles(j, resolver).map_err(SyncError::validation)?;
        }
        Ok(())
    }
}

pub(crate) mod manager;
mod snapshot;

use crate::{
    daemon::{DaemonTrayHandler, SyncDaemon},
    startup::StartupRegistry,
    sync::{ConnectivityState, SyncStatusObserver},
    tray::{DestinationState, TrayEventLoop, TrayExitReason},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

static MIRROR_WORK: AtomicUsize = AtomicUsize::new(0);
pub(crate) struct MirrorWork;
impl MirrorWork {
    pub(crate) fn begin() -> Self {
        MIRROR_WORK.fetch_add(1, Ordering::Relaxed);
        Self
    }
}
impl Drop for MirrorWork {
    fn drop(&mut self) {
        MIRROR_WORK.fetch_sub(1, Ordering::Relaxed);
    }
}
fn yield_to_sync() {
    if MIRROR_WORK.load(Ordering::Relaxed) > 0 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

impl ApplicationConfig {
    /// Run the configured engines until the tray requests exit or restart.
    /// The caller retains the instance guard until all writers have stopped.
    /// # Errors
    /// Returns an error on invalid configuration, worker initialization or tray failure.
    pub fn run(
        self,
        config_path: PathBuf,
        app_dir: &Path,
        tray_loop: TrayEventLoop,
        observer: Arc<dyn SyncStatusObserver>,
    ) -> Result<TrayExitReason, SyncError> {
        self.validate()?;
        let destinations = self
            .sync
            .as_ref()
            .into_iter()
            .flat_map(Config::resolved_dest_dirs)
            .map(|d| DestinationState::new(d, ConnectivityState::Offline))
            .collect();
        // Recheck the active mirror target after drive mappings change, including
        // when a backup job is disabled but its history is still present.
        let mut protected = Vec::new();
        if !self.jobs.is_empty() && self.sync.is_some() {
            protected.extend([Config::default_app_dir()?, state_dir()?]);
            for job in &self.jobs {
                protected.extend([job.source_dir.clone(), job.destination_dir.clone()]);
            }
        }
        let daemon = self
            .sync
            .map(|cfg| {
                SyncDaemon::start_guarded(
                    crate::daemon::SqliteEngineFactory,
                    cfg,
                    app_dir,
                    Some(observer),
                    Arc::new(Win32NetworkResolver),
                    &protected,
                )
            })
            .transpose()?;
        let handler = Arc::new(DaemonTrayHandler::application(
            config_path,
            app_dir.join("logs"),
            daemon.as_ref().map(SyncDaemon::handle),
            StartupRegistry,
        ));
        let jobs: Vec<_> = self.jobs.into_iter().filter(|j| j.enabled).collect();
        let backups = if jobs.is_empty() {
            if let Ok(state) = state_dir()
                && let Err(error) = manager::deactivate_existing(&state)
            {
                tracing::warn!(%error,"Could not park previous backup schedules");
            }
            None
        } else {
            let manager = manager::Manager::start(jobs.clone(), self.settings, state_dir()?)
                .map_err(SyncError::validation)?;
            Some((jobs, manager))
        };
        let exit = tray_loop.run_application(destinations, handler, backups);
        if let Some(d) = daemon {
            d.shutdown();
        }
        exit
    }
}

#[cfg(test)]
mod validation_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn combined_and_backup_only_preserve_paths_defaults_and_table_ownership() {
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().join("config.toml");
        let backup = r#"
[backup_settings]
bandwidth_limit_mbps = 12

[[backups]]
id = 'sag-mill'
name = 'SAG Mill'
'source_dir' = 'C:\ABB\Exports\SAGMill'
"destination_dir" = "\\nas\backups\ABB"
[backups.schedule]
frequency = 'monthly'
day_of_month = 26
time = '22:00'

[[backups]]
id = 'crusher'
name = 'Crusher'
enabled = false
source_dir = 'C:\GE\Exports\Crusher'
destination_dir = '\\nas\backups\GE'
skip_unchanged = false
folder_pattern = '{year}/{source_name}'
[backups.schedule]
frequency = 'weekly'
day_of_week = 'Sunday'
time = '21:00'
"#;
        let mirror = include_str!("../../tests/fixtures/v0.1.15.toml").replace("\r\n", "\n");
        for prefix in ["", &mirror] {
            let input = format!("{prefix}{backup}").replace('\n', "\r\n");
            std::fs::write(&path, input.as_bytes()).unwrap();
            let app = ApplicationConfig::load(&path).unwrap();
            assert_eq!(app.sync.is_some(), !prefix.is_empty());
            assert_eq!(app.jobs.len(), 2);
            assert_eq!(app.settings.max_concurrent_jobs, 1);
            assert_eq!(app.settings.bandwidth_limit_mbps, 12);
            assert_eq!(app.settings.retry_interval_minutes, 15);
            let first = &app.jobs[0];
            assert!(first.enabled);
            assert!(first.skip_unchanged);
            assert_eq!(first.folder_pattern, pattern());
            assert_eq!(first.source_dir, Path::new(r"C:\ABB\Exports\SAGMill"));
            assert_eq!(first.destination_dir, Path::new(r"\\nas\backups\ABB"));
            assert_eq!(first.schedule.day_of_month, Some(26));
            assert_eq!(first.schedule.day_of_week, None);
            let second = &app.jobs[1];
            assert!(!second.enabled);
            assert!(!second.skip_unchanged);
            assert_eq!(second.folder_pattern, "{year}/{source_name}");
            assert_eq!(second.source_dir, Path::new(r"C:\GE\Exports\Crusher"));
            assert_eq!(second.destination_dir, Path::new(r"\\nas\backups\GE"));
            assert_eq!(second.schedule.day_of_month, None);
            assert_eq!(second.schedule.day_of_week.as_deref(), Some("Sunday"));
            assert_eq!(std::fs::read(&path).unwrap(), input.as_bytes());
        }
    }

    #[cfg(windows)]
    #[test]
    fn independent_local_job_tolerates_offline_unc_but_not_denied_access() {
        let local = tempfile::tempdir().unwrap();
        let remote = Path::new(r"\\offline\projects\history");
        let unreachable = std::io::Error::from_raw_os_error(53);
        let denied = std::io::Error::from_raw_os_error(5);
        let roots = Some([local.path(), local.path()]);
        assert!(offline_sibling(remote, roots, &unreachable));
        // An unavailable export can hide a protected child of a local mirror.
        assert!(!offline_sibling(remote, None, &unreachable));
        let unavailable = PathBuf::from(format!(
            r"\\{}\syncdir-{}\projects",
            std::env::var("COMPUTERNAME").unwrap(),
            uuid::Uuid::new_v4()
        ));
        assert!(!mirror_isolated(
            local.path(),
            &[unavailable],
            &crate::net::MockNetworkResolver::new()
        ));
        assert!(!offline_sibling(remote, roots, &denied));
        assert!(!offline_sibling(local.path(), roots, &unreachable));
        assert!(!offline_sibling(
            remote,
            Some([local.path(), remote]),
            &unreachable
        ));
    }

    #[test]
    fn mapped_share_and_writer_aliases_cannot_cross_backup_roots() {
        let mut job: Job = toml::from_str(
            r#"
id="abb"
name="Project"
source_dir='C:\Engineering'
destination_dir='Z:\History'
[schedule]
frequency="daily"
time="01:00"
"#,
        )
        .unwrap();
        let resolver = crate::net::MockNetworkResolver::new();
        job.protected
            .push(PathBuf::from(r"\\server\share\history\another"));
        resolver.set_alternate_path(&job.destination_dir, r"\\SERVER\SHARE\History");
        assert!(validate_roles(&job, &resolver).is_err());
        job.protected.clear();
        job.writers.push(PathBuf::from(r"C:\Engineering\target"));
        assert!(validate_roles(&job, &resolver).is_err());
    }
}

#[cfg(test)]
mod legacy_projection {
    use super::*;

    #[test]
    fn archived_template_and_multiple_destinations_preserve_mirror_settings() {
        // Archived verbatim from the v0.1.15 startup template.
        let template = include_str!("../../tests/fixtures/v0.1.15.toml").replace("\r\n", "\n");
        let multi = template.replace(
            r#"dest_dir = "C:\\path\\to\\destination""#,
            r#"dest_dirs = ['D:\First', '\\server\share\Second']"#,
        );
        assert_ne!(template, multi);
        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().join("config.toml");
        for (input, count) in [(template, 1), (multi, 2)] {
            std::fs::write(&path, &input).unwrap();
            let legacy = Config::load(&path).unwrap();
            let application = ApplicationConfig::load(&path).unwrap();
            assert!(application.jobs.is_empty());
            let mirror = application.sync.unwrap();
            assert_eq!(mirror.resolved_dest_dirs().len(), count);
            assert_eq!(
                toml::to_string(&legacy).unwrap(),
                toml::to_string(&mirror).unwrap()
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), input);
        }
    }
}
