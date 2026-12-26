-- Where the passage of a comment is in its text (crates/plotweb-server/src/beta_anchors.rs).
-- No row, or one with neither: the quote is searched for, as it always was.
--
-- Kept here and not on rhypedb's BetaFeedback, where a new field makes rolling back one-way
-- (DEPLOY.md). Additive and idempotent: a build without it ignores the table. No foreign key:
-- comments live in rhypedb, and deleting one (or its link or book) removes the row.
CREATE TABLE IF NOT EXISTS beta_feedback_anchors (
    feedback_id TEXT PRIMARY KEY,
    link_id     TEXT NOT NULL,     -- '' for the author's agent's
    book_id     TEXT NOT NULL,
    spot        TEXT,              -- JSON: where it was selected, in the text its reader had
    anchor      TEXT,              -- JSON: its two ends in the body document `doc`
    doc         TEXT NOT NULL DEFAULT '',
    made_in     TEXT NOT NULL DEFAULT ''  -- which document that was: its lineage and epoch
);
CREATE INDEX IF NOT EXISTS beta_feedback_anchors_by_link ON beta_feedback_anchors (link_id);
CREATE INDEX IF NOT EXISTS beta_feedback_anchors_by_book ON beta_feedback_anchors (book_id);
