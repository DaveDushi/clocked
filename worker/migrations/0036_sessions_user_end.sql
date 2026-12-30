-- Day totals and timesheets read one account's sessions by end time. start_utc
-- lets the once-a-minute day total be answered from the index alone.
-- The new index also serves every lookup by account that used the old one.
CREATE INDEX IF NOT EXISTS idx_sessions_user_end ON sessions(user_id, end_utc, start_utc);
DROP INDEX IF EXISTS idx_sessions_user;
