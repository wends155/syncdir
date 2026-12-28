use super::*;
use crate::backup::snapshot::test_hooks::{Event, with_hook};

#[cfg(unix)]
#[test]
fn remapped_destination_is_rejected_before_metadata_initialization() {
    let (root, source, destination) = fixture();
    let parked = root.path().join("parked");
    fs::write(source.join("project.bin"), b"source").unwrap();
    fs::write(destination.join("sentinel"), b"original").unwrap();
    let remapped = destination.clone();
    let displaced = parked.clone();
    let error = with_hook(
        move |event| {
            if matches!(event, Event::StoreStartup) {
                fs::rename(&remapped, &displaced).unwrap();
                fs::create_dir(&remapped).unwrap();
                fs::write(remapped.join("sentinel"), b"replacement").unwrap();
            }
            Ok(())
        },
        || run(&spec(&source, &destination), "owner", "remap", false),
    )
    .unwrap_err();
    assert!(error.contains("destination was remapped"), "{error}");
    assert!(!destination.join(".syncdir").exists());
    assert!(!parked.join(".syncdir").exists());
    assert_eq!(fs::read(source.join("project.bin")).unwrap(), b"source");
    assert_eq!(
        fs::read(destination.join("sentinel")).unwrap(),
        b"replacement"
    );
    assert_eq!(fs::read(parked.join("sentinel")).unwrap(), b"original");
}

#[cfg(unix)]
#[test]
fn swapped_grouping_directory_cannot_receive_a_verified_snapshot() {
    let (root, source, destination) = fixture();
    fs::write(source.join("project.bin"), b"source").unwrap();
    let original = destination.join("2026/December");
    let parked = root.path().join("parked");
    let displaced = parked.clone();
    let outcome = with_hook(
        move |event| {
            if let Event::Publish(path) = event {
                let parent = path.parent().unwrap();
                fs::rename(parent, &displaced).unwrap();
                fs::create_dir(parent).unwrap();
                fs::write(parent.join("sentinel"), b"replacement").unwrap();
            }
            Ok(())
        },
        || run(&spec(&source, &destination), "owner", "swap", false),
    );
    let error = outcome.unwrap_err();
    assert!(
        error.contains("publication parent identity changed"),
        "{error}"
    );
    assert_eq!(
        read_dir_paths(&original).unwrap(),
        [original.join("sentinel")]
    );
    assert!(read_dir_paths(&parked).unwrap().is_empty());
    assert_eq!(fs::read(original.join("sentinel")).unwrap(), b"replacement");
    assert_eq!(fs::read(source.join("project.bin")).unwrap(), b"source");
    let record: Record =
        read_record(&destination.join(".syncdir/pending/project/swap/0000000001.json")).unwrap();
    let staged = destination
        .join(".syncdir/staging/swap")
        .join(record.attempt_id);
    assert_eq!(fs::read(staged.join("project.bin")).unwrap(), b"source");
    assert!(
        !destination
            .join(".syncdir/manifests/project/swap.json")
            .exists()
    );
}

#[test]
fn inaccessible_ancestor_fences_all_destination_writes() {
    let (root, source, _) = fixture();
    fs::write(source.join("project.bin"), b"source").unwrap();
    let ancestor = root.path().join("protected");
    let destination = ancestor.join("Backup");
    fs::create_dir_all(&destination).unwrap();
    fs::write(destination.join("sentinel"), b"keep").unwrap();
    let error = with_hook(
        move |event| {
            if matches!(event, Event::DirectoryOpen(path) if path == ancestor) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "ancestor denied",
                ));
            }
            Ok(())
        },
        || run(&spec(&source, &destination), "owner", "denied", false),
    )
    .unwrap_err();
    assert!(
        error.contains("open backup destination: ancestor denied"),
        "{error}"
    );
    assert_eq!(
        read_dir_paths(&destination).unwrap(),
        [destination.join("sentinel")]
    );
    assert_eq!(fs::read(destination.join("sentinel")).unwrap(), b"keep");
    assert_eq!(fs::read(source.join("project.bin")).unwrap(), b"source");
}

