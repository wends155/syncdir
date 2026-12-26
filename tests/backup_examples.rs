//! Exercise the operator examples through the same loader as startup.
#[test]
fn documented_jobs_load_in_both_modes() {
    let guide = std::fs::read_to_string("docs/backups.md")
        .unwrap()
        .replace("\r\n", "\n");
    let blocks: Vec<_> = guide
        .split("```toml\n")
        .skip(1)
        .map(|s| s.split("```").next().unwrap())
        .collect();
    assert_eq!(blocks.len(), 2);
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("config.toml");
    for text in [
        blocks[0].to_owned(),
        format!("{}\n{}", blocks[1], blocks[0]),
    ] {
        std::fs::write(&file, text).unwrap();
        syncdir::ApplicationConfig::load(&file)
            .unwrap()
            .validate()
            .unwrap();
    }
}
