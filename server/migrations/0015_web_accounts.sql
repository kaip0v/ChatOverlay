CREATE TABLE IF NOT EXISTS web_accounts (
    id TEXT PRIMARY KEY,
    email TEXT UNIQUE,
    google_sub TEXT UNIQUE,
    password_hash TEXT,
    display_name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_login_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS web_account_links (
    roblox_user_id TEXT PRIMARY KEY,
    web_account_id TEXT NOT NULL REFERENCES web_accounts(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    roblox_username TEXT NOT NULL,
    roblox_display_name TEXT NOT NULL,
    link_method TEXT NOT NULL,
    linked_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_web_account_links_web ON web_account_links(web_account_id);
CREATE INDEX IF NOT EXISTS idx_web_account_links_user ON web_account_links(user_id);

CREATE TABLE IF NOT EXISTS web_bio_challenges (
    id TEXT PRIMARY KEY,
    web_account_id TEXT NOT NULL REFERENCES web_accounts(id) ON DELETE CASCADE,
    roblox_user_id TEXT NOT NULL,
    roblox_username TEXT NOT NULL,
    phrase TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    consumed INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS web_link_tickets (
    id TEXT PRIMARY KEY,
    flow TEXT NOT NULL,
    secret_hash TEXT NOT NULL UNIQUE,
    confirm_code TEXT,
    user_id TEXT,
    roblox_user_id TEXT,
    roblox_username TEXT,
    roblox_display_name TEXT,
    web_account_id TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    expires_at INTEGER NOT NULL,
    consumed INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_web_link_tickets_exp ON web_link_tickets(expires_at);
