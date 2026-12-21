CREATE TABLE tzav8 (
  user_id TEXT NOT NULL REFERENCES user(id) ON DELETE CASCADE,
  start TEXT NOT NULL,
  end TEXT NOT NULL,
  weekdays TEXT NOT NULL,
  PRIMARY KEY (user_id, start, end)
);
