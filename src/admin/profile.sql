ALTER TABLE settings ADD COLUMN profile TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(profile));
PRAGMA user_version = 4;
