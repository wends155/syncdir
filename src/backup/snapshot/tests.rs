use super::*;
use std::io::Write;

#[path = "inventory_tests.rs"]
mod inventory;
#[path = "storage_tests.rs"]
mod storage;

fn run(
    spec: &Spec<'_>,
    owner: &str,
    operation: &str,
    force: bool,
) -> Result<(PathBuf, bool, String), String> {
    execute_snapshot(
        spec,
        owner,
        operation,
        force,
        &AtomicBool::new(false),
        &mut |_| Ok(()),
    )
}

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("Project");
    let destination = root.path().join("Backup");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&destination).unwrap();
    fs::create_dir(root.path().join("state")).unwrap();
    (root, source, destination)
}

fn spec<'a>(source: &'a Path, destination: &'a Path) -> Spec<'a> {
    Spec {
        job_id: "project",
        job_name: "Engineering project",
        source,
        destination,
        pattern: "2026/December/Project",
        skip_unchanged: true,
        generation: "generation",
        due: None,
        state: Some(source.parent().unwrap().join("state")),
    }
}

#[test]
fn full_inventory_deduplication_force_and_healing() {
    let (_root, source, destination) = fixture();
    fs::create_dir(source.join("Empty")).unwrap();
    fs::write(source.join("project.bin"), b"abc").unwrap();
    fs::write(source.join("zero"), b"").unwrap();
    let spec = spec(&source, &destination);

    let (first, created, _) = run(&spec, "owner", "first", false).unwrap();
    assert!(created);
    assert_eq!(fs::read(first.join("project.bin")).unwrap(), b"abc");
    assert!(first.join("Empty").is_dir());
    assert_eq!(fs::metadata(first.join("zero")).unwrap().len(), 0);
    let metadata =
        fs::read_to_string(destination.join(".syncdir/manifests/project/first.json")).unwrap();
    assert!(metadata.contains("2026/December/Project"));
    assert!(metadata.contains("committed"));

    let (same, created, _) = run(&spec, "owner", "same", false).unwrap();
    assert_eq!(same, first);
    assert!(!created);

    let (repeat, created, _) = run(&spec, "owner", "forced", true).unwrap();
    assert!(repeat.ends_with("Project_02"));
    assert!(created);
    fs::write(repeat.join("project.bin"), b"xyz").unwrap();
    let (healed, created, warning) = run(&spec, "owner", "healed", false).unwrap();
    assert!(healed.ends_with("Project_03"));
    assert!(created);
    assert!(warning.contains("corrupt"));
    assert_eq!(fs::read(first.join("project.bin")).unwrap(), b"abc");
    assert_eq!(fs::read(repeat.join("project.bin")).unwrap(), b"xyz");

    // A committed operation can be recovered without the original source.
    fs::remove_file(source.join("project.bin")).unwrap();
    let (recovered, created, _) = run(&spec, "owner", "healed", true).unwrap();
    assert_eq!(healed, recovered);
    assert!(created);
}

#[test]
fn empty_source_and_foreign_owner_preserve_existing_data() {
    let (_root, source, destination) = fixture();
    let spec = spec(&source, &destination);
    fs::create_dir(source.join("Empty")).unwrap();
    assert!(
        run(&spec, "owner", "empty", false)
            .unwrap_err()
            .contains("no regular files")
    );
    fs::write(source.join("project.bin"), b"abc").unwrap();
    let (first, _, _) = run(&spec, "owner", "first", false).unwrap();
    assert!(
        run(&spec, "other-owner", "foreign", true)
            .unwrap_err()
            .contains("owner")
    );
    assert_eq!(fs::read(first.join("project.bin")).unwrap(), b"abc");
}

#[test]
fn foreign_paths_and_nested_publication_are_not_modified() {
    let (_root, source, destination) = fixture();
    fs::write(source.join("project.bin"), b"abc").unwrap();
    fs::create_dir(destination.join("foreign")).unwrap();
    fs::write(destination.join("foreign/sentinel"), b"keep").unwrap();
    let mut spec = spec(&source, &destination);
    spec.pattern = "foreign/inside";
    assert!(run(&spec, "owner", "foreign-path", true).is_err());
    assert!(!destination.join("foreign/inside").exists());
    assert_eq!(
        fs::read(destination.join("foreign/sentinel")).unwrap(),
        b"keep"
    );

    spec.pattern = "2026/December/Project";
    let (first, _, _) = run(&spec, "owner", "first", false).unwrap();
    spec.pattern = "2026/December/Project/tree";
    assert!(run(&spec, "owner", "nested", true).is_err());
    assert!(!first.join("tree").exists());
}

