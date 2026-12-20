use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::*;

const FORMS: [&str; 6] = ["zero", "one", "two", "few", "many", "other"];

fn catalogue(json: &str) -> BTreeMap<String, String> {
    serde_json::from_str(json).expect("a catalogue is a flat JSON object of strings")
}

/// `key.one` and the other forms of a counted text are one entry, `key`.
fn base(key: &str) -> &str {
    match key.rsplit_once('.') {
        Some((head, form)) if FORMS.contains(&form) => head,
        _ => key,
    }
}

fn placeholders(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('}') else { break };
        if !rest[..end].is_empty()
            && rest[..end]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            found.insert(rest[..end].to_owned());
        }
        rest = &rest[end + 1..];
    }
    found
}

/// Every source file of the window, tests left out: a key only a test names is not shown.
fn sources(dir: &Path, into: &mut String) {
    for entry in std::fs::read_dir(dir).expect("read src") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            sources(&path, into);
        } else if path.extension().is_some_and(|e| e == "rs")
            && !path.ends_with("i18n.rs")
            && !path.ends_with("tests.rs")
        {
            let text = std::fs::read_to_string(&path).expect("read a source");
            into.push_str(text.split("#[cfg(test)]\nmod tests {").next().unwrap_or(""));
        }
    }
}

fn code() -> String {
    let mut code = String::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut code,
    );
    code
}

/// The keys the code asks for by name: `tr("…")`, `trf("…"` and `trn("…"` (counted).
fn asked(code: &str) -> BTreeSet<(String, bool)> {
    let mut found = BTreeSet::new();
    for (needle, counted) in [("tr(\"", false), ("trf(\"", false), ("trn(\"", true)] {
        for (at, _) in code.match_indices(needle) {
            let before = code[..at].chars().next_back();
            if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            let rest = &code[at + needle.len()..];
            if let Some(end) = rest.find('"') {
                found.insert((rest[..end].to_owned(), counted));
            }
        }
    }
    found
}

#[test]
fn every_language_has_every_text_with_the_same_placeholders() {
    assert_eq!(
        LANGUAGES[0].code, "en",
        "English is the source and comes first"
    );
    let en = catalogue(LANGUAGES[0].catalogue);
    let en_bases: BTreeSet<&str> = en.keys().map(|k| base(k)).collect();
    for language in &LANGUAGES {
        let lang = language.code;
        let texts = catalogue(language.catalogue);
        assert!(
            texts.contains_key("lang.name"),
            "{lang}: lang.name is missing"
        );
        // The forms the plural rule can pick, read from the rule itself.
        let forms: BTreeSet<&str> = (0..1000).map(language.plural).collect();
        let bases: BTreeSet<&str> = texts.keys().map(|k| base(k)).collect();
        let missing: Vec<_> = en_bases.difference(&bases).collect();
        let extra: Vec<_> = bases.difference(&en_bases).collect();
        assert!(missing.is_empty(), "{lang} lacks: {missing:?}");
        assert!(extra.is_empty(), "{lang} has keys English lacks: {extra:?}");
        for (key, text) in &texts {
            assert!(!text.trim().is_empty(), "{lang}: {key} is empty");
            // Romanian is written with the comma below (ș ț), never the cedilla (ş ţ).
            assert!(
                !text.contains(['ş', 'ţ', 'Ş', 'Ţ']),
                "{lang}: {key} uses a cedilla"
            );
            let b = base(key);
            if b != key {
                assert!(
                    forms.contains(&key[b.len() + 1..]),
                    "{lang}: {key} is not a form its plural rule picks"
                );
            }
            let mut allowed: BTreeSet<String> = en
                .iter()
                .filter(|(k, _)| base(k) == b)
                .flat_map(|(_, t)| placeholders(t))
                .collect();
            if b != key {
                allowed.insert("n".to_owned());
            }
            let used = placeholders(text);
            assert!(
                used.is_subset(&allowed),
                "{lang}: {key} has placeholders English lacks: {used:?}"
            );
            if b == key {
                assert_eq!(
                    used,
                    placeholders(&en[key]),
                    "{lang}: {key} has other placeholders than English"
                );
            } else {
                // A plural form may leave out {n} ("scris o dată"), never another placeholder.
                let without_n = |set: &BTreeSet<String>| {
                    set.iter()
                        .filter(|p| *p != "n")
                        .cloned()
                        .collect::<BTreeSet<_>>()
                };
                assert_eq!(
                    without_n(&used),
                    without_n(&allowed),
                    "{lang}: {key} drops a placeholder English has"
                );
            }
        }
        for b in bases.iter().filter(|b| !texts.contains_key(**b)) {
            for form in &forms {
                assert!(
                    texts.contains_key(&format!("{b}.{form}")),
                    "{lang}: {b}.{form} is missing"
                );
            }
        }
    }
}

