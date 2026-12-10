CREATE TABLE totp_steps (
  key_id BLOB PRIMARY KEY,
  last_step INTEGER NOT NULL
) WITHOUT ROWID;
PRAGMA user_version = 6;
