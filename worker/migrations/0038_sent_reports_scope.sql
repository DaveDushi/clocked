-- Apply this and deploy the new Worker back to back, at a time when no team's
-- scheduled send is due. The default is 06:00 UTC on the 1st. Check send_time,
-- send_day and send_timezone in org_settings for the others.
-- A team send the old Worker records after this migration gets scope '', and the
-- new Worker would send that bundle again at its next retry mark.
ALTER TABLE sent_reports RENAME TO sent_reports_old;
CREATE TABLE sent_reports (
  period   TEXT NOT NULL,
  userId   TEXT NOT NULL,
  scope    TEXT NOT NULL DEFAULT '',
  sent_utc TEXT NOT NULL,
  PRIMARY KEY (period, userId, scope)
);

-- Old records have no team id. Guard those periods for personal delivery
-- and every current membership, even if the send day changes.
INSERT INTO sent_reports (period, userId, scope, sent_utc)
  SELECT period, userId, '', sent_utc FROM sent_reports_old;
INSERT OR IGNORE INTO sent_reports (period, userId, scope, sent_utc)
  SELECT s.period, s.userId, m.organizationId, s.sent_utc
  FROM sent_reports_old s JOIN member m ON m.userId = s.userId;
DROP TABLE sent_reports_old;
