-- Push tokens for running Lock Screen activities, one per phone and shift.
-- device_id has no foreign key: upgrading a legacy token deletes and reinserts
-- its row under the same id. Senders join api_token, so a revoked phone gets nothing.
CREATE TABLE live_activity (
  device_id   TEXT NOT NULL,
  shift_id    TEXT NOT NULL,
  user_id     TEXT NOT NULL,
  token       TEXT NOT NULL,
  environment TEXT NOT NULL CHECK (environment IN ('production', 'sandbox')),
  updated_at  INTEGER NOT NULL,
  PRIMARY KEY (device_id, shift_id)
);
CREATE INDEX live_activity_user ON live_activity(user_id);
