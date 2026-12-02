-- Reports and multi-factor global bans (no permanent message history logging)

ALTER TABLE users ADD COLUMN is_admin INTEGER NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN last_ip_hash TEXT;
ALTER TABLE users ADD COLUMN last_hwid_hash TEXT;
ALTER TABLE users ADD COLUMN log_external_user_id TEXT;
ALTER TABLE users ADD COLUMN log_external_username TEXT;

CREATE TABLE IF NOT EXISTS global_bans (
    id TEXT PRIMARY KEY,
    user_id TEXT,
    external_user_id TEXT,
    ip_hash TEXT,
    hwid_hash TEXT,
    reason TEXT NOT NULL,
    banned_by TEXT NOT NULL,
    expires_at INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_global_bans_user ON global_bans(user_id);
CREATE INDEX IF NOT EXISTS idx_global_bans_ext ON global_bans(external_user_id);
CREATE INDEX IF NOT EXISTS idx_global_bans_ip ON global_bans(ip_hash);
CREATE INDEX IF NOT EXISTS idx_global_bans_hwid ON global_bans(hwid_hash);

CREATE TABLE IF NOT EXISTS reports (
    id TEXT PRIMARY KEY,
    room_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    target_user_id TEXT NOT NULL,
    target_username TEXT NOT NULL,
    target_external_user_id TEXT,
    target_external_username TEXT,
    target_ip_hash TEXT,
    target_hwid_hash TEXT,
    reporter_user_id TEXT NOT NULL,
    reporter_username TEXT NOT NULL,
    reason TEXT NOT NULL,
    message_text TEXT NOT NULL,
    context_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_reports_status_created ON reports(status, created_at DESC);
