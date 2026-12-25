-- Beta links that read up to a chosen chapter or scene (crates/plotweb-server/src/beta_limits.rs).
-- No row: the link's `max_chapter_index` in rhypedb alone says how far it reads.
--
-- Kept here and not on rhypedb's BetaLink, where a new field makes rolling back one-way
-- (DEPLOY.md). Additive and idempotent: a build without it ignores the table and goes by
-- `max_chapter_index`, which is kept at what says no more than the row.
CREATE TABLE IF NOT EXISTS beta_link_limits (
    link_id     TEXT PRIMARY KEY,
    book_id     TEXT NOT NULL,
    node_id     TEXT NOT NULL,
    title       TEXT NOT NULL,     -- the node's, when it was last in the manuscript
    before_ids  TEXT NOT NULL,     -- JSON: the sections readable before it then, in order
    count       INTEGER NOT NULL,  -- the `max_chapter_index` that goes with this row
    count_was   INTEGER,           -- the one still in rhypedb while that is being written
    given       TEXT NOT NULL      -- JSON: every `max_chapter_index` a client may hold for it
);
CREATE INDEX IF NOT EXISTS beta_link_limits_by_book ON beta_link_limits (book_id);
