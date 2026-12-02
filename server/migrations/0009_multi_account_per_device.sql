-- Allow multiple Roblox accounts on the same device_key_hash while preserving per-Roblox-ID identity isolation

DROP INDEX IF EXISTS idx_users_device_key_hash;
CREATE INDEX IF NOT EXISTS idx_users_device_key_hash_nonuniq
    ON users(device_key_hash)
    WHERE device_key_hash IS NOT NULL;
