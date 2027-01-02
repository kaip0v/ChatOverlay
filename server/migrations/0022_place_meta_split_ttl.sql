-- Track freshness of game_name and icon_url independently so refreshing one
-- does not artificially extend the TTL of a stale sibling field.
ALTER TABLE place_meta_cache ADD COLUMN name_updated_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE place_meta_cache ADD COLUMN icon_updated_at INTEGER NOT NULL DEFAULT 0;

UPDATE place_meta_cache
SET name_updated_at = CASE WHEN game_name IS NOT NULL THEN updated_at ELSE 0 END,
    icon_updated_at = CASE WHEN icon_url IS NOT NULL THEN updated_at ELSE 0 END;
