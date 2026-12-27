// SPDX-License-Identifier: Apache-2.0
//! OpenAPI component names are type names: `utoipa` keys `components.schemas` by the bare struct
//! or enum name, so two `ToSchema` types with the same name in different crates silently overwrite
//! each other and the document describes one of them under both uses (the contract harness then
//! rejects correct answers — or, worse, accepts wrong ones). Every `ToSchema` type of Ever Ops's own
//! crates must have a unique name. Known-bad control: the scanner finds a planted duplicate.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// `(name, where)` of every `pub` struct / enum whose derive list names `ToSchema`.
fn schema_types(source: &str, file: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut derives_schema = false;
    for line in source.lines() {
        let l = line.trim();
        if l.starts_with("#[derive(") {
            derives_schema = l.contains("ToSchema");
            continue;
        }
        if l.starts_with("#[") || l.starts_with("///") || l.starts_with("//") {
            continue;
        }
        if derives_schema {
            let rest = l
                .trim_start_matches("pub(crate) ")
                .trim_start_matches("pub ");
            for kw in ["struct ", "enum "] {
                if let Some(after) = rest.strip_prefix(kw) {
                    let name: String = after
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    out.push((name, file.to_owned()));
                }
            }
        }
        derives_schema = false;
    }
    out
}

fn duplicates(types: &[(String, String)]) -> BTreeMap<String, Vec<String>> {
    let mut by_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (n, f) in types {
        by_name.entry(n.clone()).or_default().push(f.clone());
    }
    by_name.retain(|_, files| files.len() > 1);
    by_name
}

#[test]
fn every_schema_name_is_unique() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    rust_files(&crates, &mut files);
    let mut types = Vec::new();
    for f in &files {
        let src = std::fs::read_to_string(f).unwrap_or_default();
        types.extend(schema_types(&src, &f.display().to_string()));
    }
    assert!(
        types.len() > 50,
        "the scan found only {} ToSchema types — green by absence",
        types.len()
    );
    let dups = duplicates(&types);
    assert!(
        dups.is_empty(),
        "ToSchema names collide (one overwrites the other in /v1/openapi.json): {dups:?}"
    );

    // Known-bad control: a planted duplicate is found.
    let planted = "#[derive(Debug, Serialize, ToSchema)]\npub struct Requested {\n}\n";
    let mut with = types.clone();
    with.extend(schema_types(planted, "a.rs"));
    with.extend(schema_types(planted, "b.rs"));
    assert_eq!(
        duplicates(&with).keys().cloned().collect::<Vec<_>>(),
        vec!["Requested".to_owned()]
    );
}
