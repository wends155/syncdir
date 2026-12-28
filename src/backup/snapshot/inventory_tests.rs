use super::*;
use crate::backup::snapshot::test_hooks::{Event, with_hook};
use std::fs::FileTimes;
use std::time::{Duration, SystemTime};

#[test]
fn path_lengths_and_tokens_use_windows_components_and_utf16_units() {
    use chrono::TimeZone;

    let (_root, source, destination) = fixture();
    let mut spec = spec(&source, &destination);
    let at = Local.with_ymd_and_hms(2027, 1, 1, 12, 34, 56).unwrap();
    spec.job_name = "制御🔧";
    spec.pattern = "{job_name}\\{source_name}_{YYYY}-{MM}-{DD}_{HH}-{mm}-{ss}";
    assert_eq!(
        paths::expand(&spec, &at).unwrap(),
        "制御🔧/Project_2027-01-01_12-34-56"
    );
    spec.job_name = "制御\\outside";
    assert!(paths::expand(&spec, &at).is_err());

    for ch in ['a', '界', '🔧'] {
        for repetitions in 125..=257 {
            let name = ch.to_string().repeat(repetitions);
            assert_eq!(paths::component(&name), repetitions * ch.len_utf16() <= 255);
            assert_eq!(
                paths::relative(&name).is_ok(),
                repetitions * ch.len_utf16() <= 255
            );
        }
    }
    let max = "a".repeat(255);
    let full = format!("{max}/{max}/{max}/{}/b", "a".repeat(254));
    assert_eq!(full.encode_utf16().count(), 1024);
    assert_eq!(paths::relative(&full).unwrap().components().count(), 5);
    assert!(paths::relative(&format!("{full}b")).is_err());
    assert!(suffix(&max, 1).is_ok());
    assert!(suffix(&max, 2).is_err());
    assert!(paths::component("ordinary .txt"));
    for reserved in [
        "archive",
        "ArChIvE",
        ".SYNCDir",
        "COM¹.txt",
        "COM¹ .bin",
        "LPT²",
        "NUL .txt",
        "con",
        "AUX ",
    ] {
        for candidate in [reserved.to_owned(), format!("safe/{reserved}/name")] {
            assert!(
                paths::published_relative(&candidate).is_err(),
                "{candidate}"
            );
        }
    }
}

#[test]
fn generated_templates_and_suffixes_stay_below_the_destination() {
    use chrono::TimeZone;

    let (_root, source, destination) = fixture();
    let mut spec = spec(&source, &destination);
    for (year, month, day, date, weekday) in [
        (2024, 2, 29, "2024-02-29", "Thursday"),
        (2026, 12, 31, "2026-12-31", "Thursday"),
        (2027, 1, 1, "2027-01-01", "Friday"),
    ] {
        let at = Local
            .with_ymd_and_hms(year, month, day, 12, 34, 56)
            .unwrap();
        for job in ["Engineering", "eNGINEERING", "工程🔧"] {
            spec.job_name = job;
            for (template, expected) in [
                (
                    "{job_name}/{YYYY}-{MM}-{DD}\\{source_name}",
                    format!("{job}/{date}/Project"),
                ),
                (
                    "{weekday}\\{job_name}/{source_name}_{HH}-{mm}-{ss}",
                    format!("{weekday}/{job}/Project_12-34-56"),
                ),
            ] {
                spec.pattern = template;
                let base = paths::expand(&spec, &at).unwrap();
                assert_eq!(base, expected);
                for (revision, extension) in [(1, ""), (2, "_02"), (10, "_10"), (100, "_100")] {
                    let name = suffix(&base, revision).unwrap();
                    assert_eq!(name, format!("{expected}{extension}"));
                    let relative = paths::published_relative(&name).unwrap();
                    let full = destination.join(relative);
                    assert_eq!(
                        full.strip_prefix(&destination)
                            .unwrap()
                            .components()
                            .count(),
                        3
                    );
                }
            }
        }
        for bad in [
            "{bogus}",
            "{YYYY",
            "YYYY}",
            "{yyyy}",
            "{MM}}",
            "{job_name}//{DD}",
            "\\{job_name}",
            "{job_name}/../{DD}",
            "C:\\{DD}",
            "ArChIvE/{YYYY}",
            "{job_name}/con.txt",
            "{job_name}/.SynCDir",
            "{job_name}/{YY}. ",
        ] {
            spec.pattern = bad;
            assert!(paths::expand(&spec, &at).is_err(), "{bad}");
        }
    }

    fs::write(source.join("project.bin"), b"original").unwrap();
    spec.pattern = "2026/December/Project";
    let (first, _, _) = run(&spec, "owner", "original", false).unwrap();
    spec.pattern = "2026/December/pROJECT";
    let (alias, created, _) = run(&spec, "owner", "case-alias", true).unwrap();
    assert!(created);
    assert_eq!(alias, first.with_file_name("pROJECT_02"));
}

