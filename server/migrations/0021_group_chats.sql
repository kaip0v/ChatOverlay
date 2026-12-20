-- Group chats (up to 20 accepted members per group; stays in list even when >7d messages expire)
CREATE TABLE IF NOT EXISTS group_chats (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    owner_user_id TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_message_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS group_members (
    group_id TEXT NOT NULL REFERENCES group_chats(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL,
    status TEXT NOT NULL,
    invited_by TEXT,
    joined_at INTEGER NOT NULL,
    PRIMARY KEY (group_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_group_members_user_status
    ON group_members (user_id, status, joined_at DESC);

-- Discord-style hidden DM threads: stays hidden until a newer message arrives
CREATE TABLE IF NOT EXISTS dm_hidden_threads (
    user_id TEXT NOT NULL,
    room_id TEXT NOT NULL,
    hidden_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, room_id)
);
