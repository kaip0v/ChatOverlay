CREATE TABLE IF NOT EXISTS chat_announcements (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL DEFAULT 'ad',
    title TEXT NOT NULL,
    subtitle TEXT NOT NULL DEFAULT '',
    url TEXT,
    every_n_messages INTEGER NOT NULL DEFAULT 45,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL DEFAULT ''
);
