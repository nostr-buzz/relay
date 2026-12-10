CREATE TABLE publish_limits (
  subject TEXT PRIMARY KEY,
  limits TEXT NOT NULL CHECK (json_valid(limits))
);
PRAGMA user_version = 3;
