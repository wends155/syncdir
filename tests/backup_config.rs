//! Regression tests for application-level config. No files outside the fixture are created.
use syncdir::ApplicationConfig;

const JOB: &str = r#"
[[backups]]
id = "ge-crusher"
name = "GE Crusher"
source_dir = 'C:\GE\Projects\Crusher'
destination_dir = 'D:\Backups\GE'
[backups.schedule]
frequency = "monthly"
day_of_month = 26
time = "22:00"
"#;
const MIRROR: &str = r#"
source_dir = 'C:\Mirror'
dest_dir = 'D:\Mirror'
debounce_seconds = 1
propagate_deletions = false
block_sync_threshold_bytes = 10485760
block_size_bytes = 1048576
verify_writes = true
"#;

fn load(text: &str) -> Result<ApplicationConfig, syncdir::error::SyncError> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.toml");
    std::fs::write(&file, text).unwrap();
    let result = ApplicationConfig::load(&file).and_then(|config| {
        config.validate()?;
        Ok(config)
    });
    assert_eq!(std::fs::read(file).unwrap(), text.as_bytes());
    result
}

#[test]
fn all_three_modes_and_shared_roots() {
    for input in [
        MIRROR.to_owned(),
        JOB.to_owned(),
        format!("{MIRROR}{JOB}"),
        format!("{JOB}{}", JOB.replace("ge-crusher", "ge-two")),
    ] {
        assert!(load(&input).is_ok(), "{input}");
    }
}

#[test]
fn reject_ambiguous_incomplete_or_unsafe_jobs() {
    for input in [
        String::new(),
        format!("{JOB}{JOB}"),
        format!("debounce_seconds = 3\n{JOB}"),
        format!("{JOB}\n[backups.archive]\nenabled=true"),
        JOB.replace("22:00", "25:17"),
        JOB.replace("26", "32"),
        JOB.replace("ge-crusher", "../bad"),
        JOB.replace("id =", "enabled = false\nid ="),
        JOB.replace(r"D:\Backups\GE", r"C:\GE\Projects"),
        format!(
            "{MIRROR}{}",
            JOB.replace(r"D:\Backups\GE", r"D:\Mirror\History")
        ),
        format!("[backup_settings]\nmax_concurrent_jobs = 2\n{JOB}"),
    ] {
        assert!(load(&input).is_err(), "{input}");
    }
}

#[test]
fn rejected_configuration_names_fields_without_echoing_values() {
    const SECRET: &str = "redaction-sentinel";
    let job = JOB.replace("ge-crusher", SECRET);
    for (field, input) in [
        ("source_dir", format!("debounce_seconds = 3\n{job}")),
        ("id", job.replace(SECRET, "../redaction-sentinel")),
        (
            "backup_token",
            job.replace("id =", "backup_token = 'redaction-sentinel'\nid ="),
        ),
        (
            "archive",
            format!("{job}\n[backups.archive]\nenabled = true"),
        ),
        (
            "day_of_week",
            format!("{job}day_of_week = 'redaction-sentinel'\n"),
        ),
        ("day_of_month", job.replace("26", "32")),
        ("day_of_month", job.replace("26", "'redaction-sentinel'")),
        ("day_of_month", job.replace("monthly", "weekly")),
        ("frequency", job.replace("monthly", SECRET)),
        ("time", job.replace("22:00", SECRET)),
        ("enabled", job.replace("id =", "enabled = false\nid =")),
        (
            "max_concurrent_jobs",
            format!("[backup_settings]\nmax_concurrent_jobs = 2\n{job}"),
        ),
        (
            "retry_interval_minutes",
            format!("[backup_settings]\nretry_interval_minutes = 0\n{job}"),
        ),
        (
            "folder_pattern",
            job.replace("id =", "folder_pattern = '{redaction-sentinel}'\nid ="),
        ),
        ("line", job.replace("22:00\"", SECRET)),
    ] {
        let error = load(&input).unwrap_err().to_string();
        assert!(error.contains(field), "Expected {field} in {error}");
        assert!(!error.contains(SECRET), "Raw value leaked in {error}");
        assert!(!error.contains("[[backups]]"), "Raw TOML leaked in {error}");
    }
}

#[test]
fn mirror_cannot_write_or_read_application_metadata_in_combined_mode() {
    for variable in ["APPDATA", "LOCALAPPDATA"] {
        let root = std::path::PathBuf::from(std::env::var_os(variable).unwrap()).join("syncdir");
        for role in [r"C:\Mirror", r"D:\Mirror"] {
            let config = format!("{}{JOB}", MIRROR.replace(role, &root.to_string_lossy()));
            assert!(load(&config).is_err(), "{variable} via {role}");
        }
    }
}

#[test]
fn misspelled_backup_tables_cannot_turn_combined_settings_into_a_plain_mirror() {
    assert!(load(&format!("{MIRROR}\n[legacy_plugin]\nmode = 'normal'")).is_ok());
    assert!(load(&format!("{MIRROR}\nbackup_note = 'readme'")).is_ok());
    for typo in [
        JOB.replace("backups", "backup"),
        "[backup_setings]\nbandwidth_limit_mbps = 10".into(),
        "[Backups]\nname = 'private-value'".into(),
    ] {
        let error = load(&format!("{MIRROR}\n{typo}")).unwrap_err().to_string();
        assert!(error.contains("backups"), "{error}");
        assert!(!error.contains("private-value"));
    }
}
