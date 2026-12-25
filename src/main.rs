//! syncdir — A lightweight Windows user-session background sync utility with block-level delta synchronization.
//!
//! Mirrors a source folder to one or more destination folders using block-level
//! delta synchronization over the local network.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod launch;
#[cfg(test)]
mod launch_tests;
#[cfg(any(windows, test))]
mod windows_startup;

use launch::{
    NoticeKind, StartupNotice, TrayLaunch, classify, dispatch, report_startup, restart, run_cli,
};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use syncdir::config::Config;
use syncdir::daemon::{DaemonTrayHandler, SyncDaemon};
use syncdir::error::SyncError;
use syncdir::startup::StartupRegistry;
use syncdir::sync::{ConnectivityState, SyncStatusObserver, WatcherState};
use syncdir::tray::{DestinationState, TrayEventLoop, TrayExitReason};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{Builder, Rotation};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
#[cfg(windows)]
use windows_startup::{acquire_single_instance_mutex, notify};

#[cfg(not(windows))]
fn notify(_kind: NoticeKind, _message: &str) {}

struct WinitStatusObserver {
    proxy: winit::event_loop::EventLoopProxy<syncdir::tray::UserEvent>,
}

impl SyncStatusObserver for WinitStatusObserver {
    fn on_target_status_change(&self, target_index: usize, state: ConnectivityState) {
        let _ = self
            .proxy
            .send_event(syncdir::tray::UserEvent::StatusUpdate(
                syncdir::tray::TargetStatusUpdate {
                    target_index,
                    dest_online: state,
                },
            ));
    }

    fn on_watcher_status_change(&self, source: ConnectivityState, watcher: WatcherState) {
        let _ = self
            .proxy
            .send_event(syncdir::tray::UserEvent::WatcherStatus {
                source_online: source,
                watcher_active: watcher,
            });
    }
}

const DEFAULT_CONFIG: &str = r#"# syncdir Configuration File

# The directory to monitor for changes.
source_dir = "C:\\path\\to\\source"

# The primary destination directory to synchronize changes to.
dest_dir = "C:\\path\\to\\destination"

# Optional additional destination directories to synchronize changes to.
# dest_dirs = [
#     "D:\\backup\\destination1",
#     "E:\\backup\\destination2"
# ]

# Debounce delay in seconds before performing a sync.
debounce_seconds = 3

# Whether to propagate file and directory deletions.
propagate_deletions = true

# Files larger than this threshold (in bytes) will use block-level delta sync.
# Smaller files are copied whole. (e.g. 10485760 = 10MB)
block_sync_threshold_bytes = 10485760

# The block size in bytes used for calculating delta signatures. (e.g. 1048576 = 1MB)
block_size_bytes = 1048576

# Verify file integrity after writes using rolling/blake3 checksums.
verify_writes = true

# The retry interval in seconds when directories are offline.
retry_interval_seconds = 10
"#;

fn load_config(path: &Path) -> Result<Option<Config>, StartupNotice> {
    let read_error = |error| {
        StartupNotice::fatal(
            format!(
                "Could not read or parse the configuration file at:\n{}\n\nCheck the TOML syntax and file permissions, then start syncdir again.",
                path.display()
            ),
            error,
        )
    };

    let config = match Config::load(path) {
        Ok(config) => config,
        Err(SyncError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
            {
                Ok(mut template) => {
                    template.write_all(DEFAULT_CONFIG.as_bytes()).map_err(|error| {
                        StartupNotice::fatal(
                            format!(
                                "Could not write the configuration template at:\n{}\n\nCheck available disk space and file permissions, then start syncdir again.",
                                path.display()
                            ),
                            error.into(),
                        )
                    })?;
                    return Ok(None);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    Config::load(path).map_err(read_error)?
                }
                Err(error) => {
                    return Err(StartupNotice::fatal(
                        format!(
                            "Could not create the configuration file at:\n{}\n\nCheck file permissions, then start syncdir again.",
                            path.display()
                        ),
                        error.into(),
                    ));
                }
            }
        }
        Err(error) => return Err(read_error(error)),
    };
    config.validate().map_err(|error| {
        StartupNotice::fatal(
            format!(
                "The settings in the configuration file are invalid:\n{}\n\nCheck the source and destination paths and numeric settings, then start syncdir again.",
                path.display()
            ),
            error,
        )
    })?;
    tracing::info!(path = %path.display(), "Loaded configuration");
    Ok(Some(config))
}

