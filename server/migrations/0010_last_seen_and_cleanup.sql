-- Track last login/activity time, persist approved multi-account HWID links,
-- and clean up stale placeholder `player_*` accounts.

ALTER TABLE users ADD COLUMN last_seen_at INTEGER;
UPDATE users SET last_seen_at = created_at WHERE last_seen_at IS NULL;
CREATE INDEX IF NOT EXISTS idx_users_last_seen ON users(last_seen_at DESC);

CREATE TABLE IF NOT EXISTS approved_account_links (
    user_a TEXT NOT NULL,
    user_b TEXT NOT NULL,
    hwid_hash TEXT NOT NULL,
    approved_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_a, user_b, hwid_hash)
);
CREATE INDEX IF NOT EXISTS idx_approved_links_ab ON approved_account_links(user_a, user_b);

-- Backfill symmetric approved account links from already-approved multi_account alerts
INSERT OR IGNORE INTO approved_account_links (user_a, user_b, hwid_hash, approved_by, created_at)
SELECT
    CASE WHEN sa.user_id < u2.id THEN sa.user_id ELSE u2.id END,
    CASE WHEN sa.user_id < u2.id THEN u2.id ELSE sa.user_id END,
    COALESCE(sa.new_hwid_hash, u1.last_hwid_hash, '*'),
    'migration-0010',
    sa.created_at
FROM security_alerts sa
JOIN users u1 ON u1.id = sa.user_id
JOIN users u2 ON u2.id != sa.user_id
WHERE sa.alert_type = 'multi_account'
  AND sa.status = 'approved'
  AND (
      (sa.new_hwid_hash IS NOT NULL AND (u2.last_hwid_hash = sa.new_hwid_hash OR EXISTS (
          SELECT 1 FROM approved_devices ad WHERE ad.user_id = u2.id AND ad.kind = 'hwid' AND ad.value_hash = sa.new_hwid_hash
      )))
      OR (sa.new_hwid_hash IS NULL AND u1.last_hwid_hash IS NOT NULL AND u2.last_hwid_hash = u1.last_hwid_hash)
  );

-- Close open multi_account alerts where all peers on that HWID are already approved
UPDATE security_alerts
SET status = 'approved'
WHERE alert_type = 'multi_account'
  AND status = 'open'
  AND new_hwid_hash IS NOT NULL
  AND NOT EXISTS (
      SELECT 1 FROM users u2
      WHERE u2.id != security_alerts.user_id
        AND (u2.last_hwid_hash = security_alerts.new_hwid_hash OR EXISTS (
            SELECT 1 FROM approved_devices ad
            WHERE ad.user_id = u2.id AND ad.kind = 'hwid' AND ad.value_hash = security_alerts.new_hwid_hash
        ))
        AND NOT EXISTS (
            SELECT 1 FROM approved_account_links al
            WHERE al.user_a = CASE WHEN security_alerts.user_id < u2.id THEN security_alerts.user_id ELSE u2.id END
              AND al.user_b = CASE WHEN security_alerts.user_id < u2.id THEN u2.id ELSE security_alerts.user_id END
              AND al.hwid_hash IN (security_alerts.new_hwid_hash, '*')
        )
  );

-- Remove orphan fake `player_*` placeholder records with no Roblox username and no links/bans
DELETE FROM users
WHERE username LIKE 'player\_%' ESCAPE '\'
  AND display_name = 'Player'
  AND log_external_username IS NULL
  AND NOT EXISTS (SELECT 1 FROM external_links el WHERE el.user_id = users.id)
  AND NOT EXISTS (SELECT 1 FROM global_bans gb WHERE gb.user_id = users.id)
  AND NOT EXISTS (SELECT 1 FROM reports r WHERE r.target_user_id = users.id);

DELETE FROM security_alerts
WHERE NOT EXISTS (SELECT 1 FROM users u WHERE u.id = security_alerts.user_id);

-- Upgrade any remaining `player_*` username that already has a valid Roblox username
UPDATE users
SET username = log_external_username
WHERE username LIKE 'player\_%' ESCAPE '\'
  AND log_external_username IS NOT NULL
  AND LENGTH(log_external_username) BETWEEN 3 AND 24
  AND log_external_username NOT GLOB '*[^A-Za-z0-9_-]*'
  AND NOT EXISTS (
      SELECT 1 FROM users u2
      WHERE u2.id != users.id AND LOWER(u2.username) = LOWER(users.log_external_username)
  );
