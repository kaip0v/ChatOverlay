-- Reset all custom nick colors back to default procedural colors and add custom prefix/nick/suffix fields.
UPDATE users SET role_color = NULL;
UPDATE memberships SET role_color = NULL;

ALTER TABLE users ADD COLUMN custom_prefix TEXT;
ALTER TABLE users ADD COLUMN custom_prefix_color TEXT;
ALTER TABLE users ADD COLUMN custom_nick TEXT;
ALTER TABLE users ADD COLUMN custom_suffix TEXT;
ALTER TABLE users ADD COLUMN custom_suffix_color TEXT;
