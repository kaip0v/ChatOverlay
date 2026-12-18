-- Compact pre-aggregated annual recap counters (Moscow time UTC+3 boundaries).
-- Stores daily, per-place, co-presence pair (>= 5 min), and global summary counters
-- on disk without storing raw per-second events or chat text.

CREATE TABLE IF NOT EXISTS yearly_user_daily (
    year INTEGER NOT NULL,
    roblox_user_id TEXT NOT NULL,
    day_ymd INTEGER NOT NULL,
    active_minutes INTEGER NOT NULL DEFAULT 0,
    sessions_count INTEGER NOT NULL DEFAULT 0,
    messages_count INTEGER NOT NULL DEFAULT 0,
    rp_messages_count INTEGER NOT NULL DEFAULT 0,
    hour_mask INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (year, roblox_user_id, day_ymd)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS yearly_user_places (
    year INTEGER NOT NULL,
    roblox_user_id TEXT NOT NULL,
    place_id TEXT NOT NULL,
    active_minutes INTEGER NOT NULL DEFAULT 0,
    sessions_count INTEGER NOT NULL DEFAULT 0,
    messages_count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (year, roblox_user_id, place_id)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS yearly_user_pairs (
    year INTEGER NOT NULL,
    user_a TEXT NOT NULL,
    user_b TEXT NOT NULL,
    shared_minutes INTEGER NOT NULL DEFAULT 0,
    shared_sessions INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (year, user_a, user_b)
) WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS idx_yearly_pairs_user_b
    ON yearly_user_pairs(year, user_b);

CREATE TABLE IF NOT EXISTS yearly_global_daily (
    year INTEGER NOT NULL,
    day_ymd INTEGER NOT NULL,
    total_minutes INTEGER NOT NULL DEFAULT 0,
    total_messages INTEGER NOT NULL DEFAULT 0,
    peak_in_game INTEGER NOT NULL DEFAULT 0,
    peak_online INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (year, day_ymd)
) WITHOUT ROWID;