#[test]
fn latest_access_lost_during_unchanged_check_cannot_report_success() {
    let (_root, source, destination) = fixture();
    let spec = spec(&source, &destination);
    fs::write(source.join("project.bin"), b"original").unwrap();
    let (latest, created, _) = run(&spec, "owner", "baseline", false).unwrap();
    assert!(created);
    let record = destination.join(".syncdir/manifests/project/baseline.json");
    let baseline = fs::read(&record).unwrap();
    let denied_path = latest.clone();
    let source_path = source.clone();
    let mut source_scans = 0;
    let error = with_hook(
        move |event| {
            if matches!(event, Event::InventoryDirectory(path) if path == source_path) {
                source_scans += 1;
            }
            if matches!(event, Event::DirectoryOpen(path) if path == denied_path)
                && source_scans == 2
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "latest access denied",
                ));
            }
            Ok(())
        },
        || run(&spec, "owner", "check", false),
    )
    .unwrap_err();
    assert!(error.contains("latest access denied"), "{error}");
    assert!(!destination.join(".syncdir/pending/project/check").exists());
    assert_eq!(fs::read(&record).unwrap(), baseline);
    for operation in ["check", "next-check"] {
        let (path, created, warning) = run(&spec, "owner", operation, false).unwrap();
        assert_eq!(path, latest);
        assert!(!created && warning.is_empty());
    }
    assert_eq!(read_dir_paths(record.parent().unwrap()).unwrap(), [record]);
    assert_eq!(fs::read(latest.join("project.bin")).unwrap(), b"original");
    assert!(!latest.with_file_name("Project_02").exists());
}

#[test]
fn simultaneous_writers_keep_one_owner_and_publish_distinct_folders() {
    use std::sync::mpsc::sync_channel;
    use std::time::Duration;

    let (root, source, destination) = fixture();
    let first = spec(&source, &destination);
    fs::write(source.join("project.bin"), b"first").unwrap();
    let other_source = root.path().join("Second");
    fs::create_dir(&other_source).unwrap();
    fs::write(other_source.join("project.bin"), b"second").unwrap();
    let mut second = spec(&other_source, &destination);
    second.job_id = "second";
    let (waiting, reached_publish) = sync_channel(0);
    let (resume, can_publish) = sync_channel(0);

    let (winner, contender, same_job) = std::thread::scope(|scope| {
        let first = &first;
        let writer = scope.spawn(move || {
            with_hook(
                move |event| {
                    if matches!(event, Event::Publish(_)) {
                        waiting.send(()).unwrap();
                        can_publish.recv_timeout(Duration::from_secs(20)).unwrap();
                    }
                    Ok(())
                },
                || run(first, "owner", "first", false),
            )
        });
        reached_publish
            .recv_timeout(Duration::from_secs(20))
            .unwrap();
        let contender = run(&second, "second-owner", "second", false);
        let same_job = run(first, "foreign-owner", "foreign", false);
        resume.send(()).unwrap();
        (writer.join().unwrap().unwrap().0, contender, same_job)
    });
    for error in [contender.unwrap_err(), same_job.unwrap_err()] {
        assert!(error.contains("acquire destination lock"), "{error}");
    }
    let rejected = run(&first, "foreign-owner", "foreign", false).unwrap_err();
    assert!(rejected.contains("different owner"), "{rejected}");
    let (runner_up, created, _) = run(&second, "second-owner", "second", false).unwrap();
    assert!(created);
    assert_eq!(runner_up, winner.with_file_name("Project_02"));
    for _ in 0..2 {
        for (spec, owner, operation, path, bytes) in [
            (&first, "owner", "first", &winner, b"first".as_slice()),
            (
                &second,
                "second-owner",
                "second",
                &runner_up,
                b"second".as_slice(),
            ),
        ] {
            assert_eq!(&run(spec, owner, operation, false).unwrap().0, path);
            assert_eq!(read_dir_paths(path).unwrap(), [path.join("project.bin")]);
            assert_eq!(fs::read(path.join("project.bin")).unwrap(), bytes);
            assert_eq!(fs::read(spec.source.join("project.bin")).unwrap(), bytes);
            let metadata = destination.join(".syncdir");
            let claim: Owner =
                read_record(&metadata.join("jobs").join(format!("{}.json", spec.job_id))).unwrap();
            assert_eq!(claim.owner, owner);
            let receipt = metadata.join("manifests").join(spec.job_id);
            assert_eq!(
                read_dir_paths(&receipt).unwrap(),
                [receipt.join(format!("{operation}.json"))]
            );
        }
    }
    assert!(!winner.with_file_name("Project_03").exists());
}

