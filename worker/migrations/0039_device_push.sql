-- One push token per phone, to wake a closed app after a change made elsewhere.
-- Rows may outlive their device, since cleanup after a revoke is best effort.
-- Senders join api_token, so a revoked phone gets nothing.
CREATE TABLE device_push (
  device_id   TEXT PRIMARY KEY,
  user_id     TEXT NOT NULL,
  token       TEXT NOT NULL,
  environment TEXT NOT NULL CHECK (environment IN ('production', 'sandbox')),
  updated_at  INTEGER NOT NULL
);
CREATE INDEX device_push_user ON device_push(user_id);
