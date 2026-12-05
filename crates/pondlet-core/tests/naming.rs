//! The core names neither sibling tool, and writes its own name only once.
//!
//! The sibling tools are adapters that live outside this crate; a core that
//! mentioned them - in a type, an env var, a binary name, even a comment -
//! would be on its way to depending on them. The words are assembled at run
//! time so this file does not trip its own check.

use std::fs;
use std::path::{Path, PathBuf};

fn sources() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = vec![root.join("Cargo.toml")];
    let mut stack = vec![root.join("src"), root.join("tests")];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs")
                // This file spells the words out in its own checks.
                && !path.ends_with("naming.rs")
            {
                found.push(path);
            }
        }
    }
    assert!(found.len() > 5, "found too few sources: {found:?}");
    found
}

/// Byte offsets where `word` occurs as a whole word, case-insensitively:
/// not preceded or followed by a letter or digit, so "calc" or
/// "alcove" do not count but `alc`, `ALC_HOME` and `alc::x` do.
fn whole_word(text: &str, word: &str) -> Vec<usize> {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let is_word = |byte: u8| byte.is_ascii_alphanumeric();
    let mut hits = Vec::new();
    let mut from = 0;
    while let Some(offset) = lower[from..].find(word) {
        let start = from + offset;
        let end = start + word.len();
        let before = start == 0 || !is_word(bytes[start - 1]);
        let after = end == bytes.len() || !is_word(bytes[end]);
        if before && after {
            hits.push(start);
        }
        from = start + 1;
    }
    hits
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset].matches('\n').count() + 1
}

#[test]
fn the_word_matcher_respects_word_boundaries() {
    let word = ["a", "lc"].concat();
    assert_eq!(whole_word("calc alcove", &word), Vec::<usize>::new());
    assert_eq!(whole_word("run alc now", &word).len(), 1);
    assert_eq!(
        whole_word("ALC_HOME", &word).len(),
        1,
        "an underscore separates"
    );
    assert_eq!(whole_word("x::alc::y", &word).len(), 1);
}

#[test]
fn the_core_does_not_name_the_sibling_tools() {
    let words = [["a", "lc"].concat(), ["pair", "mux"].concat()];
    let mut offenders = Vec::new();
    for path in sources() {
        let text = fs::read_to_string(&path).unwrap();
        for word in &words {
            for offset in whole_word(&text, word) {
                offenders.push(format!(
                    "{}:{}: '{word}'",
                    path.display(),
                    line_of(&text, offset)
                ));
            }
        }
    }
    assert!(offenders.is_empty(), "{}", offenders.join("\n"));
}

#[test]
fn the_name_is_written_once_in_the_sources() {
    let name = pondlet_core::APP;
    let mut places = Vec::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for path in sources() {
        if path.starts_with(root.join("tests")) || path.ends_with("Cargo.toml") {
            // The manifest carries the crate name, and tests may use the
            // crate path; neither is a literal the code depends on.
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        for offset in whole_word(&text, name) {
            places.push(format!("{}:{}", path.display(), line_of(&text, offset)));
        }
    }
    assert_eq!(
        places.len(),
        1,
        "expected only `pub const APP`: {places:#?}"
    );
    assert!(places[0].contains("lib.rs"), "{places:?}");
}
