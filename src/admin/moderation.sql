CREATE TABLE report_reviews (
  id TEXT PRIMARY KEY,
  status TEXT NOT NULL CHECK (status IN ('dismissed', 'actioned')),
  reason TEXT NOT NULL,
  reviewed_at INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE event_retention (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  policy TEXT NOT NULL CHECK (json_valid(policy)),
  last_run INTEGER,
  revision INTEGER NOT NULL DEFAULT 0
);
INSERT INTO event_retention (id,policy) VALUES (1,'null');
PRAGMA user_version = 7;
