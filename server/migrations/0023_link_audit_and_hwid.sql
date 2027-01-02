-- Audit HWID, IP, room, and confirmation timestamps for profile link attempts & completed links.
ALTER TABLE web_link_tickets ADD COLUMN ip_hash TEXT;
ALTER TABLE web_link_tickets ADD COLUMN ip_prefix TEXT;
ALTER TABLE web_link_tickets ADD COLUMN hwid_hash TEXT;
ALTER TABLE web_link_tickets ADD COLUMN room_id TEXT;
ALTER TABLE web_link_tickets ADD COLUMN confirmed_at INTEGER;

ALTER TABLE web_account_links ADD COLUMN linked_hwid_hash TEXT;
ALTER TABLE web_account_links ADD COLUMN linked_ip_hash TEXT;
ALTER TABLE web_account_links ADD COLUMN linked_ip_prefix TEXT;

CREATE INDEX IF NOT EXISTS idx_web_link_tickets_hwid ON web_link_tickets(hwid_hash);
CREATE INDEX IF NOT EXISTS idx_web_link_tickets_rbx ON web_link_tickets(roblox_user_id);
CREATE INDEX IF NOT EXISTS idx_web_account_links_hwid ON web_account_links(linked_hwid_hash);
