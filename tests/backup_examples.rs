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

#[test]
fn published_examples_load_without_contacting_example_shares() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("config.toml");
    for doc in [
        "README.md",
        "architecture.md",
        "proposal/implementation_plan_v0.2.0.md",
        "proposal/proposal_v0.2.0.md",
    ] {
        let source = std::fs::read_to_string(doc).unwrap().replace("\r\n", "\n");
        // The second proposal block deliberately contains future settings.
        let text = source
            .split_once("```toml\n")
            .unwrap()
            .1
            .split_once("```")
            .unwrap()
            .0;
        std::fs::write(&file, text).unwrap();
        syncdir::ApplicationConfig::load(&file).unwrap_or_else(|error| panic!("{doc}: {error}"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }
}
