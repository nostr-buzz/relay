CREATE TABLE roles (
  name TEXT PRIMARY KEY,
  label TEXT NOT NULL,
  built_in INTEGER NOT NULL CHECK (built_in IN (0,1)),
  permissions TEXT NOT NULL CHECK(json_valid(permissions))
);
INSERT INTO roles (name,label,built_in,permissions) VALUES
 ('super-administrator','Super Administrator',1,'{"read":true,"publish":true,"subscribe":true,"search":true,"sync":true}'),
 ('administrator','Administrator',1,'{"read":true,"publish":true,"subscribe":true,"search":true,"sync":true}'),
 ('moderator','Moderator',1,'{"read":true,"publish":true,"subscribe":true,"search":true,"sync":true}'),
 ('member','Member',1,'{"read":true,"publish":true,"subscribe":true,"search":true,"sync":true}'),
 ('read-only','Read-only User',1,'{"read":true,"publish":false,"subscribe":true,"search":true,"sync":false}'),
 ('guest','Guest',1,'{"read":true,"publish":false,"subscribe":true,"search":false,"sync":false}');
ALTER TABLE users ADD COLUMN role TEXT NOT NULL DEFAULT 'member';
PRAGMA user_version = 2;