/// Keys kept in consts and tables (`const TITLE: &str = "make.title"`) are looked up later, so any
/// literal that starts with a catalogue's area and reads like a key must be one too.
fn held(code: &str, en: &BTreeMap<String, String>) -> BTreeSet<String> {
    let areas: BTreeSet<&str> = en
        .keys()
        .filter_map(|k| k.split_once('.').map(|(area, _)| area))
        .filter(|area| *area != "lang")
        .collect();
    let mut found = BTreeSet::new();
    for piece in code.split('"').skip(1).step_by(2) {
        let Some((area, rest)) = piece.split_once('.') else {
            continue;
        };
        let keylike = !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.');
        if keylike && areas.contains(area) {
            found.insert(piece.to_owned());
        }
    }
    found
}

#[test]
fn every_text_the_window_asks_for_exists_and_every_text_is_used() {
    let en = catalogue(LANGUAGES[0].catalogue);
    let code = code();
    for key in held(&code, &en) {
        assert!(
            en.contains_key(&key) || en.contains_key(&format!("{key}.other")),
            "the window holds the key {key}, which en.json lacks"
        );
    }
    for (key, counted) in asked(&code) {
        if counted {
            assert!(
                en.contains_key(&format!("{key}.other")),
                "trn asks for {key}, which has no `.other`"
            );
        } else {
            assert!(
                en.contains_key(&key),
                "the window asks for {key}, which en.json lacks"
            );
        }
    }
    let unused: BTreeSet<&str> = en
        .keys()
        .map(|k| base(k))
        .filter(|k| !k.starts_with("lang."))
        .filter(|k| !code.contains(&format!("\"{k}\"")))
        .collect();
    assert!(unused.is_empty(), "keys the window never uses: {unused:?}");
}

#[test]
fn romanian_counts_take_the_three_forms() {
    let ro = index_of("ro");
    let rule = LANGUAGES[ro].plural;
    let forms: Vec<_> = [0, 1, 2, 19, 20, 100, 101, 119, 120]
        .into_iter()
        .map(rule)
        .collect();
    assert_eq!(
        forms,
        [
            "few", "one", "few", "few", "other", "other", "few", "few", "other"
        ]
    );
}

#[test]
fn a_text_is_filled_in_the_language_asked_for() {
    let ro = index_of("ro");
    assert_eq!(index_of("xx"), 0, "an unknown language is English");
    assert_eq!(lookup(ro, "lang.name"), "Română");
    // Picked by the Romanian rule and filled; no global state, so tests on other threads are not
    // disturbed.
    let files = |n| counted(ro, "files.count", n, &[("count", &3)]);
    assert_eq!(files(1), "3 din 1 fișier");
    assert_eq!(files(2), "3 din 2 fișiere");
    assert_eq!(files(20), "3 din 20 de fișiere");
    choose(ro);
    assert_eq!(crate::make::format::bytes(29_884_416_000), "29,9 GB");
    assert_eq!(tenths(15), "1,5");
    choose(0);
    // A value is put in as it is, even one that looks like another placeholder.
    let hostile = fill("{a} and {b}", &[("a", &"{b}"), ("b", &"x")]);
    assert_eq!(hostile, "{b} and x");
    assert_eq!(fill("{ {a} {unknown}", &[("a", &1)]), "{ 1 {unknown}");
}
