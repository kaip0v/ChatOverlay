-- Support passwordless device-bound auto-authentication by detected Roblox profile

ALTER TABLE users ADD COLUMN device_key_hash TEXT;
CREATE UNIQUE INDEX IF NOT EXISTS idx_users_device_key_hash ON users(device_key_hash) WHERE device_key_hash IS NOT NULL;
