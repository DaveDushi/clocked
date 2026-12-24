-- Ordered changes apply to all devices, including sessions uploaded after a switch.
CREATE TABLE work_change (
  user_id TEXT NOT NULL REFERENCES user(id) ON DELETE CASCADE,
  at_ms INTEGER NOT NULL,
  org TEXT REFERENCES organization(id) ON DELETE SET NULL,
  initial INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(user_id, at_ms)
);
CREATE TABLE former_worker (
  org TEXT NOT NULL REFERENCES organization(id) ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES user(id) ON DELETE CASCADE,
  left_ms INTEGER NOT NULL,
  PRIMARY KEY(org,user_id)
);
CREATE VIEW work_member AS
SELECT m.*, CASE WHEN typeof(m.createdAt) IN ('integer','real') THEN m.createdAt
  ELSE CAST(round((julianday(m.createdAt)-2440587.5)*86400000) AS INTEGER) END AS joined
FROM member m JOIN organization o ON m.organizationId=o.id
WHERE o.metadata IS NULL OR CASE WHEN json_valid(o.metadata) THEN json_extract(o.metadata,'$.plan') END IN ('team','teamplus','enterprise');

INSERT INTO work_change(user_id,at_ms,org,initial)
SELECT userId, joined, organizationId, 1 FROM (
  SELECT *,row_number() OVER (PARTITION BY userId ORDER BY joined,id) AS n FROM work_member
) WHERE n=1 AND joined IS NOT NULL;

CREATE TRIGGER work_first AFTER INSERT ON member BEGIN
  INSERT INTO work_change(user_id,at_ms,org,initial)
  SELECT userId,joined,organizationId,1 FROM work_member WHERE id=NEW.id AND joined IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM work_change WHERE user_id=NEW.userId);
  UPDATE work_change SET org=(SELECT organizationId FROM work_member WHERE userId=NEW.userId ORDER BY joined,id LIMIT 1)
    WHERE user_id=NEW.userId AND initial=1 AND at_ms=(SELECT joined FROM work_member WHERE id=NEW.id);
  INSERT OR REPLACE INTO work_change(user_id,at_ms,org)
    SELECT NEW.userId,CAST(unixepoch('subsec')*1000 AS INTEGER),NEW.organizationId
    WHERE EXISTS (SELECT 1 FROM former_worker WHERE user_id=NEW.userId AND org=NEW.organizationId)
    AND (SELECT count(*) FROM work_member WHERE userId=NEW.userId)=1
    AND (SELECT org FROM work_change WHERE user_id=NEW.userId ORDER BY at_ms DESC LIMIT 1) IS NULL;
END;

CREATE TRIGGER work_end BEFORE DELETE ON member
WHEN EXISTS (SELECT 1 FROM work_member WHERE id=OLD.id)
AND EXISTS (SELECT 1 FROM user WHERE id=OLD.userId)
BEGIN
  INSERT OR REPLACE INTO former_worker(org,user_id,left_ms)
    VALUES(OLD.organizationId,OLD.userId,CAST(unixepoch('subsec')*1000 AS INTEGER));
  INSERT OR REPLACE INTO work_change(user_id,at_ms,org)
    SELECT OLD.userId,CAST(unixepoch('subsec')*1000 AS INTEGER),NULL
    WHERE (SELECT org FROM work_change WHERE user_id=OLD.userId ORDER BY at_ms DESC LIMIT 1)=OLD.organizationId;
END;

CREATE TRIGGER work_promote AFTER UPDATE OF metadata ON organization BEGIN
  INSERT INTO work_change(user_id,at_ms,org,initial)
  SELECT userId,joined,organizationId,1 FROM work_member WHERE organizationId=NEW.id AND joined IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM work_change WHERE user_id=work_member.userId);
END;
