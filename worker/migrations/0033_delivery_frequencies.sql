ALTER TABLE user_settings RENAME COLUMN send_frequency TO previous_frequency;
ALTER TABLE user_settings ADD COLUMN send_frequency TEXT NOT NULL DEFAULT 'monthly'
  CHECK (send_frequency IN ('monthly', 'weekly', 'biweekly', 'semimonthly'));
UPDATE user_settings SET send_frequency = previous_frequency WHERE previous_frequency = 'weekly';
ALTER TABLE user_settings DROP COLUMN previous_frequency;
ALTER TABLE user_settings ADD COLUMN send_start_date TEXT;

ALTER TABLE org_settings RENAME COLUMN send_frequency TO previous_frequency;
ALTER TABLE org_settings ADD COLUMN send_frequency TEXT NOT NULL DEFAULT 'monthly'
  CHECK (send_frequency IN ('monthly', 'weekly', 'biweekly', 'semimonthly'));
UPDATE org_settings SET send_frequency = previous_frequency WHERE previous_frequency = 'weekly';
ALTER TABLE org_settings DROP COLUMN previous_frequency;
ALTER TABLE org_settings ADD COLUMN send_start_date TEXT;
