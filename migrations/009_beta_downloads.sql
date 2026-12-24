-- Beta links whose reader may download the book (crates/plotweb-server/src/beta_downloads.rs).
-- A row present: allowed. No row, or a table that cannot be read: not allowed.
--
-- Kept here and not on rhypedb's BetaLink, where a new field makes rolling back one-way
-- (DEPLOY.md). No foreign key: links live in rhypedb, and their deletion removes the row.
-- Additive and idempotent: a build without it ignores the table, so rolling back is safe.
CREATE TABLE IF NOT EXISTS beta_link_downloads (
    link_id    TEXT PRIMARY KEY,
    book_id    TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS beta_link_downloads_by_book ON beta_link_downloads (book_id);