#[test]
fn manifest_is_deterministic_and_sensitive_to_tree_and_payload_changes() {
    let (root, source, _) = fixture();
    let other = root.path().join("other");
    fs::create_dir(&other).unwrap();
    for folder in [&source, &other] {
        let names = if folder == &source {
            ["z", ".hidden"]
        } else {
            [".hidden", "z"]
        };
        for name in names {
            let file = folder.join(name);
            fs::write(&file, b"abc").unwrap();
            set_time(&file, 60);
        }
        fs::create_dir(folder.join("Empty")).unwrap();
    }
    let scan = |path| Manifest::scan(path, &AtomicBool::new(false), &mut |_| Ok(())).unwrap();
    let original = scan(&source);
    let other_manifest = scan(&other);
    assert!(original.matches(&other_manifest));
    assert_eq!(
        original
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        [".hidden", "Empty", "z"]
    );
    let round_trip: Manifest =
        serde_json::from_slice(&serde_json::to_vec(&original).unwrap()).unwrap();
    round_trip.validate().unwrap();
    // NTFS can return a sorted listing even when creation order differs.
    // Feed every permutation through the same summarizer used by scan.
    let mut shuffled = round_trip.clone();
    for _ in 0..3 {
        shuffled.entries.rotate_left(1);
        shuffled.validate().unwrap();
        shuffled.entries.swap(0, 1);
        shuffled.validate().unwrap();
        shuffled.entries.swap(0, 1);
    }
    assert_eq!(
        manifest_digest(&original).unwrap(),
        manifest_digest(&round_trip).unwrap()
    );

    let file = source.join("z");
    set_time(&file, 120);
    assert!(original.matches(&scan(&source)));
    fs::write(&file, b"xyz").unwrap();
    set_time(&file, 60);
    assert!(!original.matches(&scan(&source)));

    fs::write(&file, b"abc").unwrap();
    fs::rename(&file, source.join("renamed")).unwrap();
    assert!(!original.matches(&scan(&source)));
    fs::rename(source.join("renamed"), &file).unwrap();
    fs::rename(source.join("Empty"), source.join("Renamed directory")).unwrap();
    assert!(!original.matches(&scan(&source)));
    fs::rename(source.join("Renamed directory"), source.join("Empty")).unwrap();
    fs::create_dir(source.join("Another empty directory")).unwrap();
    assert!(!original.matches(&scan(&source)));
}

fn set_time(path: &Path, seconds: u64) {
    OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(
            FileTimes::new().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)),
        )
        .unwrap();
}

#[test]
fn same_size_same_timestamp_a_b_a_and_disabled_skip_publish_distinct_revisions() {
    let (_root, source, destination) = fixture();
    let file = source.join("project.bin");
    let mut spec = spec(&source, &destination);
    for (operation, data, expected) in [
        ("first-a", b"A", "Project"),
        ("b", b"B", "Project_02"),
        ("second-a", b"A", "Project_03"),
    ] {
        fs::write(&file, data).unwrap();
        set_time(&file, 60);
        let (published, created, warning) = run(&spec, "owner", operation, false).unwrap();
        assert!(published.ends_with(expected));
        assert!(created && warning.is_empty());
        assert_eq!(fs::read(published.join("project.bin")).unwrap(), data);
    }
    let (unchanged, created, _) = run(&spec, "owner", "unchanged", false).unwrap();
    assert!(unchanged.ends_with("Project_03"));
    assert!(!created);
    spec.skip_unchanged = false;
    let (duplicate, created, _) = run(&spec, "owner", "duplicate", false).unwrap();
    assert!(duplicate.ends_with("Project_04"));
    assert!(created);
    assert_eq!(fs::read(duplicate.join("project.bin")).unwrap(), b"A");
    assert_eq!(
        read_dir_paths(&destination.join(".syncdir/manifests/project"))
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        fs::read(destination.join("2026/December/Project_02/project.bin")).unwrap(),
        b"B"
    );
}

