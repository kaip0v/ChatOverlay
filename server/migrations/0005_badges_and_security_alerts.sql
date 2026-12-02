-- Badges bound to external Roblox User ID, custom active badge, approved devices, and security alerts

ALTER TABLE users ADD COLUMN active_badge TEXT;
ALTER TABLE users ADD COLUMN last_ip_prefix TEXT;
ALTER TABLE users ADD COLUMN last_lat REAL;
ALTER TABLE users ADD COLUMN last_lon REAL;

CREATE TABLE IF NOT EXISTS user_badges (
    external_user_id TEXT NOT NULL,
    badge_id TEXT NOT NULL,
    note TEXT,
    granted_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (external_user_id, badge_id)
);
CREATE INDEX IF NOT EXISTS idx_user_badges_ext ON user_badges(external_user_id);

CREATE TABLE IF NOT EXISTS approved_devices (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    value_hash TEXT NOT NULL,
    hint TEXT,
    lat REAL,
    lon REAL,
    approved_by TEXT NOT NULL,
    first_seen_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    UNIQUE(user_id, kind, value_hash)
);
CREATE INDEX IF NOT EXISTS idx_approved_devices_user ON approved_devices(user_id, kind);
CREATE INDEX IF NOT EXISTS idx_approved_devices_val ON approved_devices(kind, value_hash);

CREATE TABLE IF NOT EXISTS security_alerts (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    username TEXT NOT NULL,
    display_name TEXT NOT NULL,
    external_user_id TEXT,
    alert_type TEXT NOT NULL,
    old_value TEXT,
    new_value TEXT,
    new_hwid_hash TEXT,
    new_ip_hash TEXT,
    new_hint TEXT,
    new_lat REAL,
    new_lon REAL,
    distance_km REAL,
    details TEXT NOT NULL,
    related_accounts_json TEXT NOT NULL DEFAULT '[]',
    status TEXT NOT NULL DEFAULT 'open',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sec_alerts_status_created ON security_alerts(status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_sec_alerts_user ON security_alerts(user_id, status);