#[derive(Clone, Copy, Debug)]
enum Failure {
    StageWrite,
    StageFlush,
    PendingFlush,
    PendingPersist,
    LocalPersist,
    Rename,
    RenameAcknowledgement,
    CommittedPersist,
}

#[test]
fn storage_failures_preserve_evidence_and_restart_at_most_once() {
    for failure in [
        Failure::StageWrite,
        Failure::StageFlush,
        Failure::PendingFlush,
        Failure::PendingPersist,
        Failure::LocalPersist,
        Failure::Rename,
        Failure::RenameAcknowledgement,
        Failure::CommittedPersist,
    ] {
        for kind in [io::ErrorKind::StorageFull, io::ErrorKind::PermissionDenied] {
            check_storage_failure(failure, kind);
        }
    }
}

fn check_storage_failure(failure: Failure, kind: io::ErrorKind) {
    let (root, source, destination) = fixture();
    let spec = spec(&source, &destination);
    let payload = source.join("project.bin");
    fs::write(&payload, b"previous verified bytes").unwrap();
    let prior = run(&spec, "owner", "baseline", false).unwrap().0;
    let manifests = destination.join(".syncdir/manifests/project");
    let original_manifest = fs::read(manifests.join("baseline.json")).unwrap();
    let foreign = prior.with_file_name("Project_02");
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("sentinel"), b"foreign").unwrap();
    let expected = prior.with_file_name("Project_03");
    let initial = vec![17; 100_000];
    fs::write(&payload, &initial).unwrap();
    fs::create_dir(source.join("Empty")).unwrap();
    let stage_parent = destination.join(".syncdir/staging/fault");
    let pending = destination.join(".syncdir/pending/project/fault");
    let local = root.path().join("state/backup-intents/project/fault");
    for path in [&stage_parent, &pending, &local, &expected] {
        assert!(!path.exists());
    }
    let pending_file = pending.join(intent_file(1));
    let local_file = local.join(intent_file(1));
    let committed_file = manifests.join("fault.json");
    let (remote, receipt, committed, final_path) = (
        pending_file.clone(),
        local_file.clone(),
        committed_file.clone(),
        expected.clone(),
    );
    let mut writes = 0;
    let result = with_hook(
        move |event| {
            let matches = match (failure, event) {
                (Failure::StageWrite, Event::StageWrite) => {
                    writes += 1;
                    writes == 2
                }
                (Failure::StageFlush, Event::StageFlush(path)) => path.ends_with("project.bin"),
                (Failure::PendingFlush, Event::MetadataFlush(path))
                | (Failure::PendingPersist, Event::MetadataPersist(path)) => path == remote,
                (Failure::LocalPersist, Event::MetadataPersist(path)) => path == receipt,
                (Failure::CommittedPersist, Event::MetadataPersist(path)) => path == committed,
                (Failure::Rename, Event::Publish(path))
                | (Failure::RenameAcknowledgement, Event::Published(path)) => path == final_path,
                _ => false,
            };
            if matches {
                Err(io::Error::new(kind, "injected storage failure"))
            } else {
                Ok(())
            }
        },
        || run(&spec, "owner", "fault", false),
    );
    let error = result.unwrap_err();
    assert!(
        error.contains("injected storage failure"),
        "{failure:?} {kind:?}: {error}"
    );
    let may_have_renamed = matches!(
        failure,
        Failure::Rename | Failure::RenameAcknowledgement | Failure::CommittedPersist
    );
    assert_eq!(error.starts_with("uncertain:"), may_have_renamed);
    let renamed = matches!(
        failure,
        Failure::RenameAcknowledgement | Failure::CommittedPersist
    );
    assert_eq!(expected.exists(), renamed);
    let staged = read_dir_paths(&stage_parent).unwrap();
    assert_eq!(staged.len(), usize::from(!renamed));
    if let Some(stage) = staged.first() {
        let bytes = fs::read(stage.join("project.bin")).unwrap();
        if matches!(failure, Failure::StageWrite) {
            assert!(!bytes.is_empty() && bytes.len() < initial.len());
            assert_eq!(bytes, initial[..bytes.len()]);
        } else {
            assert_eq!(bytes, initial);
        }
    }
    assert_eq!(
        pending_file.is_file(),
        matches!(failure, Failure::LocalPersist) || may_have_renamed
    );
    assert_eq!(local_file.is_file(), may_have_renamed);
    assert!(!committed_file.exists());
    assert_eq!(fs::read(&payload).unwrap(), initial);
    let scratch = match failure {
        Failure::PendingFlush | Failure::PendingPersist => Some(pending),
        Failure::LocalPersist => Some(local),
        Failure::CommittedPersist => Some(manifests.clone()),
        _ => None,
    };
    if let Some(scratch) = scratch {
        assert!(
            read_dir_paths(&scratch)
                .unwrap()
                .iter()
                .any(|file| file.extension().is_some_and(|ext| ext == "tmp"))
        );
    }

    let pending_before = fs::read(&pending_file).ok();
    let local_before = fs::read(&local_file).ok();
    fs::write(&payload, b"new source after failure").unwrap();
    for _ in 0..2 {
        let (published, created, _) = run(&spec, "owner", "fault", false).unwrap();
        assert!(created);
        assert_eq!(published, expected);
        let record: Record = read_record(&committed_file).unwrap();
        let actual = Manifest::scan(&published, &AtomicBool::new(false), &mut |_| Ok(())).unwrap();
        assert!(record.manifest.matches(&actual));
        assert_eq!(record.operation_id, "fault");
        assert!(published.join("Empty").is_dir());
        let data: &[u8] = if renamed {
            &initial
        } else {
            b"new source after failure"
        };
        assert_eq!(fs::read(published.join("project.bin")).unwrap(), data);
        assert!(!prior.with_file_name("Project_04").exists());
        assert_eq!(
            read_dir_paths(&manifests)
                .unwrap()
                .iter()
                .filter(|file| file.extension().is_some_and(|ext| ext == "json"))
                .count(),
            2
        );
    }
    if let Some(before) = pending_before {
        assert_eq!(fs::read(pending_file).unwrap(), before);
    }
    if let Some(before) = local_before {
        assert_eq!(fs::read(local_file).unwrap(), before);
    }
    assert_eq!(
        fs::read(prior.join("project.bin")).unwrap(),
        b"previous verified bytes"
    );
    assert_eq!(
        fs::read(manifests.join("baseline.json")).unwrap(),
        original_manifest
    );
    assert_eq!(fs::read(foreign.join("sentinel")).unwrap(), b"foreign");
}

