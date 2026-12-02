-- Separate verification visibility from badges: allow verified users to visually hide their checkmark globally
ALTER TABLE users ADD COLUMN hide_verification INTEGER NOT NULL DEFAULT 0;
