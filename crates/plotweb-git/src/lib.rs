pub mod book;
pub mod bundle;
pub mod chapter;
pub mod error;
pub mod migrate;
pub mod note;
pub mod repo;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use error::Result;
use plotweb_common::{ImportChapter, UpdateBookRequest, UpdateChapterRequest};
use tokio::sync::Mutex;

pub use book::BookData;
pub use chapter::ChapterData;
pub use note::NoteData;

pub struct BookStore {
    base_dir: PathBuf,
    locks: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Set once git is a frozen archive (phase F, F6). Every write method refuses with
    /// [`error::GitStoreError::ReadOnly`] before touching disk; reads are unaffected.
    /// The server also stops *calling* the writes in that mode — this is the backstop
    /// that makes a missed call site an error in the log rather than a commit.
    read_only: AtomicBool,
}

impl BookStore {
    pub fn base_dir(&self) -> &PathBuf {
        &self.base_dir
    }

    pub fn new(base_dir: PathBuf) -> Self {
        std::fs::create_dir_all(&base_dir).ok();
        Self {
            base_dir,
            locks: std::sync::Mutex::new(HashMap::new()),
            read_only: AtomicBool::new(false),
        }
    }

    /// Make this store a read-only archive: from now on every write refuses. There is
    /// deliberately no way back — a frozen store stays frozen for the process's life.
    pub fn freeze(&self) {
        self.read_only.store(true, Ordering::SeqCst);
    }

    /// Whether [`Self::freeze`] has been called.
    pub fn is_frozen(&self) -> bool {
        self.read_only.load(Ordering::SeqCst)
    }

    fn writable(&self) -> Result<()> {
        if self.is_frozen() {
            Err(error::GitStoreError::ReadOnly)
        } else {
            Ok(())
        }
    }

    /// Whether this book has a manuscript repository at all. A book created after git
    /// was frozen (phase F, F6) has none, and so has no archive.
    pub fn has_repo(&self, book_id: &str) -> bool {
        bundle::is_repo(&book::manuscript_dir(&self.base_dir, book_id))
    }

