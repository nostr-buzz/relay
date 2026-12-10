CREATE TABLE settings (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  mode TEXT NOT NULL CHECK (mode IN ('public', 'private', 'hybrid')),
  registration_open INTEGER NOT NULL DEFAULT 0 CHECK (registration_open IN (0,1))
);
INSERT INTO settings (id, mode) VALUES (1, 'hybrid');
CREATE TABLE users (
  pubkey TEXT PRIMARY KEY,
  display_name TEXT NOT NULL DEFAULT '',
  notes TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL CHECK (status IN ('pending', 'active', 'suspended', 'blocked', 'rejected')),
  created_at INTEGER NOT NULL,
  approved_at INTEGER,
  expires_at INTEGER,
  can_read INTEGER NOT NULL DEFAULT 1,
  can_publish INTEGER NOT NULL DEFAULT 1,
  can_subscribe INTEGER NOT NULL DEFAULT 1,
  can_search INTEGER NOT NULL DEFAULT 1,
  can_sync INTEGER NOT NULL DEFAULT 0,
  allowed_kinds TEXT
);
CREATE INDEX users_status_pubkey ON users (status, pubkey);
CREATE TABLE membership_challenges (
  challenge TEXT PRIMARY KEY,
  expires_at INTEGER NOT NULL
);
CREATE INDEX membership_challenges_expiry ON membership_challenges(expires_at);
CREATE TABLE invitations (
  id TEXT PRIMARY KEY,
  digest BLOB NOT NULL UNIQUE,
  pubkey TEXT,
  expires_at INTEGER NOT NULL,
  used_at INTEGER,
  revoked_at INTEGER
);
CREATE TABLE credentials (
  id TEXT PRIMARY KEY,
  digest BLOB NOT NULL UNIQUE,
  label TEXT NOT NULL,
  scopes TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  revoked_at INTEGER,
  browser INTEGER NOT NULL
);
CREATE INDEX credentials_expiry ON credentials (expires_at);
CREATE TABLE audit (
  id INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  actor TEXT NOT NULL,
  action TEXT NOT NULL,
  target TEXT NOT NULL,
  request_id TEXT NOT NULL,
  status INTEGER NOT NULL,
  changes TEXT NOT NULL
);
CREATE INDEX audit_login_window ON audit (action, status, ts);
PRAGMA user_version = 1;
