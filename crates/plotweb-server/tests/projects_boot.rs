//! `boot_state`'s wiring of the pre-projects backup (phase P, P4) to
//! `PLOTWEB_PROJECTS_BOOKS`, through the real environment variable. Its own test binary
//! with one test, because it sets a process-wide variable.

mod common;

use common::TestApp;
use plotweb_server::projects::backup as pre_projects;

fn dirs(app: &TestApp) -> Vec<std::path::PathBuf> {
    let mut out: Vec<_> = std::fs::read_dir(app.backup_root())
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let name = p.file_name().unwrap().to_string_lossy().to_string();
                    name.starts_with(pre_projects::PREFIX) && !name.ends_with(".partial")
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// Puts the variable back as it was when dropped, even if an assertion fails.
struct RestoreEnv(Option<std::ffi::OsString>);

impl Drop for RestoreEnv {
    fn drop(&mut self) {
        // SAFETY: as in `set_flag`.
        unsafe {
            match &self.0 {
                Some(v) => std::env::set_var(plotweb_server::projects::ENV, v),
                None => std::env::remove_var(plotweb_server::projects::ENV),
            }
        }
    }
}

fn set_flag(value: &str) {
    // SAFETY: this binary runs this one test; nothing else reads the environment
    // concurrently.
    unsafe { std::env::set_var(plotweb_server::projects::ENV, value) };
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn boot_state_takes_the_backup_for_what_the_variable_flags() {
    if common::projects_everywhere() {
        // That mode flags (and projects) every book as it is made: nothing to back up.
        return;
    }
    let _restore = RestoreEnv(std::env::var_os(plotweb_server::projects::ENV));
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let book = app.create_book("Canary").await;
    app.create_chapter(&book, "One").await;
    let other = app.create_book("Later").await;

    // Nothing flagged (`off`, here or in an `@file`): nothing taken.
    set_flag("off");
    app.boot(None).await;
    std::fs::create_dir_all(app.backup_root()).unwrap();
    let file = app.backup_root().join("flag-file");
    std::fs::write(&file, "off").unwrap();
    set_flag(&format!("@{}", file.display()));
    app.boot(None).await;
    assert!(dirs(&app).is_empty());
    assert!(!pre_projects::marker_path(app.backup_root()).exists());

    // The canary: a full backup covering it, recorded on the state.
    set_flag(&book);
    app.boot(None).await;
    let first = dirs(&app);
    assert_eq!(first.len(), 1, "{first:?}");
    let coverage = app.state().projects.coverage();
    assert!(coverage.covers(&book) && !coverage.covers(&other), "{coverage:?}");
    assert_eq!(coverage.backups[0].scope, "full");
    assert!(first[0].join("sqlite").is_dir() && first[0].join("rhypedb").is_dir());
    let boot = app.boot_projects().await;
    assert_eq!(boot.created, 1, "{boot:?}");
    app.boot(None).await;
    assert_eq!(dirs(&app), first, "covered: none taken");

    // `*`: the other book is not covered: a fresh backup before its project.
    set_flag("*");
    app.boot(None).await;
    assert_eq!(dirs(&app).len(), 2);
    assert!(app.state().projects.coverage().covers(&other));
}
