//! Launch routing and diagnostics for the executable.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;
use syncdir::error::SyncError;
use syncdir::startup::RegistryBackend;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CliCommand {
    Help,
    Version,
    Register,
    Unregister,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TrayLaunch {
    Interactive,
    Autostart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaunchMode {
    Cli(CliCommand),
    Tray(TrayLaunch),
}

pub(super) fn classify(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> LaunchMode {
    // Discover the highest-priority option regardless of argument order.
    let args: Vec<_> = args.into_iter().collect();
    for (long, short, command) in [
        ("--help", "-h", CliCommand::Help),
        ("--version", "-v", CliCommand::Version),
        (
            "--register-startup",
            "--register-startup",
            CliCommand::Register,
        ),
        (
            "--unregister-startup",
            "--unregister-startup",
            CliCommand::Unregister,
        ),
    ] {
        if args
            .iter()
            .any(|arg| arg.as_ref() == long || arg.as_ref() == short)
        {
            return LaunchMode::Cli(command);
        }
    }
    if args.iter().any(|arg| arg.as_ref() == "--autostart") {
        LaunchMode::Tray(TrayLaunch::Autostart)
    } else {
        LaunchMode::Tray(TrayLaunch::Interactive)
    }
}

pub(super) fn dispatch(
    mode: LaunchMode,
    cli: impl FnOnce(CliCommand) -> u8,
    tray: impl FnOnce(TrayLaunch) -> u8,
) -> u8 {
    match mode {
        LaunchMode::Cli(command) => cli(command),
        LaunchMode::Tray(mode) => tray(mode),
    }
}

pub(super) fn run_cli(
    command: CliCommand,
    registry: &impl RegistryBackend,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> u8 {
    let status = match command {
        CliCommand::Help => {
            let _ = writeln!(
                stdout,
                "syncdir v{} — Windows background folder synchronization daemon\n{}\n{}

USAGE:
    syncdir [OPTIONS]

OPTIONS:
    --help, -h               Print this help message and exit
    --version, -v            Print version and exit
    --register-startup       Register syncdir to start on Windows login and exit
    --unregister-startup     Remove syncdir from Windows startup and exit

When run without options, syncdir starts the background sync daemon.",
                env!("CARGO_PKG_VERSION"),
                syncdir::COPYRIGHT,
                env!("CARGO_PKG_REPOSITORY")
            );
            0
        }
        CliCommand::Version => {
            let _ = writeln!(
                stdout,
                "syncdir {} {}",
                env!("CARGO_PKG_VERSION"),
                syncdir::COPYRIGHT
            );
            0
        }
        CliCommand::Register => match registry.register() {
            Ok(()) => {
                let _ = writeln!(
                    stdout,
                    "Successfully registered syncdir for Windows startup."
                );
                0
            }
            Err(error) => {
                let _ = writeln!(stderr, "Failed to register startup: {error}");
                1
            }
        },
        CliCommand::Unregister => match registry.unregister() {
            Ok(()) => {
                let _ = writeln!(stdout, "Successfully removed syncdir from Windows startup.");
                0
            }
            Err(error) => {
                let _ = writeln!(stderr, "Failed to unregister startup: {error}");
                1
            }
        },
    };
    // GUI callers may have no destination for a stream. Keep the operation's
    // exit status even if a handle is unavailable or the reader closed a pipe.
    let _ = stdout.flush();
    let _ = stderr.flush();
    status
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NoticeKind {
    Info,
    Error,
}

#[derive(Debug)]
pub(super) struct StartupNotice {
    kind: NoticeKind,
    message: String,
    error: Option<Box<SyncError>>,
}

impl StartupNotice {
    pub(super) fn template_created(path: &Path) -> Self {
        Self {
            kind: NoticeKind::Info,
            message: format!(
                "Created a configuration file at:\n{}\n\nPlease edit the configuration file with your source and destination folders, then start syncdir again.",
                path.display()
            ),
            error: None,
        }
    }

    pub(super) fn fatal(message: impl Into<String>, error: SyncError) -> Self {
        Self {
            kind: NoticeKind::Error,
            message: message.into(),
            error: Some(Box::new(error)),
        }
    }
}

pub(super) fn report_startup(
    mode: TrayLaunch,
    notice: &StartupNotice,
    logging: bool,
    notify: impl FnOnce(NoticeKind, &str),
    stderr: &mut impl Write,
) -> u8 {
    if logging {
        if let Some(error) = &notice.error {
            tracing::error!(%error, "{}", notice.message);
        } else {
            tracing::warn!("{}", notice.message);
        }
    } else {
        let _ = writeln!(stderr, "{}", notice.message);
        let _ = stderr.flush();
    }
    if mode == TrayLaunch::Interactive {
        notify(notice.kind, &notice.message);
    }
    u8::from(notice.kind == NoticeKind::Error)
}

pub(super) fn restart<G>(
    guard: G,
    current_exe: impl FnOnce() -> io::Result<std::path::PathBuf>,
    spawn: impl FnOnce(&mut Command) -> io::Result<()>,
) -> Result<(), StartupNotice> {
    drop(guard);
    let exe = current_exe().map_err(|error| {
        StartupNotice::fatal(
            "Could not find the syncdir executable after reload. Please start syncdir manually.",
            error.into(),
        )
    })?;
    tracing::info!(exe = %exe.display(), "Re-launching syncdir process");
    spawn(&mut Command::new(&exe)).map_err(|error| {
        StartupNotice::fatal(
            format!(
                "Could not restart syncdir from:\n{}\n\nPlease start syncdir manually.",
                exe.display()
            ),
            error.into(),
        )
    })
}
