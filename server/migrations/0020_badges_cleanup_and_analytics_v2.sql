-- Remove legacy preset badges and clear obsolete active_badge values.
DELETE FROM user_badges
WHERE badge_id IN ('alpha_tester', 'developer', 'bug_hunter', 'mod', 'vip');

UPDATE users
SET active_badge = NULL
WHERE active_badge IS NOT NULL
  AND active_badge NOT IN (SELECT DISTINCT badge_id FROM user_badges);

-- Persistent cache of Roblox game titles & icon URLs so annual recaps never lose metadata.
CREATE TABLE IF NOT EXISTS place_meta_cache (
    place_id TEXT PRIMARY KEY,
    game_name TEXT,
    icon_url TEXT,
    updated_at INTEGER NOT NULL
) WITHOUT ROWID;

-- Extended pre-aggregated yearly counters (no raw message text stored).
ALTER TABLE yearly_user_daily ADD COLUMN ooc_messages_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE yearly_user_daily ADD COLUMN dm_messages_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE yearly_user_daily ADD COLUMN public_messages_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE yearly_user_daily ADD COLUMN inline_rp_messages_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE yearly_user_daily ADD COLUMN emoji_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE yearly_user_daily ADD COLUMN mentions_sent_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE yearly_user_daily ADD COLUMN max_session_minutes INTEGER NOT NULL DEFAULT 0;