#[test]
fn lost_destination_lock_after_receipt_fences_rename() {
    let (root, source, destination) = fixture();
    fs::write(source.join("project.bin"), b"verify me").unwrap();
    let spec = spec(&source, &destination);
    let local = root
        .path()
        .join("state/backup-intents/project/interrupted/0000000001.json");
    let hook_local = local.clone();
    let error = with_hook(
        move |event| {
            if matches!(event, Event::LockValidation) && hook_local.is_file() {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected lost lock",
                ))
            } else {
                Ok(())
            }
        },
        || run(&spec, "owner", "interrupted", false),
    )
    .unwrap_err();
    assert!(error.starts_with("uncertain:"), "{error}");
    assert!(error.contains("injected lost lock"), "{error}");
    assert!(local.is_file());
    let pending = destination.join(".syncdir/pending/project/interrupted/0000000001.json");
    let receipt: Record = read_record(&pending).unwrap();
    let unpublished = destination.join(&receipt.final_path);
    assert!(!unpublished.exists());
    let staged = destination
        .join(".syncdir/staging/interrupted")
        .join(&receipt.attempt_id);
    assert_eq!(fs::read(staged.join("project.bin")).unwrap(), b"verify me");
    for _ in 0..2 {
        assert_eq!(
            run(&spec, "owner", "interrupted", false).unwrap().0,
            unpublished
        );
        assert!(!unpublished.with_file_name("Project_02").exists());
    }
}

