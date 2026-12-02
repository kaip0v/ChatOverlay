-- Admin-granted verification whitelist for external Roblox User IDs

CREATE TABLE IF NOT EXISTS verified_external_ids (
    external_user_id TEXT PRIMARY KEY,
    note TEXT,
    granted_by TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
