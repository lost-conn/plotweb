use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;

pub async fn init_db() -> SqlitePool {
    let db_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite:plotweb.db".into());
    init_db_with(&db_url).await
}

/// Like [`init_db`] but with an explicit connection URL. Used by integration
/// tests pointing at a tempdir SQLite file.
pub async fn init_db_with(db_url: &str) -> SqlitePool {
    let options = SqliteConnectOptions::from_str(db_url)
        .expect("invalid DATABASE_URL")
        .create_if_missing(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        .foreign_keys(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .expect("failed to connect to database");

    // Run migrations
    let migration_sql = include_str!("../../../migrations/001_initial.sql");
    sqlx::raw_sql(migration_sql)
        .execute(&pool)
        .await
        .expect("failed to run migrations");

    let migration_002 = include_str!("../../../migrations/002_book_font_settings.sql");
    sqlx::raw_sql(migration_002).execute(&pool).await.ok(); // .ok() = idempotent

    let migration_004 = include_str!("../../../migrations/004_beta_readers.sql");
    sqlx::raw_sql(migration_004).execute(&pool).await.ok();

    let migration_005 = include_str!("../../../migrations/005_beta_pinned_commit.sql");
    sqlx::raw_sql(migration_005).execute(&pool).await.ok();

    let migration_006 = include_str!("../../../migrations/006_beta_link_user.sql");
    sqlx::raw_sql(migration_006).execute(&pool).await.ok();

    // Unlike the ALTERs above, 007 cannot fail on a second run (`IF NOT EXISTS`), so a
    // failure here is real and is reported: the devices list would otherwise be
    // silently empty, which P4's "every device updated" check must not mistake for
    // "nothing to update".
    let migration_007 = include_str!("../../../migrations/007_client_devices.sql");
    if let Err(e) = sqlx::raw_sql(migration_007).execute(&pool).await {
        eprintln!("Warning: migration 007 (client_devices) failed: {e}");
    }

    let migration_008 = include_str!("../../../migrations/008_reports.sql");
    if let Err(e) = sqlx::raw_sql(migration_008).execute(&pool).await {
        eprintln!("Warning: migration 008 (reports) failed: {e}");
    }

    // Without it no beta link allows downloads (`beta_downloads::allowed`).
    let migration_009 = include_str!("../../../migrations/009_beta_downloads.sql");
    if let Err(e) = sqlx::raw_sql(migration_009).execute(&pool).await {
        eprintln!("Warning: migration 009 (beta_link_downloads) failed: {e}");
    }

    // Without it every beta link goes by its count (`beta_limits::of`).
    let migration_010 = include_str!("../../../migrations/010_beta_link_limits.sql");
    if let Err(e) = sqlx::raw_sql(migration_010).execute(&pool).await {
        eprintln!("Warning: migration 010 (beta_link_limits) failed: {e}");
    }

    // Without it a comment's quote is searched for (`beta_anchors`).
    let migration_011 = include_str!("../../../migrations/011_beta_feedback_anchors.sql");
    if let Err(e) = sqlx::raw_sql(migration_011).execute(&pool).await {
        eprintln!("Warning: migration 011 (beta_feedback_anchors) failed: {e}");
    }

    pool
}

/// Run migration 003 — must be called AFTER data migration to git.
/// Only runs if the old `books` schema still has columns that were removed
/// (e.g. `description`). Skips if already migrated to avoid DROP CASCADE
/// destroying beta_reader_links and related tables.
/// Whether `books` still carries the pre-003 schema.
///
/// `description` is the witness: migration 003 slims the table down to an ownership
/// index and drops it along with the content columns. Anything that reads the legacy
/// shape has to ask first — on a database that has already been through 003 the query
/// cannot even parse, and a migration that reports failure on every single boot is
/// indistinguishable from one that has genuinely broken.
pub async fn has_legacy_books_schema(pool: &SqlitePool) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM pragma_table_info('books') WHERE name = 'description'",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(0)
        > 0
}

pub async fn run_migration_003(pool: &SqlitePool) {
    if has_legacy_books_schema(pool).await {
        let migration_003 = include_str!("../../../migrations/003_git_migration.sql");
        sqlx::raw_sql(migration_003)
            .execute(pool)
            .await
            .expect("failed to run migration 003");
    }
}