fn run_daemon(
    config: Config,
    config_path: PathBuf,
    app_dir: &Path,
) -> Result<TrayExitReason, SyncError> {
    // Initialize winit event loop on main thread before creating threads
    let tray_loop = TrayEventLoop::new()?;
    let event_proxy = tray_loop.create_proxy();

    let destinations: Vec<DestinationState> = config
        .resolved_dest_dirs()
        .into_iter()
        .map(|d| DestinationState::new(d, ConnectivityState::Offline))
        .collect();

    let observer: Arc<dyn SyncStatusObserver> =
        Arc::new(WinitStatusObserver { proxy: event_proxy });

    // Start daemon orchestrator
    let daemon = SyncDaemon::start(config, app_dir, Some(observer))?;

    let handler = Arc::new(DaemonTrayHandler::new(
        config_path,
        app_dir.join("logs"),
        daemon.handle(),
        StartupRegistry,
    ));

    // Run tray UI (blocks the main thread)
    tracing::info!("Starting system tray UI loop.");
    let exit_reason = tray_loop.run(destinations, handler)?;

    daemon.shutdown();

    Ok(exit_reason)
}

/// Structure containing OS and environment diagnostic information for troubleshooting.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SystemDiagnosticInfo {
    /// Operating system product name and build (e.g. "Windows 10 Pro 22H2 (Build 19045)")
    os_version: String,
    /// System architecture (e.g. "x86_64")
    arch: String,
    /// Computer hostname if available
    hostname: String,
    /// Current execution username if available
    username: String,
    /// Application version
    app_version: String,
}

impl SystemDiagnosticInfo {
    /// Queries the OS and environment to gather diagnostic details.
    ///
    /// This method is infallible and degrades gracefully with fallback strings if registry
    /// or environment variable queries fail.
    fn collect() -> Self {
        #[cfg(windows)]
        let os_version = {
            use winreg::RegKey;
            use winreg::enums::HKEY_LOCAL_MACHINE;
            let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
            if let Ok(key) = hklm.open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") {
                let product_name: String = key
                    .get_value("ProductName")
                    .unwrap_or_else(|_| "Windows".to_string());
                let display_version: String = key
                    .get_value("DisplayVersion")
                    .or_else(|_| key.get_value("ReleaseId"))
                    .unwrap_or_default();
                let build_number: String = key.get_value("CurrentBuildNumber").unwrap_or_default();

                let mut version_str = product_name;
                if !display_version.is_empty() {
                    version_str.push(' ');
                    version_str.push_str(&display_version);
                }
                if !build_number.is_empty() {
                    version_str.push_str(&format!(" (Build {build_number})"));
                }
                version_str
            } else {
                format!("Windows ({})", std::env::consts::ARCH)
            }
        };

        #[cfg(not(windows))]
        let os_version = format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH);

        let hostname = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "UnknownHost".to_string());

        let username = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "UnknownUser".to_string());

        Self {
            os_version,
            arch: std::env::consts::ARCH.to_string(),
            hostname,
            username,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}

fn prepare_app_directory(app_dir: Result<PathBuf, SyncError>) -> Result<PathBuf, StartupNotice> {
    let app_dir = app_dir.map_err(|error| {
        StartupNotice::fatal(
            "Could not find the syncdir application directory. Check that APPDATA points to your Windows profile's application data folder, then start syncdir again.",
            error,
        )
    })?;
    fs::create_dir_all(&app_dir).map_err(|error| {
        StartupNotice::fatal(
            format!(
                "Could not create the syncdir application directory:\n{}\n\nCheck folder permissions, then start syncdir again.",
                app_dir.display()
            ),
            error.into(),
        )
    })?;
    Ok(app_dir)
}

fn initialize_logging(log_dir: &Path) -> Result<WorkerGuard, StartupNotice> {
    let on_error = |error| {
        StartupNotice::fatal(
            format!(
                "Could not initialize syncdir logging at:\n{}\n\nCheck that the log folder is writable, then start syncdir again.",
                log_dir.display()
            ),
            error,
        )
    };
    fs::create_dir_all(log_dir).map_err(|error| on_error(error.into()))?;
    let file_appender = Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix("syncdir.log")
        .max_log_files(7)
        .build(log_dir)
        .map_err(|error| on_error(io::Error::other(error).into()))?;
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let stdout_layer = cfg!(debug_assertions).then(|| {
        tracing_subscriber::fmt::layer()
            .with_writer(io::stdout)
            .with_ansi(false)
    });
    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(non_blocking)
        .with_ansi(false);

    tracing_subscriber::registry()
        .with(env_filter)
        .with(stdout_layer)
        .with(file_layer)
        .try_init()
        .map_err(|error| on_error(io::Error::other(error).into()))?;
    Ok(guard)
}

