//! Test-binary endpoint for scripts/test-windows-smb.ps1. The control
//! directory stays local while PowerShell removes only its temporary share.
use super::*;
use std::time::{Duration, Instant};

#[test]
#[ignore = "requires an isolated loopback share created by test-windows-smb.ps1"]
fn loopback_publication() {
    let control = std::env::current_dir().unwrap();
    let share = fs::read_to_string(control.join("share")).unwrap();
    assert!(share.starts_with("syncdir-"));
    Uuid::parse_str(share.trim_start_matches("syncdir-")).unwrap();
    let destination = PathBuf::from(format!(r"\\localhost\{share}\Snapshots"));
    let source = control.join("Export");
    let mode = std::env::var("SYNCDIR_SMB_MODE").unwrap();
    let operation = std::env::var("SYNCDIR_SMB_OPERATION").unwrap();
    Uuid::parse_str(&operation).unwrap();
    let done = || fs::write(control.join(format!("{mode}.ok")), &operation).unwrap();
    let spec = Spec {
        job_id: "loopback",
        job_name: "SMB fixture",
        source: &source,
        destination: &destination,
        pattern: "Project",
        skip_unchanged: true,
        generation: "fixed",
        due: None,
        state: Some(control.join("state")),
    };
    let guard = &control.join("Backing/Snapshots");
    if mode == "ownership" {
        let store = Store::open(&destination, None).unwrap();
        assert!(
            store
                .claim("loopback", "second-owner")
                .unwrap_err()
                .contains("different owner")
        );
        store.claim("loopback", "runner").unwrap();
        done();
        return;
    }
    if mode == "aliases" {
        let from = destination.join("staged");
        let to = destination.join("occupied");
        for (folder, contents) in [(&from, "staged"), (&to, "foreign")] {
            fs::create_dir(folder).unwrap();
            fs::write(folder.join("file"), contents).unwrap();
        }
        paths::rename_exclusive(&from, &to).unwrap_err();
        assert_eq!(fs::read(from.join("file")).unwrap(), b"staged");
        assert_eq!(fs::read(to.join("file")).unwrap(), b"foreign");
        for path in [
            guard.clone(),
            guard.join("child"),
            control.join("Backing"),
            control.clone(),
        ] {
            assert!(
                super::super::overlaps(&destination, &path, &crate::net::Win32NetworkResolver),
                "missed alias {}",
                path.display()
            );
        }
        assert!(!super::super::overlaps(
            &destination,
            &source,
            &crate::net::Win32NetworkResolver
        ));
        done();
        return;
    }
    if mode == "busy" {
        let error = Store::open(&destination, None)
            .err()
            .expect("second process acquired the root");
        assert!(error.contains("destination lock"), "{error}");
        done();
        return;
    }
    let before = paths::directory(&destination).unwrap().identity;
    let identity_file = control.join("identity");
    if identity_file.exists() {
        assert_eq!(before, read_record::<Identity>(&identity_file).unwrap());
    } else {
        write_record(&identity_file, &before).unwrap();
    }
    let pause = mode.clone();
    let barrier = control.clone();
    let start = Instant::now();
    let mut bytes = 0u64;
    let result = test_hooks::with_hook(
        move |event| {
            use test_hooks::Event;
            if matches!(
                (pause.as_str(), event),
                ("write", Event::StageWrite)
                    | ("receipt", Event::Publish(_))
                    | ("rename", Event::Published(_))
            ) && !barrier.join("reached").exists()
            {
                fs::write(barrier.join("reached"), &pause)?;
                let wait = Instant::now();
                while !barrier.join("release").exists() {
                    assert!(
                        wait.elapsed() < Duration::from_secs(90),
                        "SMB fixture barrier timeout"
                    );
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            Ok(())
        },
        || {
            execute_snapshot(
                &spec,
                "runner",
                &operation,
                true,
                &AtomicBool::new(false),
                &mut |n| {
                    bytes += n as u64;
                    Ok(())
                },
            )
        },
    );
    println!(
        "SMB operation={operation} mode={mode} payload={bytes} elapsed_ms={}",
        start.elapsed().as_millis()
    );
    if mode == "resume" {
        let (path, created, _) = result.unwrap();
        assert!(created);
        assert_eq!(
            fs::read(path.join("payload.bin")).unwrap(),
            fs::read(source.join("payload.bin")).unwrap()
        );
        let store = Store::open(&destination, None).unwrap();
        let catalog = store.catalog().unwrap();
        assert_eq!(
            catalog
                .iter()
                .filter(|r| r.operation_id == operation)
                .count(),
            1
        );
        assert!(
            path.ends_with(
                &catalog
                    .iter()
                    .find(|r| r.operation_id == operation)
                    .unwrap()
                    .final_path
            )
        );
    } else {
        let error =
            result.expect_err("publication succeeded despite a requested share interruption");
        println!("SMB interrupted at {mode}: {error}");
        assert!(control.join("reached").is_file());
    }
    done();
}
