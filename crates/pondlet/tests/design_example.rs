//! The design document's team file example (section 5.4) is valid, so the
//! document cannot drift from the parser. This lives in the binary crate
//! because the core's naming rule forbids it the launcher's name the
//! example uses.

use std::path::Path;

fn design() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/design/2026-12-04-pondlet-design.md");
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The first ```toml block after the "### 5.4" heading.
fn example(design: &str) -> String {
    let section = &design[design.find("### 5.4").expect("no section 5.4")..];
    let start = section.find("```toml").expect("no toml block in 5.4") + "```toml".len();
    let end = section[start..].find("```").expect("unterminated block") + start;
    section[start..end].to_owned()
}

#[test]
fn the_design_team_file_example_validates() {
    let text = example(&design());
    assert!(text.contains("[[agent]]"), "{text}");
    let temp = tempfile::tempdir().unwrap();
    let loaded = pondlet_core::Team::parse(&text, &temp.path().join("pondlet.toml"), temp.path())
        .unwrap_or_else(|errors| panic!("the design's example does not validate:\n{errors}"));
    assert!(loaded.warnings.is_empty(), "{:#?}", loaded.warnings);
    let team = loaded.team;
    assert_eq!(team.name, "review-team");
    assert_eq!(team.agents.len(), 3);
    assert_eq!(team.channels.len(), 4);
    assert_eq!(team.wires.len(), 1);
    assert_eq!(team.workflows.len(), 1);
}