#[test]
fn source_reduction_warning_includes_the_exact_fifty_percent_boundary() {
    for (by_bytes, after, warned) in [
        (true, 49, true),
        (true, 50, true),
        (true, 51, false),
        (false, 2, true),
        (false, 3, true),
        (false, 4, false),
    ] {
        let (_root, source, destination) = fixture();
        let spec = spec(&source, &destination);
        let payload = source.join("bulk");
        fs::write(&payload, vec![1; 100]).unwrap();
        if !by_bytes {
            for index in 1..6 {
                fs::write(source.join(format!("zero-{index}")), []).unwrap();
            }
        }
        run(&spec, "owner", "baseline", false).unwrap();
        if by_bytes {
            fs::write(&payload, vec![2; after]).unwrap();
        } else {
            for index in after..6 {
                fs::remove_file(source.join(format!("zero-{index}"))).unwrap();
            }
        }
        let (path, created, warning) = run(&spec, "owner", "smaller", false).unwrap();
        assert!(created && path.ends_with("Project_02"));
        assert_eq!(
            warning.contains("fell by at least 50%"),
            warned,
            "{by_bytes} {after}"
        );
        for _ in 0..2 {
            assert_eq!(run(&spec, "owner", "smaller", false).unwrap().2, warning);
        }
    }
}

#[test]
fn source_rescan_and_stage_inventory_reject_mutations_before_publication() {
    for change in [
        "source-same-size",
        "stage-corrupt",
        "stage-extra",
        "stage-missing",
        "stage-empty-dir",
    ] {
        let (_root, source, destination) = fixture();
        let spec = spec(&source, &destination);
        fs::create_dir(source.join("Empty")).unwrap();
        let original = source.join("project.bin");
        fs::write(&original, b"abc").unwrap();
        set_time(&original, 60);
        let changed_source = original.clone();
        let error = with_hook(
            move |event| {
                if let Event::StageVerify(stage) = event {
                    let payload = stage.join("project.bin");
                    match change {
                        "source-same-size" => {
                            fs::write(&changed_source, b"xyz").unwrap();
                            set_time(&changed_source, 60);
                        }
                        "stage-corrupt" => fs::write(payload, b"xyz").unwrap(),
                        "stage-extra" => fs::write(stage.join("foreign"), b"sentinel").unwrap(),
                        "stage-missing" => fs::remove_file(payload).unwrap(),
                        "stage-empty-dir" => fs::remove_dir(stage.join("Empty")).unwrap(),
                        _ => unreachable!(),
                    }
                }
                Ok(())
            },
            || run(&spec, "owner", "changed", false),
        )
        .unwrap_err();
        assert!(
            error.contains("inventories do not match"),
            "{change}: {error}"
        );
        assert!(!destination.join("2026").exists());
        assert!(
            !destination
                .join(".syncdir/pending/project/changed")
                .exists()
        );
        assert!(
            !destination
                .join(".syncdir/manifests/project/changed.json")
                .exists()
        );
        let stages = read_dir_paths(&destination.join(".syncdir/staging/changed")).unwrap();
        assert_eq!(stages.len(), 1);
        if change == "stage-extra" {
            assert_eq!(fs::read(stages[0].join("foreign")).unwrap(), b"sentinel");
        }
        assert!(original.is_file());
        assert!(source.join("Empty").is_dir());
    }
}

