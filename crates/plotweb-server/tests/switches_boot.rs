//! What `PLOTWEB_CUTOVER_BOOKS`, `PLOTWEB_PROJECTS_BOOKS` and `PLOTWEB_BINDER_BOOKS` do
//! when unset, empty, a list or `off` (phase P, P7d; `docs/phase-p7-binder.md` §9),
//! through `boot_state` and the real environment, as a deploy runs it. Its own test binary
//! with one test, because it sets process-wide variables.

mod common;

use common::TestApp;
use plotweb_server::{f6, projects::backup};
use serde_json::{json, Value};

const CLIENT: &str = "schema=4; version=test; platform=test; device=test-device";
const CUTOVER: &str = "PLOTWEB_CUTOVER_BOOKS";
const PROJECTS: &str = plotweb_server::projects::ENV;
const BINDER: &str = plotweb_server::binder::ENV;

fn set(var: &str, value: Option<&str>) {
    // SAFETY: this binary runs this one test; nothing else reads the environment
    // concurrently.
    unsafe {
        match value {
            Some(v) => std::env::set_var(var, v),
            None => std::env::remove_var(var),
        }
    }
}

/// Make a directory unreadable, or readable again so that it can be removed.
fn readable(dir: &std::path::Path, yes: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(if yes { 0o755 } else { 0 })).unwrap();
    }
    #[cfg(not(unix))]
    let _ = (dir, yes);
}

/// Boot as `main` does: `boot_state` with the options the environment gives, then the
/// boot passes.
async fn deploy(app: &mut TestApp) {
    let opts = f6::Options { backup_root: app.backup_root().clone(), ..f6::Options::from_env(app.book_dir()) };
    app.boot_as_deployed(Some(opts)).await;
    app.boot_projects().await;
    plotweb_server::binder::log_boot(app.state()).await;
}

fn full_backups(app: &TestApp) -> Vec<Vec<String>> {
    app.state().binder.coverage().backups.iter().filter(|m| m.scope == "full").map(|m| m.covers.clone()).collect()
}

/// `(model, binder)` as REST tells the client.
async fn kind(app: &mut TestApp, book: &str) -> (Value, Value) {
    // Reading the chapters decides the book's document, as opening it does.
    app.get(&format!("/api/books/{book}/chapters")).await;
    let json = app.get(&format!("/api/books/{book}")).await.json;
    (json["model"].clone(), json["binder"].clone())
}

const WITH: fn() -> (Value, Value) = || (json!("project"), json!(true));
const WITHOUT: fn() -> (Value, Value) = || (Value::Null, Value::Null);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_value_does_what_the_table_says() {
    if common::projects_everywhere() {
        // The variables are what is under test; that mode sets the flags behind them.
        return;
    }
    for var in [CUTOVER, PROJECTS, BINDER, "PLOTWEB_F6"] {
        set(var, None);
    }

    // ── Nothing set, nothing stored: everything is on from the first boot ──
    let mut app = TestApp::undeployed();
    deploy(&mut app).await;
    assert!(!app.state().git_is_live(), "a new server never starts writing git");
    app.set_client(Some(CLIENT));
    app.register("author", "password123").await;
    let a = app.create_book("Alpha").await;
    assert_eq!(kind(&mut app, &a).await, WITH());
    assert!(app.state().binder.coverage().covers(&a), "backed up first, even here");
    // The next boot finds the marker and the project, and takes no full backup again.
    deploy(&mut app).await;
    assert!(!app.state().git_is_live());
    assert_eq!(kind(&mut app, &a).await, WITH());
    assert!(full_backups(&app).is_empty(), "covered by its own");

    // ── `off`: the rollback, spelled out ──
    set(PROJECTS, Some("off"));
    let b = {
        deploy(&mut app).await;
        app.create_book("Beta").await
    };
    assert_eq!(kind(&mut app, &a).await, WITHOUT());
    assert_eq!(kind(&mut app, &b).await, WITHOUT());

    // ── Production's shape: every book a project, a binder list naming some of them ──
    set(PROJECTS, Some("*"));
    set(BINDER, Some("off"));
    deploy(&mut app).await;
    assert_eq!(kind(&mut app, &b).await, (json!("project"), Value::Null), "project-backed, no binder yet");
    set(BINDER, Some(&a));
    deploy(&mut app).await;
    assert_eq!(full_backups(&app), [["*"]], "B was covered by none: a full backup before it is switched");
    assert_eq!(kind(&mut app, &a).await, WITH());
    assert_eq!(kind(&mut app, &b).await, WITH(), "the list is not a limit");
    // Empty is the same as unset, for both.
    set(PROJECTS, Some(""));
    set(BINDER, Some(" "));
    deploy(&mut app).await;
    assert_eq!(kind(&mut app, &b).await, WITH());
    assert_eq!(full_backups(&app).len(), 1, "everything is covered");

    // ── A projects list is still a limit ──
    set(PROJECTS, Some(&a));
    deploy(&mut app).await;
    assert_eq!(kind(&mut app, &a).await, WITH());
    assert_eq!(kind(&mut app, &b).await, WITHOUT());

    // ── A mistake in either is ignored: alone it is as if the variable were unset ──
    set(PROJECTS, Some("'offf'"));
    set(BINDER, Some("of"));
    deploy(&mut app).await;
    assert_eq!(kind(&mut app, &a).await, WITH());
    assert_eq!(kind(&mut app, &b).await, WITH(), "nothing was rolled back or taken away");
    // Quotes are not a mistake.
    set(PROJECTS, Some(&format!("\"{a}\"")));
    deploy(&mut app).await;
    assert_eq!(kind(&mut app, &a).await, WITH());
    assert_eq!(kind(&mut app, &b).await, WITHOUT());

    // ── A fresh volume's `lost+found` is not data ──
    for var in [PROJECTS, BINDER] {
        set(var, None);
    }
    let mut mounted = TestApp::undeployed();
    // Root's, as it is on a real one: it must not stop the first backup either.
    let theirs = [mounted.book_dir(), mounted.crdt_dir()].map(|d| d.join("lost+found"));
    for dir in &theirs {
        std::fs::create_dir_all(dir).unwrap();
        readable(dir, false);
    }
    deploy(&mut mounted).await;
    let live = mounted.state().git_is_live();
    for dir in &theirs {
        readable(dir, true);
    }
    assert!(!live, "still a new server");

    // ── A server with data that was never cut over stays as it was ──
    for var in [PROJECTS, BINDER] {
        set(var, None);
    }
    let mut old = TestApp::new().await;
    old.set_client(Some(CLIENT));
    old.register("author", "password123").await;
    let c = old.create_book("Gamma").await;
    deploy(&mut old).await;
    assert!(old.state().git_is_live(), "never frozen over possibly stale copies");
    assert_eq!(kind(&mut old, &c).await, WITHOUT());
    assert!(!backup::marker_path(old.backup_root()).exists(), "nothing can be switched, nothing is copied");
    assert!(old.state().binder.coverage().backups.is_empty());
    // Asked for, it is cut over, made a project and switched on in one boot.
    set(CUTOVER, Some("*"));
    deploy(&mut old).await;
    assert!(!old.state().git_is_live());
    assert_eq!(kind(&mut old, &c).await, WITH());
    set(CUTOVER, None);
}
