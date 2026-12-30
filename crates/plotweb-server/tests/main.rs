//! The server's integration tests, linked as one binary: each file beside this one is a
//! module of it. One binary per file meant some forty links of about 200 MB each.
//!
//! A new file is declared here, or it does not run ([`every_file_here_is_run`] looks).
//! `cargo test -p plotweb-server --test server mcp::` runs one file's tests.
//!
//! `projects_boot.rs` and `switches_boot.rs` set environment variables, which belong to the
//! whole process, so each stays a binary of its own (`[[test]]` in `Cargo.toml`).

mod common;

mod api_tokens;
mod apply;
mod auth;
mod backfill;
mod beta;
mod beta_anchors;
mod beta_delete;
mod beta_downloads;
mod beta_frozen;
mod beta_limits;
mod binder;
mod books;
mod calendar;
mod canonical_first;
mod canonical_reads;
mod chapters;
mod checkpoint_history;
mod cutover;
mod damaged_body;
mod deploy_lockfiles;
mod devices;
mod dictionary;
mod manuscripts;
mod mcp;
mod mirror;
mod native;
mod note_index;
mod notes;
mod owners;
mod project_cards;
mod project_push;
mod projects;
mod reader_pages;
mod reconcile;
mod reports;
mod schema_backup;
mod security_regressions;
mod session_renewal;
mod shadow;
mod span_rule;
mod stop_writing_git;
mod structure;
mod sync;
mod text_marks;
mod tree_surfaces;
mod write_durability;

/// The files of this directory that are test binaries of their own.
const OWN_BINARY: [&str; 2] = ["projects_boot", "switches_boot"];

/// `autotests` is off, so cargo says nothing about a file that nobody declares.
#[test]
fn every_file_here_is_run() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let declared = include_str!("main.rs");
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    for entry in std::fs::read_dir(dir.join("tests")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap();
        if name == "main" {
            continue;
        }
        let run = if OWN_BINARY.contains(&name) {
            manifest.lines().any(|l| l == format!("path = \"tests/{name}.rs\""))
        } else {
            declared.lines().any(|l| l == format!("mod {name};"))
        };
        assert!(run, "tests/{name}.rs is not run: declare it in tests/main.rs");
    }
}