#[test]
fn nested_inventory_error_and_truncated_scan_cannot_publish() {
    for truncate in [false, true] {
        let (_root, source, destination) = fixture();
        let spec = spec(&source, &destination);
        let nested = source.join("Working");
        fs::create_dir(&nested).unwrap();
        let payload = nested.join("payload");
        fs::write(&payload, b"old bytes").unwrap();
        for name in ["second", "third", "fourth"] {
            fs::write(nested.join(name), name).unwrap();
        }
        let (first, _, _) = run(&spec, "owner", "baseline", false).unwrap();
        let baseline = destination.join(".syncdir/manifests/project/baseline.json");
        let baseline_record = fs::read(&baseline).unwrap();
        let unrelated = destination.join("foreign");
        fs::write(&unrelated, b"keep").unwrap();
        fs::write(&payload, b"new bytes").unwrap();
        let mut reads = 0;
        let error = with_hook(
            move |event| {
                if let Event::InventoryEntry(path) = event
                    && path.parent() == Some(nested.as_path())
                {
                    reads += 1;
                    if reads == 3 {
                        if truncate {
                            OMIT_DIRECTORY_ENTRY
                                .with(|omit| *omit.borrow_mut() = Some(path.into()));
                        } else {
                            return Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "nested enumeration denied",
                            ));
                        }
                    } else if truncate && reads <= 4 {
                        OMIT_DIRECTORY_ENTRY.with(|omit| *omit.borrow_mut() = None);
                    }
                }
                Ok(())
            },
            || run(&spec, "owner", "interrupted", false),
        )
        .unwrap_err();
        assert!(
            error.contains(if truncate {
                "inventories do not match"
            } else {
                "inventory source: nested enumeration denied"
            }),
            "{error}"
        );
        assert_eq!(fs::read(&payload).unwrap(), b"new bytes");
        assert_eq!(
            fs::read(first.join("Working/payload")).unwrap(),
            b"old bytes"
        );
        assert_eq!(fs::read(&baseline).unwrap(), baseline_record);
        assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
        assert!(!first.with_file_name("Project_02").exists());
        assert!(
            !destination
                .join(".syncdir/pending/project/interrupted")
                .exists()
        );
        assert_eq!(read_dir_paths(baseline.parent().unwrap()).unwrap().len(), 1);
    }
}

#[test]
fn independent_inventory_matches_nested_hidden_and_empty_payloads() {
    let (_root, source, destination) = fixture();
    fs::create_dir_all(source.join("Working/Empty")).unwrap();
    let hidden = source.join("Working/hidden.bin");
    fs::write(&hidden, b"hidden data").unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;

        let output = std::process::Command::new("attrib")
            .arg("+H")
            .arg(&hidden)
            .output()
            .unwrap();
        assert!(output.status.success(), "attrib: {output:?}");
        assert_ne!(fs::metadata(&hidden).unwrap().file_attributes() & 2, 0);
    }
    fs::write(source.join("zero"), []).unwrap();
    fs::write(source.join("Working/large.bin"), vec![0xa5; 180_000]).unwrap();

    let (published, created, warning) =
        run(&spec(&source, &destination), "owner", "nested", false).unwrap();
    assert!(created && warning.is_empty());

    type Inventory = Vec<(PathBuf, Option<(usize, blake3::Hash)>)>;

    fn independently_read(root: &Path, directory: &Path, inventory: &mut Inventory) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap().to_owned();
            if entry.file_type().unwrap().is_dir() {
                inventory.push((relative, None));
                independently_read(root, &path, inventory);
            } else {
                let bytes = fs::read(path).unwrap();
                inventory.push((relative, Some((bytes.len(), blake3::hash(&bytes)))));
            }
        }
    }

    let inventory = |root: &Path| {
        let mut entries = Vec::new();
        independently_read(root, root, &mut entries);
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        entries
    };
    let expected = inventory(&source);
    assert_eq!(expected.len(), 5);
    assert_eq!(inventory(&published), expected);
    let record: Record =
        read_record(&destination.join(".syncdir/manifests/project/nested.json")).unwrap();
    assert_eq!(record.manifest.files, 3);
    assert_eq!(record.manifest.bytes, 180_011);
    for (path, payload) in expected {
        let entry = record
            .manifest
            .entries
            .iter()
            .find(|entry| paths::relative(&entry.path).unwrap() == path)
            .unwrap();
        match payload {
            Some((len, hash)) => {
                assert_eq!(entry.kind, manifest::EntryKind::File);
                assert_eq!(entry.bytes, len as u64);
                assert_eq!(entry.hash, hash.to_hex().to_string());
            }
            None => assert_eq!(entry.kind, manifest::EntryKind::Directory),
        }
    }
}

