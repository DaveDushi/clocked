ALTER TABLE mobile_session ADD COLUMN paused_ms INTEGER;
ALTER TABLE mobile_session ADD COLUMN shift_id TEXT;
ALTER TABLE mobile_session ADD COLUMN shift_start_ms INTEGER;
ALTER TABLE mobile_session ADD COLUMN worked_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE mobile_session ADD COLUMN resume_ms INTEGER;
ALTER TABLE mobile_session ADD COLUMN resumed_id TEXT;

-- Closing the previous interval publishes it through mobile_session_closed.
-- Only the first resume of an open, paused interval can start a successor.
CREATE TRIGGER mobile_session_resumed AFTER UPDATE OF resumed_id ON mobile_session
WHEN OLD.resumed_id IS NULL AND NEW.resumed_id IS NOT NULL
BEGIN
  INSERT INTO mobile_session (id, user_id, start_ms, timezone, shift_id, shift_start_ms, worked_ms)
  VALUES (NEW.resumed_id, NEW.user_id, NEW.resume_ms, NEW.timezone,
          COALESCE(NEW.shift_id, NEW.id), COALESCE(NEW.shift_start_ms, NEW.start_ms),
          NEW.worked_ms + NEW.end_ms - NEW.start_ms);
END;
