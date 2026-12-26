use std::future::IntoFuture;
use std::path::PathBuf;

use axum::Router;
use tower_http::services::{ServeDir, ServeFile};

use plotweb_server::email::EmailService;
use plotweb_server::{api_router, boot_state, session_layer, with_sessions};

/// Refuse a command-line tool that writes git or rebuilds the canonical store from it,
/// once git is a frozen archive (phase F, F6). Returns whether to go on.
fn allowed_while_frozen(tool: &str) -> bool {
    let data_dir = std::env::var("DATA_DIR").unwrap_or_else(|_| "data/books".into());
    if plotweb_server::f6::is_frozen_on_disk(std::path::Path::new(&data_dir)) {
        eprintln!(
            "{tool}: refused. Git is a frozen archive (the F6 marker exists in {}), so it is \
             no copy of the current books to compare against, rebuild from or write to. The \
             canonical store is the only live copy.",
            plotweb_server::f6::default_backup_root(std::path::Path::new(&data_dir)).display()
        );
        return false;
    }
    true
}

#[tokio::main]
async fn main() {
    // Subcommand dispatch. With no args (or an unknown first arg) we run the server,
    // exactly as before. `audit-migration` runs the read-only migration dry-run and
    // exits without ever starting the server or writing anything.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("audit-migration") {
        // Optional `--json <path>` for a machine-readable report.
        let json_path = args
            .iter()
            .position(|a| a == "--json")
            .and_then(|i| args.get(i + 1))
            .cloned();
        plotweb_server::audit::run(json_path).await;
        return;
    }
    // `backfill-migration` runs the lock-free canonical Automerge backfill (Phase C):
    // it WRITES a snapshot blob per clean document into `PLOTWEB_CRDT_DIR` and exits
    // without starting the server. Additive + reversible (only the CRDT store is
    // written); git and rhypedb are read-only.
    if args.get(1).map(String::as_str) == Some("backfill-migration") {
        if allowed_while_frozen("backfill-migration") {
            plotweb_server::backfill::run().await;
        }
        return;
    }
    // `shadow-report` (migration phase D) compares the canonical store against git and
    // exits. Read-only and lock-free, like the audit — safe against production.
    if args.get(1).map(String::as_str) == Some("shadow-report") {
        if allowed_while_frozen("shadow-report") {
            plotweb_server::shadow::run().await;
        }
        return;
    }
    // `reconcile --prefer git|crdt [--dry-run]` resolves documents the shadow pass
    // reports as diverged. Writes — to the canonical store, to git, or (dry run)
    // neither — so it takes an explicit direction rather than guessing.
    if args.get(1).map(String::as_str) == Some("reconcile") {
        if !allowed_while_frozen("reconcile") {
            return;
        }
        let prefer = args
            .iter()
            .position(|a| a == "--prefer")
            .and_then(|i| args.get(i + 1))
            .and_then(|s| plotweb_server::reconcile::Prefer::parse(s));
        let Some(prefer) = prefer else {
            eprintln!("reconcile: --prefer git|crdt is required (which copy is correct?)");
            return;
        };
        let dry_run = args.iter().any(|a| a == "--dry-run");
        plotweb_server::reconcile::run(prefer, dry_run).await;
        return;
    }

    // `quarantine list` / `quarantine show <doc_id> <epoch>` reach the copies a rebuild
    // set aside. Read-only. Without this the bytes are kept but unreachable, which is
    // only marginally better than not keeping them.
    if args.get(1).map(String::as_str) == Some("quarantine") {
        plotweb_server::quarantine::run(args.get(2).map(String::as_str), &args[3..]).await;
        return;
    }

    let db_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite:plotweb.db".into());
    let data_dir = std::env::var("DATA_DIR").unwrap_or_else(|_| "data/books".into());
    let rhype_dir = std::env::var("RHYPEDB_DATA_DIR").unwrap_or_else(|_| "data/rhypedb".into());
    let crdt_dir = std::env::var("PLOTWEB_CRDT_DIR")
        .unwrap_or_else(|_| plotweb_server::sync::DEFAULT_CRDT_DIR.into());

    // Listen first. Until boot finishes `/health` answers 200 and everything else 503,
    // so a long F6 backup below cannot get the container restarted by the platform's
    // health check (and restarted again, mid-backup, every time) — see `BootGate`.
    let addr = "0.0.0.0:3000";
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    println!("PlotWeb server listening on http://{addr} (starting up: only /health answers yet)");
    let gate = plotweb_server::BootGate::new();
    let serving = tokio::spawn(axum::serve(listener, gate.router()).into_future());

    // Phase F, F6: decide whether git is still written, and take the one-time backup
    // that freezes it if that is due — before any store is opened or any pass starts.
    let f6_options = plotweb_server::f6::Options::from_env(std::path::Path::new(&data_dir));
    let state = boot_state(
        &db_url,
        PathBuf::from(&data_dir),
        &rhype_dir,
        PathBuf::from(&crdt_dir),
        EmailService::from_env(),
        &f6_options,
    )
    .await;
    let git_frozen = !state.git_is_live();

    // Phase P: the books PLOTWEB_PROJECTS_BOOKS flags (every book unless it says
    // otherwise) get their project document now (P2; only once the pre-projects backup taken in `boot_state` completed, P4), or are
    // caught up with edits made on `book:` during a rollback; and every unflagged book
    // whose project holds structure edits `book:` lacks has them folded back into `book:`
    // (P4: setting the flag to `off` and restarting rolls back every book `book:` can
    // show whole). All of it before anything is served, so every repair, catch-up, fold-back and refusal is in
    // the deploy log and decided before any request.
    if state.cutover.is_empty() {
        println!(
            "[projects] no books are project-backed: git is still live and no book is cut over (see the \
             [f6] lines above). This build shows every book read-only until PLOTWEB_CUTOVER_BOOKS=* is set."
        );
    } else if state.projects.is_off() {
        println!(
            "[projects] no books are project-backed (PLOTWEB_PROJECTS_BOOKS is off: the rollback). \
             This build shows such a book read-only."
        );
    } else {
        println!("[projects] project-backed books: {}", state.projects.describe());
    }
    plotweb_server::projects::boot(&state).await;
    // Phase P, P7a: which books have the binder switched on (PLOTWEB_BINDER_BOOKS; the
    // pre-binder backup was taken in `boot_state`), and §3.2's guard: a book that is no
    // longer flat keeps its binder. The client gate (schema 4) and `Book::binder` read it.
    plotweb_server::binder::log_boot(&state).await;
    // Every body document belongs to exactly one book: record the owner of every body
    // each book names (books oldest first; a body two books name stays with the first,
    // logged). Idempotent; never fails the boot. See `owners`.
    plotweb_server::owners::backfill(&state).await;
    // Who may read the reports users send (PLOTWEB_INBOX_ACCOUNTS).
    plotweb_server::reports::log_boot(&state).await;

    // Read-only: what migrating every book would do, without writing anything.
    if plotweb_server::projects::audit_requested() {
        let audit_state = state.clone();
        tokio::spawn(async move {
            plotweb_server::projects::audit(&audit_state).await;
        });
    }

    // Handles for the boot-time migration hooks below. Cloned before `api_router`
    // consumes the state — the `user:` backfill pass reuses the server's own rhypedb
    // handle (rhypedb is single-writer, so an in-process share is the only way to run
    // it without stopping the server).
    let boot_rhype = state.rhype.clone();
    let boot_books = state.books.clone();
    let state_cutover = state.cutover.clone();
    let mirror_state = state.clone();
    let times_state = state.clone();
    let beta_state = state.clone();
    let history_state = state.clone();
    let links_state = state.clone();
    let limits_state = state.clone();
    let anchors_state = state.clone();
    let history_boot_state = state.clone();

    // Static files — serve the built frontend, with SPA fallback to index.html
    let dist_path = std::env::var("DIST_DIR").unwrap_or_else(|_| "../plotweb-web/dist".into());
    let index_path = format!("{}/index.html", dist_path);
    let serve_dir = ServeDir::new(&dist_path).not_found_service(ServeFile::new(&index_path));

    let db = state.db.clone();
    let session = session_layer(db.clone()).await;
    let app = with_sessions(
        Router::new().merge(api_router(state)).fallback_service(serve_dir),
        session,
        db,
    );

    // Say which books read from the canonical store. Without this the only way to
    // confirm a cutover took effect is to read a chapter and infer it.
    if git_frozen {
        println!(
            "[f6] git is a frozen, read-only archive: no mirror, no git writes; every book \
             reads and writes the canonical store"
        );
        if let Ok(list) = std::env::var("PLOTWEB_CUTOVER_BOOKS")
            && list.trim() != "*"
        {
            println!("[f6] PLOTWEB_CUTOVER_BOOKS={list:?} is ignored: every book is cut over");
        }
    } else if state_cutover.is_empty() {
        println!("[cutover] no books cut over (PLOTWEB_CUTOVER_BOOKS unset)");
    } else if state_cutover.is_all() {
        println!("[cutover] EVERY book reads from the canonical store (PLOTWEB_CUTOVER_BOOKS=*)");
    } else {
        for book_id in state_cutover.book_ids() {
            println!("[cutover] book {book_id} reads from the canonical store");
        }
    }

    // Sync writes to a cut-over book move the canonical copy without touching git.
    // This pass carries them across, debounced, so version history, export and the
    // beta-reader views keep seeing current content — and so the cutover flag stays a
    // real rollback. Idle books cost nothing; see `mirror`'s module docs.
    // Not once git is frozen (F6): there is nothing left to mirror into.
    if !git_frozen {
        tokio::spawn(plotweb_server::mirror::run(mirror_state));
    }

    // F3: copy git's document timestamps into any canonical manifest that predates
    // them, while git still holds them. Idempotent; reads fall back to git meanwhile.
    tokio::spawn(plotweb_server::doc_times::run_boot(times_state));

    // F4: give every link pinned to a git commit a frozen copy of it, while git still
    // holds the commit. Idempotent; pinned reads fall back to git until it has run.
    tokio::spawn(plotweb_server::beta_frozen::run_boot(beta_state));

    // F5: version history is checkpoints of the canonical store. The pass records one
    // per book once it goes quiet after a change; the boot hook sets the history epoch
    // and checkpoints any book that moved while the in-memory queue was down (or sets a
    // baseline for one with no checkpoint yet). Idempotent.
    tokio::spawn(plotweb_server::checkpoint::run(history_state));
    tokio::spawn(plotweb_server::checkpoint::run_boot(history_boot_state));

    // A note's link index is derived from its text but stored in the project: derive it
    // again on the server once a note body goes quiet, so a device that stored the text
    // but lost the index (a reload within its save's delay) leaves no device without
    // the note's edges. Writes only an index that is out of step; see `note_index`.
    tokio::spawn(plotweb_server::note_index::run(links_state));

    // What is stored of how far each beta link reads follows the manuscript.
    tokio::spawn(plotweb_server::beta_limits::run(limits_state));

    // Comments from before their places were kept get one where there is one possible match.
    tokio::spawn(plotweb_server::beta_anchors::run_boot(anchors_state));

    // Boot is done: hand the listener over to the app.
    gate.open(app);
    println!("PlotWeb server running on http://{}", addr);

    // Opt-in boot-time migration content audit (env `PLOTWEB_AUDIT_ON_BOOT`).
    // Runs the lock-free, read-only content audit in the background — alongside
    // serving, no rhypedb lock, no writes — and logs the report to stdout so the
    // migration fidelity of production data can be reviewed via the platform logs
    // without stopping the server or copying its volume. Unset the flag afterward.
    let want_audit = std::env::var("PLOTWEB_AUDIT_ON_BOOT")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    if want_audit && git_frozen {
        println!("[f6] PLOTWEB_AUDIT_ON_BOOT is ignored: git is a frozen archive. Unset it.");
    } else if want_audit {
        let dd = data_dir.clone();
        tokio::spawn(async move {
            plotweb_server::audit::run_boot_audit(dd).await;
        });
    }

    // Opt-in boot-time migration passes. The backfill (env `PLOTWEB_BACKFILL_ON_BOOT`)
    // refreshes canonical documents from git; the shadow pass
    // (env `PLOTWEB_SHADOW_ON_BOOT`, phase D) compares them to git and reports.
    //
    // They run in ONE task, in that order, deliberately. Spawned separately they race:
    // the shadow pass reads documents the backfill is still rewriting, and the report
    // comes back a mix of refreshed and stale — not wrong exactly, but not evidence of
    // anything either. Sequencing them makes "refresh, then measure" a single boot
    // rather than two restarts.
    let want_backfill = std::env::var("PLOTWEB_BACKFILL_ON_BOOT")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let want_shadow = std::env::var("PLOTWEB_SHADOW_ON_BOOT")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    // `PLOTWEB_RECONCILE_ON_BOOT` used to run a reconcile here. It no longer does, and
    // the variable is refused loudly rather than ignored quietly.
    //
    // The `*_ON_BOOT` hooks exist so a read-only pass can run lock-free beside live
    // traffic — the audit and the shadow report are read-only, and that is why they are
    // safe to leave on. Reconcile is not: it rebuilds canonical documents and orphans
    // the history every connected device holds. On 2026-08-28 it did exactly that,
    // unattended, while a browser was open, and a writing session was lost the next day
    // as a consequence. A rebuild is a decision someone makes, watching the output —
    // `plotweb-server reconcile --prefer git|crdt`, with `--dry-run` first.
    if std::env::var("PLOTWEB_RECONCILE_ON_BOOT")
        .ok()
        .is_some_and(|v| !v.is_empty() && v != "0")
    {
        eprintln!(
            "[boot] PLOTWEB_RECONCILE_ON_BOOT is no longer honoured: a reconcile rebuilds \
             canonical documents and orphans connected devices, so it must be run \
             deliberately — `plotweb-server reconcile --prefer git|crdt [--dry-run]`. \
             Unset the variable to silence this."
        );
    }

    // Both compare against or rebuild from git, which once frozen (F6) is no copy of the
    // current books: the backfill would write git's old text over newer canonical
    // documents, and the shadow pass would report every edit since as a divergence.
    if git_frozen && (want_backfill || want_shadow) {
        println!(
            "[f6] PLOTWEB_BACKFILL_ON_BOOT / PLOTWEB_SHADOW_ON_BOOT are ignored: git is a \
             frozen archive. Unset them."
        );
    }
    let (want_backfill, want_shadow) = (want_backfill && !git_frozen, want_shadow && !git_frozen);
    if want_backfill || want_shadow {
        let dd = data_dir.clone();
        let cd = crdt_dir.clone();
        // What the shadow verdict means depends on whether the flag it talks about is
        // already on.
        let boot_cutover = plotweb_server::cutover::Cutover::from_env();
        tokio::spawn(async move {
            if want_backfill {
                plotweb_server::backfill::run_boot_backfill(
                    dd.clone(),
                    cd.clone(),
                    boot_rhype,
                    boot_books,
                )
                .await;
            }
            if want_shadow {
                plotweb_server::shadow::run_on_boot(dd, cd, &boot_cutover).await;
            }
        });
    }

    serving.await.unwrap().unwrap();
}