#[test]
fn hard_linked_source_entries_become_independent_payload_copies() {
    let (_root, source, destination) = fixture();
    let original = source.join("project.bin");
    let alias = source.join("linked.bin");
    fs::write(&original, b"source bytes").unwrap();
    fs::hard_link(&original, &alias).unwrap();
    let spec = spec(&source, &destination);
    let (path, _, _) = run(&spec, "owner", "links", false).unwrap();
    let published = path.join("project.bin");
    assert_eq!(fs::read(&published).unwrap(), b"source bytes");
    fs::write(published, b"change one copy").unwrap();
    for independent in [path.join("linked.bin"), original, alias] {
        assert_eq!(fs::read(independent).unwrap(), b"source bytes");
    }
}

#[cfg(any(unix, windows))]
#[test]
fn source_subdirectory_swapped_to_a_reparse_point_fails_safe() {
    let (root, source, destination) = fixture();
    let watched = source.join("Working");
    fs::create_dir(&watched).unwrap();
    fs::write(watched.join("project.bin"), b"original").unwrap();
    let foreign = root.path().join("foreign");
    let parked = root.path().join("parked");
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("sentinel"), b"keep").unwrap();
    let hook_watched = watched.clone();
    let hook_parked = parked.clone();
    let hook_foreign = foreign.clone();
    let spec = spec(&source, &destination);
    let error = with_hook(
        move |event| {
            if matches!(event, Event::StageVerify(_)) {
                fs::rename(&hook_watched, &hook_parked).unwrap();
                #[cfg(unix)]
                std::os::unix::fs::symlink(&hook_foreign, &hook_watched).unwrap();
                #[cfg(windows)]
                {
                    let output = std::process::Command::new("cmd")
                        .args(["/D", "/C", "mklink", "/J"])
                        .arg(&hook_watched)
                        .arg(&hook_foreign)
                        .output()
                        .unwrap();
                    assert!(output.status.success(), "mklink /J: {output:?}");
                }
            }
            Ok(())
        },
        || run(&spec, "owner", "junction", false),
    )
    .unwrap_err();
    #[cfg(unix)]
    fs::remove_file(&watched).unwrap();
    #[cfg(windows)]
    fs::remove_dir(&watched).unwrap();
    assert!(error.contains("reparse point"), "{error}");
    assert_eq!(fs::read(foreign.join("sentinel")).unwrap(), b"keep");
    assert_eq!(fs::read(parked.join("project.bin")).unwrap(), b"original");
    assert!(!destination.join("2026").exists());
    assert!(
        !destination
            .join(".syncdir/pending/project/junction")
            .exists()
    );
}

#[cfg(windows)]
#[test]
fn locked_files_and_named_streams_fence_publication_until_source_is_readable() {
    use std::os::windows::fs::OpenOptionsExt;

    let (_root, source, destination) = fixture();
    let payload = source.join("project.bin");
    fs::write(&payload, b"original").unwrap();
    let spec = spec(&source, &destination);
    let lock = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&payload)
        .unwrap();
    let error = run(&spec, "owner", "locked", false).unwrap_err();
    assert!(error.contains("inventory source"), "{error}");
    assert!(!destination.join("2026").exists());
    drop(lock);

    let mut stream = payload.into_os_string();
    stream.push(":syncdir-fixture");
    fs::write(&stream, b"named stream").unwrap();
    let error = run(&spec, "owner", "locked", false).unwrap_err();
    assert!(error.contains("named stream"), "{error}");
    assert!(!destination.join("2026").exists());
    assert_eq!(fs::read(&stream).unwrap(), b"named stream");
    fs::remove_file(stream).unwrap();
    for _ in 0..2 {
        let (published, created, _) = run(&spec, "owner", "locked", false).unwrap();
        assert!(created);
        assert_eq!(
            fs::read(published.join("project.bin")).unwrap(),
            b"original"
        );
        assert!(!published.with_file_name("Project_02").exists());
    }
}