#[test]
fn lost_destination_lock_fences_unchanged_and_committed_recovery() {
    let (_root, source, destination) = fixture();
    fs::write(source.join("project.bin"), b"verify me").unwrap();
    let spec = spec(&source, &destination);
    let published = run(&spec, "owner", "committed", false).unwrap().0;
    for operation in ["unchanged", "committed"] {
        let error = with_hook(
            |event| {
                if matches!(event, Event::LockValidation) {
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "injected lost lock",
                    ))
                } else {
                    Ok(())
                }
            },
            || run(&spec, "owner", operation, false),
        )
        .unwrap_err();
        assert!(error.starts_with("uncertain:"), "{error}");
        assert!(error.contains("injected lost lock"), "{error}");
        for _ in 0..2 {
            let (revision, _, _) = run(&spec, "owner", operation, false).unwrap();
            assert_eq!(revision, published);
            assert!(!published.with_file_name("Project_02").exists());
        }
    }
}

#[test]
fn lost_destination_lock_after_commit_requires_reconciliation() {
    let (_root, source, destination) = fixture();
    fs::write(source.join("project.bin"), b"original").unwrap();
    let spec = spec(&source, &destination);
    let committed = destination.join(".syncdir/manifests/project/interrupted.json");
    let hook_committed = committed.clone();
    let error = with_hook(
        move |event| {
            if matches!(event, Event::LockValidation) && hook_committed.is_file() {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected lost lock",
                ))
            } else {
                Ok(())
            }
        },
        || run(&spec, "owner", "interrupted", false),
    )
    .unwrap_err();
    assert!(error.starts_with("uncertain:"), "{error}");
    let evidence = fs::read(&committed).unwrap();
    fs::write(source.join("project.bin"), b"new source").unwrap();
    for _ in 0..2 {
        let (published, created, _) = run(&spec, "owner", "interrupted", false).unwrap();
        assert!(created);
        assert_eq!(
            fs::read(published.join("project.bin")).unwrap(),
            b"original"
        );
        assert_eq!(fs::read(&committed).unwrap(), evidence);
        assert!(!published.with_file_name("Project_02").exists());
    }
}