#[test]
fn cancellation_and_source_mutation_never_publish() {
    let (_root, source, destination) = fixture();
    fs::write(source.join("project.bin"), vec![3u8; 200_000]).unwrap();
    let spec = spec(&source, &destination);
    let cancel = AtomicBool::new(true);
    assert!(execute_snapshot(&spec, "owner", "cancel", false, &cancel, &mut |_| Ok(())).is_err());

    let cancel = AtomicBool::new(false);
    let mut reads = 0;
    let result = execute_snapshot(&spec, "owner", "changed", false, &cancel, &mut |_| {
        reads += 1;
        if reads == 6 {
            fs::OpenOptions::new()
                .append(true)
                .open(source.join("project.bin"))
                .unwrap()
                .write_all(b"mutation")
                .unwrap();
        }
        Ok(())
    });
    assert!(result.is_err());
    assert!(!destination.join("2026/December/Project").exists());
}

#[test]
fn a_published_directory_recovers_exactly_once_after_lost_acknowledgement() {
    let (_root, source, destination) = fixture();
    fs::write(source.join("project.bin"), b"abc").unwrap();
    let spec = spec(&source, &destination);
    STOP_AFTER_RENAME.with(|stop| stop.set(true));
    let error = run(&spec, "owner", "interrupted", true).unwrap_err();
    assert!(error.starts_with("uncertain:"));
    let final_path = destination.join("2026/December/Project");
    assert!(final_path.is_dir());
    assert!(
        !destination
            .join(".syncdir/manifests/project/interrupted.json")
            .exists()
    );
    // The final folder already exists. Recovery must not capture newer bytes.
    fs::write(source.join("project.bin"), b"new").unwrap();
    for _ in 0..2 {
        let (recovered, created, _) = run(&spec, "owner", "interrupted", true).unwrap();
        assert_eq!(recovered, final_path);
        assert!(created);
        assert_eq!(fs::read(recovered.join("project.bin")).unwrap(), b"abc");
    }
    assert_eq!(
        fs::read_dir(destination.join(".syncdir/manifests/project"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn lost_acknowledgement_and_damaged_remote_intent_cannot_publish_again() {
    for missing in [true, false] {
        let (_root, source, destination) = fixture();
        fs::write(source.join("project.bin"), b"original").unwrap();
        let spec = spec(&source, &destination);
        STOP_AFTER_RENAME.with(|stop| stop.set(true));
        assert!(
            run(&spec, "owner", "interrupted", true)
                .unwrap_err()
                .starts_with("uncertain:")
        );
        let pending = destination.join(".syncdir/pending/project/interrupted/0000000001.json");
        let expected = if missing {
            fs::remove_file(&pending).unwrap();
            "destination intent is missing"
        } else {
            let mut record: Record = serde_json::from_slice(&fs::read(&pending).unwrap()).unwrap();
            record.final_path.push_str("_99");
            fs::write(pending, serde_json::to_vec(&record).unwrap()).unwrap();
            "destination intent conflicts"
        };
        fs::write(source.join("project.bin"), b"new source").unwrap();
        for _ in 0..2 {
            let error = run(&spec, "owner", "interrupted", true).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        assert_eq!(
            fs::read(destination.join("2026/December/Project/project.bin")).unwrap(),
            b"original"
        );
        assert!(!destination.join("2026/December/Project_02").exists());
        assert!(
            !destination
                .join(".syncdir/manifests/project/interrupted.json")
                .exists()
        );
    }
}

#[test]
fn direct_receipt_lookup_does_not_authorize_republication_when_listing_is_stale() {
    for hidden in [
        "project",
        "project/interrupted",
        "project/interrupted/0000000001.json",
    ] {
        let (_root, source, destination) = fixture();
        fs::write(source.join("project.bin"), b"original").unwrap();
        let spec = spec(&source, &destination);
        STOP_AFTER_RENAME.with(|stop| stop.set(true));
        assert!(
            run(&spec, "owner", "interrupted", true)
                .unwrap_err()
                .starts_with("uncertain:")
        );
        let pending = destination.join(".syncdir/pending");
        let receipt = pending.join("project/interrupted/0000000001.json");
        let prepared: Record = read_record(&receipt).unwrap();
        let final_path = destination.join(&prepared.final_path);
        fs::write(source.join("project.bin"), b"changed after rename").unwrap();

        OMIT_DIRECTORY_ENTRY.with(|omit| omit.replace(Some(pending.join(hidden))));
        let result = run(&spec, "owner", "interrupted", true);
        OMIT_DIRECTORY_ENTRY.with(|omit| omit.replace(None));
        let error = result.unwrap_err();
        assert!(error.starts_with("uncertain:"), "{error}");
        assert!(!destination.join("2026/December/Project_02").exists());
        assert!(
            !destination
                .join(".syncdir/manifests/project/interrupted.json")
                .exists()
        );

        let (recovered, _, _) = run(&spec, "owner", "interrupted", true).unwrap();
        assert_eq!(recovered, final_path);
        assert_eq!(
            fs::read(recovered.join("project.bin")).unwrap(),
            b"original"
        );
    }
}

#[test]
fn matching_pending_intent_with_its_directory_still_staged_allows_retry() {
    let (_root, source, destination) = fixture();
    fs::write(source.join("project.bin"), b"initial").unwrap();
    let spec = spec(&source, &destination);
    STOP_AFTER_RENAME.with(|stop| stop.set(true));
    assert!(run(&spec, "owner", "interrupted", true).is_err());
    let pending = destination.join(".syncdir/pending/project/interrupted/0000000001.json");
    let prepared: Record = read_record(&pending).unwrap();
    let final_path = destination.join(&prepared.final_path);
    let stage = destination
        .join(".syncdir/staging/interrupted")
        .join(&prepared.attempt_id);
    // Return the fixture's directory to its pre-rename state, retaining its
    // identity and the two receipts that authorize this path.
    fs::rename(&final_path, stage).unwrap();
    fs::write(source.join("project.bin"), b"changed while parked").unwrap();

    let (published, created, _) = run(&spec, "owner", "interrupted", true).unwrap();
    assert!(created);
    assert_eq!(published, final_path);
    assert_eq!(
        fs::read(published.join("project.bin")).unwrap(),
        b"changed while parked"
    );
}

#[test]
fn latest_snapshot_uses_commit_order_when_wall_clock_moved_backward() {
    let (_root, source, destination) = fixture();
    fs::write(source.join("project.bin"), b"first contents").unwrap();
    let spec = spec(&source, &destination);
    run(&spec, "owner", "first", false).unwrap();
    fs::write(source.join("project.bin"), b"second contents").unwrap();
    let (second, _, _) = run(&spec, "owner", "second", false).unwrap();

    let path = destination.join(".syncdir/manifests/project/second.json");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["completed"] = serde_json::Value::String("2000-01-01T00:00:00.000000000Z".to_owned());
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();

    let (latest, created, _) = run(&spec, "owner", "unchanged", false).unwrap();
    assert_eq!(latest, second);
    assert!(!created);
}

#[test]
fn journaled_destination_identity_rejects_an_empty_remapped_root() {
    let (root, source, destination) = fixture();
    let expected =
        serde_json::to_string(&paths::directory(&destination).unwrap().identity).unwrap();
    let other = root.path().join("Other destination");
    fs::create_dir(&other).unwrap();
    fs::write(source.join("project.bin"), b"abc").unwrap();
    let spec = spec(&source, &other);
    let result = super::run(
        &spec,
        Request {
            owner: "owner",
            operation: "operation",
            attempt: "attempt",
            destination_id: Some(&expected),
            previous_publication: None,
            journaled_intent: None,
            mark_intent: &|_| Ok(()),
            force: false,
        },
        &AtomicBool::new(false),
        &mut |_| Ok(()),
        || Ok(()),
    );
    assert!(result.unwrap_err().contains("identity differs"));
    assert!(!other.join(".syncdir").exists());
}

#[test]
fn strict_names_reject_reserved_devices_and_escapes() {
    use chrono::TimeZone;

    let (_root, source, destination) = fixture();
    let mut spec = spec(&source, &destination);
    let at = chrono::Local.timestamp_opt(1_798_300_000, 0).unwrap();
    for pattern in [
        "../outside",
        "/absolute",
        "C:\\disk",
        "2026//December",
        "2026/COM¹.log",
        "Archive/x",
        ".syncdir/Y",
        "name./child",
        "trailing/space ",
        "hidden/{unknown}",
        "braces/{source_name",
    ] {
        spec.pattern = pattern;
        assert!(paths::expand(&spec, &at).is_err(), "accepted {pattern}");
    }
    spec.pattern = "{job_name}/{source_name}_{YYYY}";
    assert!(
        paths::expand(&spec, &at)
            .unwrap()
            .starts_with("Engineering project/Project_")
    );
}

#[test]
fn competing_request_yields_to_the_operation_that_lost_its_rename_ack() {
    let (_root, source, destination) = fixture();
    fs::write(source.join("project.bin"), b"abc").unwrap();
    let spec = spec(&source, &destination);
    STOP_AFTER_RENAME.with(|stop| stop.set(true));
    assert!(
        run(&spec, "owner", "original", true)
            .unwrap_err()
            .starts_with("uncertain:")
    );
    // Only the original request can finish the intent. Flagging both as
    // uncertain would make each scheduler entry wait for the other forever.
    assert!(
        run(&spec, "owner", "competitor", true)
            .unwrap_err()
            .starts_with("waiting:")
    );
    let first = run(&spec, "owner", "original", true).unwrap().0;
    let second = run(&spec, "owner", "competitor", true).unwrap().0;
    assert_ne!(first, second);
    let sidecars = destination.join(".syncdir/manifests/project");
    let committed: Record = read_record(&sidecars.join("competitor.json")).unwrap();
    assert_eq!(destination.join(committed.final_path), second);
    fs::write(sidecars.join("competitor.json"), b"{").unwrap();
    assert!(run(&spec, "owner", "next", true).is_err());
    for folder in [first, second] {
        assert_eq!(fs::read(folder.join("project.bin")).unwrap(), b"abc");
    }
}

#[test]
#[ignore = "separate Windows CI storage probe, needs over 2 GiB of scratch space"]
fn snapshot_storage_probe() {
    for (files, bytes) in [(1000, 100_000u64), (1, 1_000_000_000)] {
        let (_root, source, destination) = fixture();
        let block = [0x5au8; 65536];
        for i in 0..files {
            let mut file = File::create(source.join(format!("part-{i}.bin"))).unwrap();
            let mut remaining = bytes;
            while remaining > 0 {
                let n = remaining.min(block.len() as u64) as usize;
                file.write_all(&block[..n]).unwrap();
                remaining -= n as u64;
            }
        }
        let start = std::time::Instant::now();
        let mut transferred = 0u64;
        let (_, created, _) = execute_snapshot(
            &spec(&source, &destination),
            "test",
            "probe",
            false,
            &AtomicBool::new(false),
            &mut |n| {
                transferred += n as u64;
                Ok(())
            },
        )
        .unwrap();
        assert!(created);
        assert!(transferred >= bytes * files * 3);
        println!(
            "Storage probe files={files} bytes={} payload_io={transferred} elapsed_ms={}",
            files * bytes,
            start.elapsed().as_millis()
        );
    }
}

#[test]
fn disappearing_commit_cannot_make_an_older_snapshot_look_current() {
    for damage in ["ordinal", "receipt", "manifest", "both", "tree"] {
        let (_root, source, destination) = fixture();
        let spec = spec(&source, &destination);
        let payload = source.join("export");
        fs::write(&payload, b"A").unwrap();
        let a = run(&spec, "owner", "first", false).unwrap().0;
        fs::write(&payload, b"B").unwrap();
        let b = run(&spec, "owner", "second", false).unwrap().0;
        fs::write(&payload, b"A").unwrap();
        match damage {
            "tree" => fs::rename(destination.join(".syncdir"), destination.join("parked")).unwrap(),
            "ordinal" => {
                let path = destination.join(".syncdir/manifests/project/first.json");
                let mut first: Record = read_record(&path).unwrap();
                first.ordinal = 3;
                fs::write(path, serde_json::to_vec(&first).unwrap()).unwrap();
            }
            "receipt" => fs::remove_dir_all(
                spec.state
                    .as_ref()
                    .unwrap()
                    .join("backup-intents/project/second"),
            )
            .unwrap(),
            _ => {
                fs::remove_file(destination.join(".syncdir/manifests/project/second.json"))
                    .unwrap();
                if damage == "both" {
                    fs::remove_dir_all(destination.join(".syncdir/pending/project/second"))
                        .unwrap();
                }
            }
        }
        for attempt in ["one", "two"] {
            let result = super::run(
                &spec,
                Request {
                    owner: "owner",
                    operation: "third",
                    attempt,
                    previous_publication: Some("second"),
                    journaled_intent: None,
                    mark_intent: &|_| Ok(()),
                    destination_id: None,
                    force: false,
                },
                &AtomicBool::new(false),
                &mut |_| Ok(()),
                || Ok(()),
            );
            assert!(
                matches!(result, Err(ref error) if error.starts_with("blocked:")),
                "{result:?}"
            );
        }
        if damage == "tree" {
            assert!(!destination.join(".syncdir").exists());
        }
        assert_eq!(fs::read(a.join("export")).unwrap(), b"A");
        assert_eq!(fs::read(b.join("export")).unwrap(), b"B");
    }
}

#[test]
fn interrupted_receipt_retry_can_reconcile_the_prior_staged_intent() {
    use super::test_hooks::{Event, with_hook};
    let (_root, source, destination) = fixture();
    fs::write(source.join("export"), b"export").unwrap();
    let spec = spec(&source, &destination);
    for fail_local in [false, true] {
        let local = spec.state.clone().unwrap();
        let error = with_hook(
            move |event| match event {
                Event::Publish(_) if !fail_local => Err(io::ErrorKind::PermissionDenied.into()),
                Event::MetadataPersist(path) if fail_local && path.starts_with(&local) => {
                    Err(io::ErrorKind::StorageFull.into())
                }
                _ => Ok(()),
            },
            || run(&spec, "owner", "interrupted", true),
        )
        .unwrap_err();
        assert!(!error.is_empty());
    }
    let first = run(&spec, "owner", "interrupted", true).unwrap().0;
    let second = run(&spec, "owner", "interrupted", true).unwrap().0;
    assert_eq!(first, second);
    assert_eq!(fs::read(first.join("export")).unwrap(), b"export");
    assert_eq!(
        Store::open(&destination, None)
            .unwrap()
            .catalog()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn attempt_metrics_separate_payload_reads_and_writes_and_reset_on_failure() {
    let (_root, source, destination) = fixture();
    let spec = spec(&source, &destination);
    fs::write(source.join("sensitive-name"), b"abc").unwrap();
    let (result, created) = measure(|| run(&spec, "owner", "first", false));
    assert!(result.unwrap().1);
    assert_eq!((created.read_bytes, created.written_bytes), (15, 3));
    let (result, unchanged) = measure(|| run(&spec, "owner", "second", false));
    assert!(!result.unwrap().1);
    assert_eq!((unchanged.read_bytes, unchanged.written_bytes), (12, 0));
    let (result, cancelled) = measure(|| {
        execute_snapshot(
            &spec,
            "owner",
            "third",
            false,
            &AtomicBool::new(true),
            &mut |_| Ok(()),
        )
    });
    assert!(result.is_err());
    assert_eq!((cancelled.read_bytes, cancelled.written_bytes), (0, 0));
    let (result, failed) = measure(|| {
        execute_snapshot(
            &spec,
            "owner",
            "fourth",
            false,
            &AtomicBool::new(false),
            &mut |_| Err("interrupted".into()),
        )
    });
    assert!(result.is_err());
    assert_eq!((failed.read_bytes, failed.written_bytes), (3, 0));
}
