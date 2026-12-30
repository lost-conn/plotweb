//! The copy `boot_state` takes before a build with another metadata schema opens the
//! stores (`plotweb_server::schema_backup`).

use crate::common;

use common::TestApp;
use plotweb_server::{backup, f6, schema_backup};

fn copies(app: &TestApp) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(app.backup_root())
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(schema_backup::PREFIX))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_store_another_schema_opened_is_copied_once_before_it_is_opened() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    let book = app.create_book("Alpha").await;
    app.boot(None).await;
    assert!(copies(&app).is_empty(), "this build's own store");

    let stamp = app.rhype_dir().join(schema_backup::STAMP);
    std::fs::remove_file(&stamp).unwrap(); // As a build from before the stamp leaves it.
    app.boot(None).await;
    let taken = copies(&app);
    assert_eq!(taken.len(), 1, "{taken:?}");
    for part in ["crdt", "rhypedb", "sqlite", "MANIFEST.json"] {
        assert!(taken[0].join(part).exists(), "{part}");
    }
    assert!(!taken[0].join("rhypedb").join(schema_backup::STAMP).exists());
    app.boot(None).await;
    assert_eq!(copies(&app), taken, "once");
    assert_eq!(app.get(&format!("/api/books/{book}")).await.json["title"], "Alpha");

    // A store another build stamped.
    std::fs::write(&stamp, "another schema").unwrap();
    app.boot(None).await;
    assert_eq!(copies(&app).len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_room_for_the_copy_the_server_does_not_start_and_touches_nothing() {
    let mut app = TestApp::new().await;
    app.register("author", "password123").await;
    app.boot(None).await;
    let (db, books, rhype, crdt, root) = (
        app.db_url().to_string(),
        app.book_dir().clone(),
        app.rhype_dir().clone(),
        app.crdt_dir().clone(),
        app.backup_root().clone(),
    );
    std::fs::remove_file(rhype.join(schema_backup::STAMP)).unwrap();
    let before = backup::tree_size(&rhype);

    let opts = f6::Options { reserve_bytes: u64::MAX, ..f6::Options::new(root) };
    let rhype_dir = rhype.clone();
    let boot = tokio::spawn(async move {
        plotweb_server::boot_state(&db, books, rhype_dir, crdt, None, &opts).await;
    });
    assert!(boot.await.expect_err("refused").is_panic());
    assert_eq!(backup::tree_size(&rhype), before);
    assert!(!rhype.join(schema_backup::STAMP).exists());
    assert!(copies(&app).is_empty());
}
