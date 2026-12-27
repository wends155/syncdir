use super::*;
use crate::launch::{CliCommand, LaunchMode};
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::io;
use std::path::Path;
use syncdir::startup::{MockStartupRegistry, RegistryBackend};
use windows_startup::{ConsoleAttachment, OutputStream, preserve_cli_streams};

#[test]
fn cli_routing_precedes_single_instance_check() {
    let instances = Cell::new(1);
    for (args, expected) in [
        (
            &["--version", "--register-startup", "-h"][..],
            CliCommand::Help,
        ),
        (&["--autostart", "--help"][..], CliCommand::Help),
        (&["--unregister-startup", "-v"][..], CliCommand::Version),
        (&["--autostart", "--version"][..], CliCommand::Version),
        (
            &["--unregister-startup", "--register-startup"][..],
            CliCommand::Register,
        ),
        (
            &["--autostart", "--unregister-startup"][..],
            CliCommand::Unregister,
        ),
    ] {
        let status = dispatch(
            classify(args.iter().copied()),
            |command| {
                assert_eq!(command, expected);
                0
            },
            |_| {
                instances.set(2);
                panic!("CLI tried to enter the daemon path");
            },
        );
        assert_eq!(status, 0);
        assert_eq!(instances.get(), 1);
    }
    assert_eq!(
        classify(["--unknown"]),
        LaunchMode::Tray(TrayLaunch::Interactive)
    );
    assert_eq!(
        classify(["--unknown", "--autostart"]),
        LaunchMode::Tray(TrayLaunch::Autostart)
    );
}

#[test]
fn startup_cli_uses_expected_stream_and_registry_status() {
    let backend = MockStartupRegistry::new(false);
    for (command, success, failure, registered) in [
        (
            CliCommand::Register,
            "Successfully registered syncdir for Windows startup.\n",
            "Failed to register startup:",
            true,
        ),
        (
            CliCommand::Unregister,
            "Successfully removed syncdir from Windows startup.\n",
            "Failed to unregister startup:",
            false,
        ),
    ] {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        assert_eq!(run_cli(command, &backend, &mut stdout, &mut stderr), 0);
        assert_eq!(stdout, success.as_bytes());
        assert!(stderr.is_empty());
        assert_eq!(backend.is_registered().unwrap(), registered);

        stdout.clear();
        backend.set_injected_error(Some(io::Error::from(io::ErrorKind::PermissionDenied)));
        assert_eq!(run_cli(command, &backend, &mut stdout, &mut stderr), 1);
        assert!(stdout.is_empty());
        assert!(String::from_utf8(stderr).unwrap().starts_with(failure));
        backend.set_injected_error(None);
        assert_eq!(backend.is_registered().unwrap(), registered);
    }
}

#[test]
fn startup_failures_report_once_without_exposing_raw_configuration() {
    let profile = tempfile::tempdir().unwrap();
    let app_dir = profile.path().join("syncdir");
    let logs = app_dir.join("logs");
    let config = app_dir.join("config.toml");
    let unavailable = prepare_app_directory(Err(SyncError::config("missing APPDATA"))).unwrap_err();
    assert_eq!(prepare_app_directory(Ok(app_dir.clone())).unwrap(), app_dir);
    fs::write(&logs, "a file occupies the log directory").unwrap();
    let log_failure = initialize_logging(&logs).expect_err("log setup should fail");
    fs::write(&config, "source_dir = [secret-value").unwrap();
    let config_failure = load_config(&config).expect_err("config should fail");

    for (notice, logging, expected) in [
        (unavailable, false, "APPDATA"),
        (log_failure, false, logs.to_str().unwrap()),
        (config_failure, true, config.to_str().unwrap()),
    ] {
        for mode in [TrayLaunch::Interactive, TrayLaunch::Autostart] {
            let mut output = Vec::new();
            let mut dialogs = Vec::new();
            let status = report_startup(
                mode,
                &notice,
                logging,
                |kind, message| {
                    dialogs.push((kind, message.to_owned()));
                },
                &mut output,
            );
            assert_eq!(status, 1);
            if mode == TrayLaunch::Interactive {
                assert_eq!(dialogs.len(), 1);
                assert_eq!(dialogs[0].0, NoticeKind::Error);
                assert!(dialogs[0].1.contains(expected));
                assert!(!dialogs[0].1.contains("secret-value"));
            } else {
                assert!(dialogs.is_empty());
            }
            if logging {
                assert!(output.is_empty());
            } else {
                assert!(String::from_utf8(output).unwrap().contains(expected));
            }
        }
    }
}

#[test]
fn template_reports_full_path_and_never_overwrites_config() {
    let profile = tempfile::tempdir().unwrap();
    let path = profile.path().join("config.toml");
    assert!(load_config(&path).unwrap().is_none());
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("syncdir Configuration File")
    );
    fs::write(&path, "source_dir = [invalid").unwrap();
    assert!(load_config(&path).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "source_dir = [invalid");

    let notice = StartupNotice::template_created(&path);
    for mode in [TrayLaunch::Interactive, TrayLaunch::Autostart] {
        let mut dialogs = Vec::new();
        let mut stderr = Vec::new();
        assert_eq!(
            report_startup(
                mode,
                &notice,
                true,
                |kind, message| {
                    dialogs.push((kind, message.to_owned()));
                },
                &mut stderr
            ),
            0
        );
        assert!(stderr.is_empty());
        if mode == TrayLaunch::Interactive {
            assert_eq!(dialogs.len(), 1);
            assert_eq!(dialogs[0].0, NoticeKind::Info);
            assert!(dialogs[0].1.contains(path.to_str().unwrap()));
            assert!(dialogs[0].1.contains("edit"));
            assert!(dialogs[0].1.contains("start syncdir again"));
        } else {
            assert!(dialogs.is_empty());
        }
    }
}

