-- Original server-timed iPhone recordings. Corrections never change these rows.
-- Reported time lives in sessions, under the same id until an edit replaces it.
CREATE TABLE mobile_session (
  id       TEXT NOT NULL PRIMARY KEY COLLATE NOCASE,
  user_id  TEXT NOT NULL REFERENCES user(id) ON DELETE CASCADE,
  start_ms INTEGER NOT NULL,
  timezone TEXT,
  end_ms   INTEGER CHECK (end_ms BETWEEN start_ms AND start_ms + 28800000),
  capped   INTEGER NOT NULL DEFAULT 0 CHECK (capped IN (0, 1))
);
CREATE UNIQUE INDEX mobile_session_active ON mobile_session(user_id) WHERE end_ms IS NULL;
CREATE INDEX mobile_session_user_start ON mobile_session(user_id, start_ms);
CREATE INDEX idx_sessions_replaces ON sessions(replaces_id);

-- Closing a recording publishes it to reports in the same statement.
CREATE TRIGGER mobile_session_closed AFTER UPDATE OF end_ms ON mobile_session
WHEN OLD.end_ms IS NULL AND NEW.end_ms > NEW.start_ms
BEGIN
  INSERT OR IGNORE INTO sessions (id, start_utc, end_utc, start_reason, end_reason, timezone, user_id)
  VALUES (
    NEW.id,
    strftime('%Y-%m-%dT%H:%M:%fZ', NEW.start_ms / 1000.0, 'unixepoch'),
    strftime('%Y-%m-%dT%H:%M:%fZ', NEW.end_ms / 1000.0, 'unixepoch'),
    'phone',
    CASE WHEN NEW.capped = 1 THEN 'limit' ELSE 'manual' END,
    COALESCE(NEW.timezone, (SELECT timezone FROM sessions WHERE user_id = NEW.user_id AND timezone IS NOT NULL ORDER BY start_utc DESC LIMIT 1)),
    NEW.user_id
  );
END;
