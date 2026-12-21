CREATE TABLE tzav8_document (
  id TEXT PRIMARY KEY,
  user_id TEXT NOT NULL,
  start TEXT NOT NULL,
  end TEXT NOT NULL,
  membership_id TEXT,
  kind TEXT NOT NULL CHECK(kind IN ('notice','completion','other')),
  filename TEXT NOT NULL,
  mime TEXT NOT NULL,
  size INTEGER NOT NULL,
  FOREIGN KEY(user_id, start, end) REFERENCES tzav8(user_id, start, end) ON DELETE CASCADE
);
CREATE INDEX tzav8_document_owner ON tzav8_document(user_id, start, end);

-- Keep each encoded part below D1's per-row limit.
CREATE TABLE tzav8_part (
  document_id TEXT NOT NULL REFERENCES tzav8_document(id) ON DELETE CASCADE,
  part INTEGER NOT NULL,
  data TEXT NOT NULL,
  PRIMARY KEY(document_id, part)
);
ALTER TABLE tzav8 ADD COLUMN membership_id TEXT;
UPDATE tzav8 SET membership_id = (
  SELECT m.id FROM member m JOIN organization o ON o.id = m.organizationId
  WHERE m.userId = tzav8.user_id
  ORDER BY CASE WHEN json_valid(o.metadata) THEN
    CASE WHEN json_extract(o.metadata, '$.plan') IN ('team', 'teamplus', 'enterprise') THEN 0 ELSE 1 END
    ELSE 1 END, m.createdAt, m.id LIMIT 1
);
