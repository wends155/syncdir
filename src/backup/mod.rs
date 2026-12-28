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

pub(crate) fn overlaps(a: &Path, b: &Path, resolver: &dyn NetworkResolver) -> bool {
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
// entirely on fixed disks. Access denied and ambiguous aliases still fail.
#[cfg(windows)]
fn offline_sibling(path: &Path, roots: [&Path; 2], error: &std::io::Error) -> bool {
    use std::path::{Component, Prefix};
    matches!(error.raw_os_error(), Some(53 | 64 | 67 | 1231 | 1232))
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(..)))
        && roots.into_iter().all(fixed_local_drive)
}

fn validate_runtime(job: &Job) -> Result<(), String> {
    // Missing leaves are valid for mirrors, but the nearest existing
    // ancestor must be resolvable before we can prove path isolation.
    for path in job
        .protected
        .iter()
        .chain([&job.source_dir, &job.destination_dir])
    {
        let mut resolved = false;
        for parent in path.ancestors() {
            match parent.canonicalize() {
                Ok(_) => {
                    resolved = true;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                #[cfg(windows)]
                Err(e) if offline_sibling(path, [&job.source_dir, &job.destination_dir], &e) => {
                    resolved = true;
                    break;
                }
                Err(e) => return Err(format!("Cannot verify root isolation for {}: {e}", job.id)),
            }
        }
        if !resolved {
            return Err(format!("Cannot verify root isolation for {}", job.id));
        }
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
                "Configure a mirror or enable at least one backup job",
            ));
        }
        let mut ids = std::collections::HashSet::new();
        for j in &self.jobs {
            j.validate()?;
            snapshot::validate_pattern(j).map_err(SyncError::validation)?;
            if !ids.insert(j.id.to_ascii_lowercase()) {
                return Err(SyncError::validation("Duplicate backup id"));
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
    fn independent_local_job_tolerates_offline_unc_but_not_denied_access() {
        let local = tempfile::tempdir().unwrap();
        let remote = Path::new(r"\\offline\projects\history");
        let unreachable = std::io::Error::from_raw_os_error(53);
        let denied = std::io::Error::from_raw_os_error(5);
        let roots = [local.path(), local.path()];
        assert!(offline_sibling(remote, roots, &unreachable));
        assert!(!offline_sibling(remote, roots, &denied));
        assert!(!offline_sibling(local.path(), roots, &unreachable));
        assert!(!offline_sibling(
            remote,
            [local.path(), remote],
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