    /// Get or create a lock by key.
    fn lock_for(&self, key: &str) -> Arc<Mutex<()>> {
        let mut locks = self.locks.lock().unwrap();
        locks
            .entry(key.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// Lock for manuscript (book metadata + chapters) operations.
    fn manuscript_lock(&self, book_id: &str) -> Arc<Mutex<()>> {
        self.lock_for(&format!("m:{}", book_id))
    }

    /// Lock for notes operations.
    fn notes_lock(&self, book_id: &str) -> Arc<Mutex<()>> {
        self.lock_for(&format!("n:{}", book_id))
    }

    // ── Books ──

    pub async fn create_book(
        &self,
        book_id: &str,
        title: &str,
        description: &str,
        created_at: &str,
    ) -> Result<()> {
        self.writable()?;
        let lock = self.manuscript_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let title = title.to_string();
        let desc = description.to_string();
        let created = created_at.to_string();
        tokio::task::spawn_blocking(move || {
            book::create_book(&base, &book_id, &title, &desc, &created)
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn book_word_count(&self, book_id: &str) -> u64 {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        tokio::task::spawn_blocking(move || chapter::book_word_count(&base, &book_id))
            .await
            .unwrap_or(0)
    }

    pub async fn get_book(&self, book_id: &str) -> Result<BookData> {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        tokio::task::spawn_blocking(move || book::get_book(&base, &book_id))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn update_book(&self, book_id: &str, update: &UpdateBookRequest) -> Result<()> {
        self.writable()?;
        let lock = self.manuscript_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let title = update.title.clone();
        let description = update.description.clone();
        let font_settings = update.font_settings.clone();
        let cover_image = update.cover_image.clone();
        let calendar = update.calendar.clone();
        let span_rule = update.span_rule.clone();
        tokio::task::spawn_blocking(move || {
            book::update_book(
                &base,
                &book_id,
                title.as_deref(),
                description.as_deref(),
                font_settings.as_ref(),
                cover_image,
                calendar,
                span_rule,
            )
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn delete_book(&self, book_id: &str) -> Result<()> {
        self.writable()?;
        let lock = self.manuscript_lock(book_id);
        let _guard = lock.lock().await;
        let original_book_id = book_id.to_string();
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let result = tokio::task::spawn_blocking(move || book::delete_book(&base, &book_id))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())));

        // On success, drop the per-book lock map entries so they don't leak.
        if result.is_ok() {
            if let Ok(mut locks) = self.locks.lock() {
                locks.remove(&format!("m:{}", original_book_id));
                locks.remove(&format!("n:{}", original_book_id));
            }
        }
        result
    }

    // ── Chapters ──

    pub async fn list_chapters(&self, book_id: &str) -> Result<Vec<ChapterData>> {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        tokio::task::spawn_blocking(move || chapter::list_chapters(&base, &book_id))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn get_chapter(&self, book_id: &str, chapter_id: &str) -> Result<ChapterData> {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let chapter_id = chapter_id.to_string();
        tokio::task::spawn_blocking(move || chapter::get_chapter(&base, &book_id, &chapter_id))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn create_chapter(
        &self,
        book_id: &str,
        chapter_id: &str,
        title: &str,
        created_at: &str,
    ) -> Result<ChapterData> {
        self.writable()?;
        let lock = self.manuscript_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let chapter_id = chapter_id.to_string();
        let title = title.to_string();
        let created = created_at.to_string();
        tokio::task::spawn_blocking(move || {
            chapter::create_chapter(&base, &book_id, &chapter_id, &title, &created)
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn update_chapter(
        &self,
        book_id: &str,
        chapter_id: &str,
        update: &UpdateChapterRequest,
    ) -> Result<()> {
        self.writable()?;
        let lock = self.manuscript_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let chapter_id = chapter_id.to_string();
        let title = update.title.clone();
        let content = update.content.clone();
        tokio::task::spawn_blocking(move || {
            chapter::update_chapter(&base, &book_id, &chapter_id, title.as_deref(), content.as_deref())
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn delete_chapter(&self, book_id: &str, chapter_id: &str) -> Result<()> {
        self.writable()?;
        let lock = self.manuscript_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let chapter_id = chapter_id.to_string();
        tokio::task::spawn_blocking(move || chapter::delete_chapter(&base, &book_id, &chapter_id))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    // ── Historical reads (no lock needed) ──

    pub async fn get_book_at_commit(&self, book_id: &str, commit_hex: &str) -> Result<BookData> {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let commit_hex = commit_hex.to_string();
        tokio::task::spawn_blocking(move || book::get_book_at_commit(&base, &book_id, &commit_hex))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn get_head_oid(&self, book_id: &str) -> Result<String> {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        tokio::task::spawn_blocking(move || book::get_head_oid(&base, &book_id))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn get_chapter_at_commit(
        &self,
        book_id: &str,
        chapter_id: &str,
        commit_hex: &str,
    ) -> Result<ChapterData> {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let chapter_id = chapter_id.to_string();
        let commit_hex = commit_hex.to_string();
        tokio::task::spawn_blocking(move || {
            chapter::get_chapter_at_commit(&base, &book_id, &chapter_id, &commit_hex)
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn list_chapters_at_commit(
        &self,
        book_id: &str,
        commit_hex: &str,
    ) -> Result<Vec<ChapterData>> {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let commit_hex = commit_hex.to_string();
        tokio::task::spawn_blocking(move || {
            chapter::list_chapters_at_commit(&base, &book_id, &commit_hex)
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    // ── History ──

    pub async fn list_commits(
        &self,
        book_id: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<plotweb_common::CommitInfo>> {
        self.list_commits_until(book_id, None, limit, offset).await
    }

    /// [`Self::list_commits`], counting only commits made at or before `until` (unix
    /// seconds): the git log listed below a checkpoint history's "before <date>"
    /// divider (phase F, F5). `offset` and `limit` apply after the cut.
    pub async fn list_commits_until(
        &self,
        book_id: &str,
        until: Option<i64>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<plotweb_common::CommitInfo>> {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        tokio::task::spawn_blocking(move || {
            let ms_dir = book::manuscript_dir(&base, &book_id);
            let git_repo = git2::Repository::open(&ms_dir)?;
            let raw = repo::list_commits_until(&git_repo, until, limit, offset)?;
            Ok(raw
                .into_iter()
                .map(|(oid, message, timestamp)| {
                    let dt = chrono::DateTime::from_timestamp(timestamp, 0)
                        .unwrap_or_default();
                    plotweb_common::CommitInfo {
                        oid,
                        message,
                        created_at: dt.format("%Y-%m-%d %H:%M:%S").to_string(),
                        archived: false,
                    }
                })
                .collect())
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn restore_to_commit(&self, book_id: &str, commit_hex: &str) -> Result<()> {
        self.writable()?;
        let lock = self.manuscript_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let commit_hex = commit_hex.to_string();
        tokio::task::spawn_blocking(move || {
            let ms_dir = book::manuscript_dir(&base, &book_id);
            let git_repo = git2::Repository::open(&ms_dir)?;
            let oid = git2::Oid::from_str(&commit_hex)?;
            repo::restore_to_commit(&git_repo, oid)
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn diff_commit(
        &self,
        book_id: &str,
        commit_hex: &str,
    ) -> Result<plotweb_common::CommitDiff> {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let commit_hex = commit_hex.to_string();
        tokio::task::spawn_blocking(move || {
            let ms_dir = book::manuscript_dir(&base, &book_id);
            let git_repo = git2::Repository::open(&ms_dir)?;
            let oid = git2::Oid::from_str(&commit_hex)?;

            let raw = repo::diff_commit(&git_repo, oid)?;

            // Read book.json at this commit to resolve chapter titles
            let book_json: Option<book::BookJson> =
                repo::read_json_at_commit(&git_repo, oid, "book.json").ok();

            let changed_chapters = raw
                .into_iter()
                .map(|(chapter_id, change_type, hunks)| {
                    // Try to get chapter title from the JSON at this commit
                    let chapter_title = book_json
                        .as_ref()
                        .and_then(|_| {
                            let ch_path = format!("chapters/{}.json", chapter_id);
                            repo::read_json_at_commit::<serde_json::Value>(&git_repo, oid, &ch_path)
                                .ok()
                                .and_then(|v| v.get("title")?.as_str().map(|s| s.to_string()))
                        })
                        .unwrap_or_else(|| chapter_id.clone());

                    plotweb_common::ChapterDiff {
                        chapter_id,
                        chapter_title,
                        change_type,
                        hunks: hunks
                            .into_iter()
                            .map(|(lines,)| plotweb_common::DiffHunk {
                                lines: lines
                                    .into_iter()
                                    .map(|(origin, content)| plotweb_common::DiffLine {
                                        origin: origin.to_string(),
                                        content,
                                    })
                                    .collect(),
                            })
                            .collect(),
                    }
                })
                .collect();

            Ok(plotweb_common::CommitDiff { changed_chapters })
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    /// Import multiple chapters at once (bulk create with content).
    pub async fn import_chapters(
        &self,
        book_id: &str,
        chapters: &[ImportChapter],
    ) -> Result<Vec<ChapterData>> {
        self.writable()?;
        let lock = self.manuscript_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let chapters = chapters.to_vec();
        tokio::task::spawn_blocking(move || {
            chapter::import_chapters(&base, &book_id, &chapters)
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn reorder_chapters(&self, book_id: &str, chapter_ids: &[String]) -> Result<()> {
        self.writable()?;
        let lock = self.manuscript_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let ids = chapter_ids.to_vec();
        tokio::task::spawn_blocking(move || chapter::reorder_chapters(&base, &book_id, &ids))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    // ── Notes ──

    pub async fn list_notes(
        &self,
        book_id: &str,
    ) -> Result<(Vec<note::NoteData>, note::NotesTreeJson)> {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        tokio::task::spawn_blocking(move || note::list_notes(&base, &book_id))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn get_note(&self, book_id: &str, note_id: &str) -> Result<note::NoteData> {
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let note_id = note_id.to_string();
        tokio::task::spawn_blocking(move || note::get_note(&base, &book_id, &note_id))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn create_note(
        &self,
        book_id: &str,
        note_id: &str,
        title: &str,
        parent_id: Option<&str>,
        color: Option<&str>,
        created_at: &str,
    ) -> Result<note::NoteData> {
        self.writable()?;
        let lock = self.notes_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let note_id = note_id.to_string();
        let title = title.to_string();
        let parent_id = parent_id.map(|s| s.to_string());
        let color = color.map(|s| s.to_string());
        let created = created_at.to_string();
        tokio::task::spawn_blocking(move || {
            note::create_note(
                &base,
                &book_id,
                &note_id,
                &title,
                parent_id.as_deref(),
                color.as_deref(),
                &created,
            )
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn update_note(
        &self,
        book_id: &str,
        note_id: &str,
        title: Option<&str>,
        content: Option<&str>,
        color: Option<Option<&str>>,
        facets: note::NoteFacetPatch,
    ) -> Result<()> {
        self.writable()?;
        let lock = self.notes_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let note_id = note_id.to_string();
        let title = title.map(|s| s.to_string());
        let content = content.map(|s| s.to_string());
        let color = color.map(|o| o.map(|s| s.to_string()));
        tokio::task::spawn_blocking(move || {
            note::update_note(
                &base,
                &book_id,
                &note_id,
                title.as_deref(),
                content.as_deref(),
                color.as_ref().map(|o| o.as_deref()),
                &facets,
            )
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn delete_note(&self, book_id: &str, note_id: &str) -> Result<()> {
        self.writable()?;
        let lock = self.notes_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let note_id = note_id.to_string();
        tokio::task::spawn_blocking(move || note::delete_note(&base, &book_id, &note_id))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn move_note(
        &self,
        book_id: &str,
        note_id: &str,
        new_parent_id: Option<&str>,
        index: usize,
    ) -> Result<()> {
        self.writable()?;
        let lock = self.notes_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let note_id = note_id.to_string();
        let new_parent_id = new_parent_id.map(|s| s.to_string());
        let index = index;
        tokio::task::spawn_blocking(move || {
            note::move_note(&base, &book_id, &note_id, new_parent_id.as_deref(), index)
        })
        .await
        .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }

    pub async fn update_note_tree(
        &self,
        book_id: &str,
        tree: &note::NotesTreeJson,
    ) -> Result<()> {
        self.writable()?;
        let lock = self.notes_lock(book_id);
        let _guard = lock.lock().await;
        let base = self.base_dir.clone();
        let book_id = book_id.to_string();
        let tree = tree.clone();
        tokio::task::spawn_blocking(move || note::update_note_tree(&base, &book_id, &tree))
            .await
            .unwrap_or_else(|e| Err(error::GitStoreError::Task(e.to_string())))
    }
}
