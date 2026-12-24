//! Whether a beta link's reader may download the book, and how often.
//!
//! The setting is a row per link in SQLite (`migrations/009_beta_downloads.sql`), off
//! without one. What a download holds is decided where every reader route decides it
//! ([`crate::routes::export::reader_download`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::SqlitePool;

/// Whether `link_id`'s reader may download. An answer that cannot be read is no.
pub async fn allowed(db: &SqlitePool, link_id: &str) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM beta_link_downloads WHERE link_id = ?")
        .bind(link_id)
        .fetch_one(db)
        .await
        .inspect_err(|e| eprintln!("[beta] link {link_id}: whether it allows downloads: {e}"))
        .is_ok_and(|n| n > 0)
}

/// The links of `book_id` whose readers may download.
pub async fn allowed_in(db: &SqlitePool, book_id: &str) -> HashSet<String> {
    sqlx::query_scalar::<_, String>("SELECT link_id FROM beta_link_downloads WHERE book_id = ?")
        .bind(book_id)
        .fetch_all(db)
        .await
        .inspect_err(|e| eprintln!("[beta] book {book_id}: which links allow downloads: {e}"))
        .unwrap_or_default()
        .into_iter()
        .collect()
}

pub async fn set(db: &SqlitePool, book_id: &str, link_id: &str, allow: bool) -> Result<(), sqlx::Error> {
    if !allow {
        return forget(db, link_id).await;
    }
    sqlx::query("INSERT OR IGNORE INTO beta_link_downloads (link_id, book_id) VALUES (?, ?)")
        .bind(link_id)
        .bind(book_id)
        .execute(db)
        .await
        .map(|_| ())
}

/// Drop a link's row (turned off, or the link deleted).
pub async fn forget(db: &SqlitePool, link_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM beta_link_downloads WHERE link_id = ?").bind(link_id).execute(db).await.map(|_| ())
}

/// Drop the rows of every link of a deleted book.
pub async fn forget_book(db: &SqlitePool, book_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM beta_link_downloads WHERE book_id = ?").bind(book_id).execute(db).await.map(|_| ())
}

/// Downloads a link may start in [`WINDOW`].
pub const PER_WINDOW: usize = 5;
const WINDOW: Duration = Duration::from_secs(60);

/// Making a file costs far more than reading a page, and anyone holding the link may
/// ask: each link makes one at a time, and [`PER_WINDOW`] a minute. In memory only.
#[derive(Clone, Default)]
pub struct Limits(Arc<Mutex<HashMap<String, Recent>>>);

#[derive(Default)]
struct Recent {
    running: bool,
    started: VecDeque<Instant>,
}

/// A download being made; dropped when it is done.
pub struct Slot {
    limits: Limits,
    link_id: String,
}

impl Limits {
    /// Start a download for `link_id`; `None` when it has to wait.
    pub fn start(&self, link_id: &str) -> Option<Slot> {
        self.start_at(link_id, Instant::now())
    }

    fn start_at(&self, link_id: &str, now: Instant) -> Option<Slot> {
        let mut links = self.0.lock().unwrap_or_else(|e| e.into_inner());
        links.retain(|_, r| {
            r.started.retain(|t| now.duration_since(*t) < WINDOW);
            r.running || !r.started.is_empty()
        });
        let recent = links.entry(link_id.to_string()).or_default();
        if recent.running || recent.started.len() >= PER_WINDOW {
            return None;
        }
        recent.running = true;
        recent.started.push_back(now);
        Some(Slot { limits: self.clone(), link_id: link_id.to_string() })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut links = self.limits.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(recent) = links.get_mut(&self.link_id) {
            recent.running = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_makes_one_file_at_a_time_and_a_few_a_minute() {
        let limits = Limits::default();
        let t0 = Instant::now();
        let first = limits.start_at("a", t0).expect("the first");
        assert!(limits.start_at("a", t0).is_none(), "one at a time");
        assert!(limits.start_at("b", t0).is_some(), "another link is not held up");
        drop(first);
        for _ in 1..PER_WINDOW {
            drop(limits.start_at("a", t0).expect("within the limit"));
        }
        assert!(limits.start_at("a", t0).is_none(), "the minute's are used");
        assert!(limits.start_at("a", t0 + WINDOW).is_some(), "a minute later");
    }
}