fn run_tray_launch(mode: TrayLaunch) -> u8 {
    let report = |notice: StartupNotice, logging| {
        report_startup(mode, &notice, logging, notify, &mut io::stderr().lock())
    };

    #[cfg(windows)]
    let mutex_guard = match acquire_single_instance_mutex() {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            let _ = writeln!(
                io::stderr(),
                "syncdir is already running. Only one instance is allowed."
            );
            return 0;
        }
        Err(error) => {
            return report(
                StartupNotice::fatal(
                    "Could not check for a running syncdir instance. Sign out and back in, then start syncdir again.",
                    error.into(),
                ),
                false,
            );
        }
    };
    #[cfg(not(windows))]
    let mutex_guard = ();

    let app_dir = match prepare_app_directory(Config::default_app_dir()) {
        Ok(dir) => dir,
        Err(notice) => return report(notice, false),
    };
    let _logging_guard = match initialize_logging(&app_dir.join("logs")) {
        Ok(guard) => guard,
        Err(notice) => return report(notice, false),
    };

    let sys_info = SystemDiagnosticInfo::collect();
    let _host_span = tracing::info_span!("syncdir", host = %sys_info.hostname).entered();
    tracing::info!(
        version = %sys_info.app_version,
        os = %sys_info.os_version,
        arch = %sys_info.arch,
        user = %sys_info.username,
        "System environment"
    );
    let trigger = match mode {
        TrayLaunch::Interactive => "Manual Launch",
        TrayLaunch::Autostart => "Windows Auto-Start",
    };
    tracing::info!("syncdir initialized (Trigger: {trigger})");
    install_panic_hook();

    let config_path = app_dir.join("config.toml");
    let config = match load_config(&config_path) {
        Ok(Some(config)) => config,
        Ok(None) => return report(StartupNotice::template_created(&config_path), true),
        Err(notice) => return report(notice, true),
    };

    match run_daemon(config, config_path, &app_dir) {
        Ok(TrayExitReason::UserExit) => {
            tracing::info!("syncdir daemon shut down cleanly.");
            0
        }
        Ok(TrayExitReason::Restart) => {
            tracing::info!("Restarting syncdir daemon...");
            match restart(mutex_guard, std::env::current_exe, |command| {
                command.spawn().map(drop)
            }) {
                Ok(()) => 0,
                Err(notice) => {
                    // Reload came from a tray action even if this instance started at login.
                    report_startup(
                        TrayLaunch::Interactive,
                        &notice,
                        true,
                        notify,
                        &mut io::stderr().lock(),
                    )
                }
            }
        }
        Err(error) => report(
            StartupNotice::fatal(
                format!(
                    "Could not start or run syncdir. Check the logs at:\n{}\n\nCorrect the reported issue, then start syncdir again.",
                    app_dir.join("logs").display()
                ),
                error,
            ),
            true,
        ),
    }
}

fn main() -> ExitCode {
    let mode = classify(std::env::args_os().skip(1));
    ExitCode::from(dispatch(
        mode,
        |command| {
            #[cfg(windows)]
            let _console = windows_startup::prepare_cli_output();
            run_cli(
                command,
                &StartupRegistry,
                &mut io::stdout().lock(),
                &mut io::stderr().lock(),
            )
        },
        run_tray_launch,
    ))
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|panic_info| {
        let payload = panic_info.payload();
        let message = if let Some(s) = payload.downcast_ref::<&str>() {
            *s
        } else if let Some(s) = payload.downcast_ref::<String>() {
            s.as_str()
        } else {
            "unknown panic payload"
        };
        let location = panic_info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_string());

        tracing::error!("Daemon panic at {location}: {message}");
        std::process::exit(1);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use syncdir::startup::MockStartupRegistry;
    use syncdir::sync::SyncCommand;
    use syncdir::tray::TrayActionHandler;

    #[test]
    fn test_sync_daemon_lifecycle() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("src");
        let dst = temp.path().join("dst");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        let config = syncdir::config::Config::test_default(src, dst);
        let daemon = SyncDaemon::start(config, temp.path(), None).expect("daemon start");
        assert!(daemon.config().retry_interval_seconds() > 0);
        daemon.shutdown();
    }

    #[test]
    fn test_daemon_tray_handler() {
        let (tx, rx) = channel();
        let mock_registry = MockStartupRegistry::new(false);
        let handle = syncdir::daemon::DaemonHandle::new(tx);
        let handler = DaemonTrayHandler::new(
            PathBuf::from("config.toml"),
            PathBuf::from("logs"),
            handle,
            mock_registry,
        );

        assert!(!handler.is_startup_enabled().unwrap());
        assert!(handler.on_toggle_startup(true).unwrap());
        assert!(handler.is_startup_enabled().unwrap());
        assert!(!handler.on_toggle_startup(false).unwrap());
        assert!(!handler.is_startup_enabled().unwrap());

        handler.on_sync_now().unwrap();
        assert_eq!(rx.recv().unwrap(), SyncCommand::TriggerFullScan);
    }

    #[test]
    fn test_system_diagnostic_info_collect() {
        let info = SystemDiagnosticInfo::collect();
        assert!(
            !info.os_version.is_empty(),
            "os_version should not be empty"
        );
        assert!(!info.arch.is_empty(), "arch should not be empty");
        assert!(!info.hostname.is_empty(), "hostname should not be empty");
        assert!(!info.username.is_empty(), "username should not be empty");
        assert_eq!(info.app_version, env!("CARGO_PKG_VERSION"));
    }
}
