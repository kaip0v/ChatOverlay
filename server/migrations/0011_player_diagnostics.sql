-- Persist diagnostic excerpts whenever placeholder `player` / `player_*` accounts or anomalies occur.

CREATE TABLE IF NOT EXISTS player_diagnostic_logs (
    id TEXT PRIMARY KEY,
    user_id TEXT,
    reason TEXT NOT NULL,
    username TEXT,
    display_name TEXT,
    game_user_id TEXT,
    game_username TEXT,
    client_version TEXT,
    log_excerpt TEXT,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_player_diag_created ON player_diagnostic_logs(created_at DESC);
