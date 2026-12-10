CREATE TABLE statistics_history (
  sampled_at INTEGER PRIMARY KEY,
  statistics TEXT NOT NULL CHECK (json_valid(statistics))
);
PRAGMA user_version = 5;