#[test]
fn restart_releases_guard_and_requests_one_direct_child() {
    struct Guard<'a>(&'a Cell<bool>);
    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            self.0.set(false);
        }
    }

    let executable = Path::new(r"C:\Données de test\syncdir.exe");
    for failure in [None, Some("lookup"), Some("spawn")] {
        let held = Cell::new(true);
        let launches = Cell::new(0);
        let result = restart(
            Guard(&held),
            || {
                assert!(!held.get());
                if failure == Some("lookup") {
                    Err(io::ErrorKind::NotFound.into())
                } else {
                    Ok(executable.to_path_buf())
                }
            },
            |command| {
                assert!(!held.get());
                assert_eq!(command.get_program(), OsStr::new(executable));
                assert_eq!(command.get_args().len(), 0);
                launches.set(launches.get() + 1);
                if failure == Some("spawn") {
                    Err(io::ErrorKind::PermissionDenied.into())
                } else {
                    Ok(())
                }
            },
        );
        assert!(!held.get());
        assert_eq!(launches.get(), u8::from(failure != Some("lookup")));
        if let Some(failure) = failure {
            let mut dialogs = Vec::new();
            assert_eq!(
                report_startup(
                    TrayLaunch::Interactive,
                    &result.unwrap_err(),
                    true,
                    |_, message| {
                        dialogs.push(message.to_owned());
                    },
                    &mut io::sink()
                ),
                1
            );
            assert_eq!(dialogs.len(), 1);
            assert!(dialogs[0].contains("start syncdir manually"), "{failure}");
        } else {
            assert!(result.is_ok());
        }
    }
}

#[test]
fn cli_console_attachment_preserves_individual_redirects() {
    for before in [
        [Some(10), None],
        [None, Some(20)],
        [Some(10), Some(20)],
        [None, None],
    ] {
        let mut after = before;
        let actual = RefCell::new(before);
        let attempts = Cell::new(0);
        let idx = |stream| usize::from(stream == OutputStream::Stderr);
        if before.contains(&None) {
            for (slot, console) in after.iter_mut().zip([30, 40]) {
                if slot.is_none() {
                    *slot = Some(console);
                }
            }
        }
        preserve_cli_streams(
            |stream| actual.borrow()[idx(stream)],
            || {
                attempts.set(attempts.get() + 1);
                *actual.borrow_mut() = [Some(30), Some(40)];
                ConsoleAttachment::Attached
            },
            || panic!("attachment already filled both console handles"),
            |stream, handle| actual.borrow_mut()[idx(stream)] = Some(handle),
        );
        assert_eq!(*actual.borrow(), after);
        assert_eq!(attempts.get(), u8::from(before.contains(&None)));
    }
}

#[test]
fn cli_without_parent_console_leaves_available_output_usable() {
    for before in [[None, None], [Some(10), None], [None, Some(20)]] {
        let actual = RefCell::new(before);
        let attempts = Cell::new(0);
        let idx = |stream| usize::from(stream == OutputStream::Stderr);
        preserve_cli_streams(
            |stream| actual.borrow()[idx(stream)],
            || {
                attempts.set(attempts.get() + 1);
                ConsoleAttachment::Unavailable
            },
            || panic!("no console is available to open"),
            |stream, handle| actual.borrow_mut()[idx(stream)] = Some(handle),
        );
        assert_eq!(*actual.borrow(), before);
        assert_eq!(attempts.get(), 1);
    }
}

#[test]
fn cli_already_attached_fills_only_missing_streams() {
    for (before, recovered) in [
        ([Some(10), None], [Some(10), Some(30)]),
        ([None, Some(20)], [Some(30), Some(20)]),
        ([None, None], [Some(30), Some(30)]),
    ] {
        let actual = RefCell::new(before);
        let opens = Cell::new(0);
        let idx = |stream| usize::from(stream == OutputStream::Stderr);
        preserve_cli_streams(
            |stream| actual.borrow()[idx(stream)],
            || ConsoleAttachment::AlreadyAttached,
            || {
                opens.set(opens.get() + 1);
                Some(30)
            },
            |stream, handle| actual.borrow_mut()[idx(stream)] = Some(handle),
        );
        assert_eq!(*actual.borrow(), recovered);
        assert_eq!(opens.get(), 1);
    }
}

#[test]
fn backup_only_profile_does_not_require_a_mirror() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("config.toml");
    fs::write(
        &path,
        r#"
[[backups]]
id="project"
name="Controller"
source_dir='C:\ABB\Project'
destination_dir='C:\Backup'
[backups.schedule]
frequency="daily"
time="21:00"
"#,
    )
    .unwrap();
    assert!(matches!(load_config(&path), Ok(Some(_))));
}

#[test]
fn concurrent_first_launch_installs_exactly_one_complete_template() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("config.toml");
    let ready = std::sync::Barrier::new(8);
    let creators = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    ready.wait();
                    matches!(load_config(&path), Ok(None))
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| usize::from(t.join().unwrap()))
            .sum::<usize>()
    });
    assert_eq!(creators, 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), DEFAULT_CONFIG);
    assert!(load_config(&path).unwrap().is_some());
    assert!(DEFAULT_CONFIG.contains(r"C:\Exports\Controller"));
}
