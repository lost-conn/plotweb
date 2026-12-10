-- Phase P, slice P0: the devices each account syncs from, with the client schema and
-- build each last reported. Settings lists them so the author can see every device has
-- updated before a migration old clients cannot follow (docs/phase-p-projects.md).
--
-- `device_id` is the install's own id (x-plotweb-client `device=`), or
-- `legacy:<hash of the session id>` for an older client that sent no identity.
-- No foreign key to users: accounts live in rhypedb, not in this database.
-- Idempotent (IF NOT EXISTS), so it is safe to apply on every boot like 002/004-006.
CREATE TABLE IF NOT EXISTS client_devices (
    user_id        TEXT NOT NULL,
    device_id      TEXT NOT NULL,
    platform       TEXT NOT NULL,
    client_version TEXT NOT NULL,
    schema         INTEGER NOT NULL,
    user_agent     TEXT,
    first_seen     TEXT NOT NULL,
    last_seen      TEXT NOT NULL,
    PRIMARY KEY (user_id, device_id)
);