#[test]
fn late_collision_selects_next_suffix_only_with_staging_intact() {
    let (_root, source, destination) = fixture();
    fs::write(source.join("project.bin"), b"original").unwrap();
    let spec = spec(&source, &destination);
    let occupied = destination.join("2026/December/Project");
    let hook_occupied = occupied.clone();
    let (published, created, _) = with_hook(
        move |event| {
            if let Event::Publish(path) = event
                && path == hook_occupied
            {
                fs::create_dir(path).unwrap();
                fs::write(path.join("sentinel"), b"foreign").unwrap();
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            Ok(())
        },
        || run(&spec, "owner", "collision", false),
    )
    .unwrap();
    assert!(created);
    assert_eq!(published, occupied.with_file_name("Project_02"));
    let pending = destination.join(".syncdir/pending/project/collision");
    let local_collision: Record = read_record(&pending.join(intent_file(1))).unwrap();
    let publish: Record = read_record(&pending.join(intent_file(2))).unwrap();
    assert_eq!(local_collision.directory_id, publish.directory_id);
    assert_eq!(destination.join(local_collision.final_path), occupied);
    assert_eq!(destination.join(publish.final_path), published);
    for _ in 0..2 {
        assert_eq!(
            run(&spec, "owner", "collision", false).unwrap().0,
            published
        );
        assert_eq!(fs::read(occupied.join("sentinel")).unwrap(), b"foreign");
        assert_eq!(
            fs::read(published.join("project.bin")).unwrap(),
            b"original"
        );
        assert!(!published.with_file_name("Project_03").exists());
    }
}

#[test]
fn damaged_future_or_missing_local_publication_intent_cannot_grant_ownership() {
    for damage in ["torn", "future", "missing-identity", "missing"] {
        let (root, source, destination) = fixture();
        fs::write(source.join("project.bin"), b"verify me").unwrap();
        let spec = spec(&source, &destination);
        STOP_AFTER_RENAME.with(|stop| stop.set(true));
        assert!(
            run(&spec, "owner", "interrupted", false)
                .unwrap_err()
                .starts_with("uncertain:")
        );
        let local = root
            .path()
            .join("state/backup-intents/project/interrupted/0000000001.json");
        let pending = destination.join(".syncdir/pending/project/interrupted/0000000001.json");
        let remote = fs::read(&pending).unwrap();
        let receipt: Record = serde_json::from_slice(&remote).unwrap();
        let published = destination.join(&receipt.final_path);
        match damage {
            "torn" => fs::write(&local, b"{").unwrap(),
            "future" | "missing-identity" => {
                let mut data: serde_json::Value =
                    serde_json::from_slice(&fs::read(&local).unwrap()).unwrap();
                if damage == "future" {
                    data["version"] = serde_json::json!(VERSION + 1);
                } else {
                    data.as_object_mut().unwrap().remove("directory_id");
                }
                fs::write(&local, serde_json::to_vec(&data).unwrap()).unwrap();
            }
            "missing" => fs::remove_file(&local).unwrap(),
            _ => unreachable!(),
        }
        let preserved_local = fs::read(&local).ok();
        for _ in 0..2 {
            let error = run(&spec, "owner", "interrupted", false).unwrap_err();
            assert!(
                error.starts_with("blocked:") || error.starts_with("uncertain:"),
                "{damage}: {error}"
            );
            assert_eq!(fs::read(&local).ok(), preserved_local);
            assert_eq!(fs::read(&pending).unwrap(), remote);
            assert_eq!(
                fs::read(published.join("project.bin")).unwrap(),
                b"verify me"
            );
            assert!(!published.with_file_name("Project_02").exists());
            assert!(
                !destination
                    .join(".syncdir/manifests/project/interrupted.json")
                    .exists()
            );
        }
    }
}

#[test]
fn protocol_and_group_metadata_failures_fence_unproven_ownership() {
    for is_protocol in [true, false] {
        let (_root, source, destination) = fixture();
        let spec = spec(&source, &destination);
        fs::write(source.join("project.bin"), b"source").unwrap();
        fs::write(destination.join("sentinel"), b"keep").unwrap();
        let metadata = destination.join(".syncdir");
        let protocol = metadata.join("protocol.json");
        let groups = metadata.join("groups");
        let hook_protocol = protocol.clone();
        let hook_groups = groups.clone();
        let error = with_hook(
            move |event| match event {
                Event::MetadataFlush(path) if is_protocol && path == hook_protocol => {
                    Err(io::Error::new(
                        io::ErrorKind::StorageFull,
                        "injected metadata flush failure",
                    ))
                }
                Event::MetadataPersist(path) if !is_protocol && path.starts_with(&hook_groups) => {
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "injected metadata persist failure",
                    ))
                }
                _ => Ok(()),
            },
            || run(&spec, "owner", "interrupted", false),
        )
        .unwrap_err();
        assert!(error.contains("injected metadata"), "{error}");
        let folder = if is_protocol { &metadata } else { &groups };
        let temporary: Vec<_> = read_dir_paths(folder)
            .unwrap()
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "tmp"))
            .collect();
        let [record] = temporary.as_slice() else {
            panic!("expected one temporary record at {folder:?}, found {temporary:?}");
        };
        let evidence = fs::read(record).unwrap();
        let group = destination.join("2026");
        if !is_protocol {
            assert!(group.is_dir());
            fs::write(group.join("sentinel"), b"keep group").unwrap();
        }
        for _ in 0..2 {
            let error = run(&spec, "owner", "interrupted", false).unwrap_err();
            assert!(
                error.starts_with("blocked:") && error.contains("owned"),
                "{error}"
            );
            assert_eq!(fs::read(destination.join("sentinel")).unwrap(), b"keep");
            assert_eq!(fs::read(record).unwrap(), evidence);
            if !is_protocol {
                assert_eq!(fs::read(group.join("sentinel")).unwrap(), b"keep group");
            }
            assert!(!group.join("December/Project").exists());
            assert!(!metadata.join("manifests/project/interrupted.json").exists());
        }
    }
}

