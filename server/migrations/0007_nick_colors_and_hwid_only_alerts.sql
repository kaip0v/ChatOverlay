-- Reset legacy palette-based nick colors and close legacy IP-change alerts.
UPDATE users SET role_color = NULL;
UPDATE memberships SET role_color = NULL;

UPDATE security_alerts SET status = 'ignored' WHERE alert_type = 'ip_change' AND status = 'open';

DROP TABLE IF EXISTS verification_challenges;
