-- Persist room/DM chat messages for 7 days (preserving last 40 across restarts)
-- and retain dialogues indefinitely while an open report references the room.

ALTER TABLE messages ADD COLUMN version_tag TEXT NOT NULL DEFAULT '';
ALTER TABLE messages ADD COLUMN author_json TEXT NOT NULL DEFAULT '{}';

CREATE INDEX IF NOT EXISTS idx_messages_created ON messages(created_at);
CREATE INDEX IF NOT EXISTS idx_messages_ver_room_created ON messages(version_tag, room_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_reports_status_room ON reports(status, room_id);