#[test]
fn replacement_stage_is_never_moved() {
    let (root, source, destination) = fixture();
    fs::write(source.join("x"), b"safe").unwrap();
    let spec = spec(&source, &destination);
    let baseline = run(&spec, "owner", "first", false).unwrap().0;
    let staging = destination.join(".syncdir/staging/swap");
    let operation = staging.clone();
    let saved = root.path().join("saved");
    let parked = saved.clone();
    let result = with_hook(
        move |event| {
            if matches!(event, Event::Publish(_)) {
                let path = fs::read_dir(&operation)?.next().unwrap()?.path();
                fs::rename(&path, &parked)?;
                fs::create_dir(&path)?;
                fs::write(path.join("foreign"), b"foreign")?;
            }
            Ok(())
        },
        || run(&spec, "owner", "swap", true),
    );
    assert!(result.is_err());
    assert_eq!(fs::read(saved.join("x")).unwrap(), b"safe");
    let foreign = fs::read_dir(&staging)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read(foreign.join("foreign")).unwrap(), b"foreign");
    assert!(!baseline.with_file_name("Project_02").exists());
}

#[test]
fn changed_latest_payload_during_final_source_scan_is_not_unchanged() {
    let (_root, source, destination) = fixture();
    fs::write(source.join("x"), b"safe").unwrap();
    let spec = spec(&source, &destination);
    let latest = run(&spec, "owner", "baseline", false).unwrap().0;
    let input = source.clone();
    let mut scans = 0;
    let result = with_hook(
        move |event| {
            if matches!(event,Event::InventoryDirectory(path) if path == input) {
                scans += 1;
                if scans == 2 {
                    fs::write(latest.join("x"), b"edit")?;
                }
            }
            Ok(())
        },
        || run(&spec, "owner", "check", false),
    );
    assert!(result.is_err(), "{result:?}");
}

#[cfg(windows)]
#[test]
fn combined_mirror_refuses_unreadable_backup_ancestor() {
    let (_root, mirror, protected) = fixture();
    let nested = protected.join("project");
    fs::create_dir(&nested).unwrap();
    let resolver = crate::net::MockNetworkResolver::new();
    assert!(crate::backup::mirror_isolated(
        &mirror,
        std::slice::from_ref(&nested),
        &resolver
    ));
    with_hook(
        move |event| {
            if matches!(event, Event::DirectoryOpen(path) if path == protected) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(())
        },
        || {
            assert!(!crate::backup::mirror_isolated(
                &mirror,
                &[nested],
                &resolver
            ))
        },
    );
}

#[test]
fn an_old_lock_file_cannot_be_stolen_and_is_reused_after_release() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("root.lock");
    fs::write(&path, b"owner evidence").unwrap();
    let owner = lock_destination(root.path()).unwrap();
    owner
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    assert!(lock_destination(root.path()).is_err());
    drop(owner);
    let replacement = lock_destination(root.path()).unwrap();
    drop(replacement);
    assert_eq!(fs::read(path).unwrap(), b"owner evidence");
}
