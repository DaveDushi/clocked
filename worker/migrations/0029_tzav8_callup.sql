-- SQLite requires a table rebuild to expand the document kind constraint.
-- Recreate the child table too so dropping the old parent cannot cascade into live files.
ALTER TABLE tzav8_document RENAME TO tzav8_document_old;
ALTER TABLE tzav8_part RENAME TO tzav8_part_old;

CREATE TABLE tzav8_document (
  id TEXT PRIMARY KEY,
  user_id TEXT NOT NULL,
  start TEXT NOT NULL,
  end TEXT NOT NULL,
  membership_id TEXT,
  kind TEXT NOT NULL CHECK(kind IN ('callup','notice','completion','other')),
  filename TEXT NOT NULL,
  mime TEXT NOT NULL,
  size INTEGER NOT NULL,
  FOREIGN KEY(user_id, start, end) REFERENCES tzav8(user_id, start, end) ON DELETE CASCADE
);
CREATE TABLE tzav8_part (
  document_id TEXT NOT NULL REFERENCES tzav8_document(id) ON DELETE CASCADE,
  part INTEGER NOT NULL,
  data TEXT NOT NULL,
  PRIMARY KEY(document_id, part)
);

INSERT INTO tzav8_document SELECT * FROM tzav8_document_old;
INSERT INTO tzav8_part SELECT * FROM tzav8_part_old;
DROP TABLE tzav8_part_old;
DROP TABLE tzav8_document_old;
CREATE INDEX tzav8_document_owner ON tzav8_document(user_id, start, end);
