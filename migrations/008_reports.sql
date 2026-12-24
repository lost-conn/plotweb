-- What users send to whoever runs PlotWeb: a problem or an idea, with a status and one
-- reply (crates/plotweb-server/src/reports.rs). Not beta readers' feedback on a book.
--
-- No foreign key to users: accounts live in rhypedb. There is no account deletion; if
-- one is added, it must delete that account's rows here.
-- `changes` counts what the inbox changed (status, reply), `seen` how many of those the
-- sender has been shown. `client_version`/`platform` are kept for a bug only.
-- Additive and idempotent: a build without it ignores the table, so rolling back is safe.
CREATE TABLE IF NOT EXISTS reports (
    id             TEXT PRIMARY KEY,
    user_id        TEXT NOT NULL,
    kind           TEXT NOT NULL,
    text           TEXT NOT NULL,
    status         TEXT NOT NULL DEFAULT 'new',
    reply          TEXT,
    replied_at     TEXT,
    client_version TEXT,
    platform       TEXT,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL,
    changes        INTEGER NOT NULL DEFAULT 0,
    seen           INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS reports_by_user ON reports (user_id, created_at);
CREATE INDEX IF NOT EXISTS reports_by_date ON reports (created_at);
