CREATE TABLE IF NOT EXISTS web_manual_link_requests (
    id TEXT PRIMARY KEY,
    web_account_id TEXT NOT NULL REFERENCES web_accounts(id) ON DELETE CASCADE,
    roblox_username TEXT NOT NULL,
    phrase TEXT NOT NULL,
    contact TEXT,
    status TEXT NOT NULL DEFAULT 'pending',
    resolved_roblox_user_id TEXT,
    resolved_roblox_username TEXT,
    admin_note TEXT,
    created_at INTEGER NOT NULL,
    reviewed_at INTEGER,
    reviewed_by TEXT
);

CREATE INDEX IF NOT EXISTS idx_web_manual_link_web ON web_manual_link_requests(web_account_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_web_manual_link_status ON web_manual_link_requests(status, created_at ASC);
