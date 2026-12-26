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
    let config = ApplicationConfig::load(&file)?;
    config.validate()?;
    assert_eq!(std::fs::read_to_string(file).unwrap(), text);
    Ok(config)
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
fn mirror_cannot_write_or_read_application_metadata_in_combined_mode() {
    for variable in ["APPDATA", "LOCALAPPDATA"] {
        let root = std::path::PathBuf::from(std::env::var_os(variable).unwrap()).join("syncdir");
        for role in [r"C:\Mirror", r"D:\Mirror"] {
            let config = format!("{}{JOB}", MIRROR.replace(role, &root.to_string_lossy()));
            assert!(load(&config).is_err(), "{variable} via {role}");
        }
    }
}
