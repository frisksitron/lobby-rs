CREATE TABLE lobby_emotes (
  name_lower  TEXT    PRIMARY KEY,
  name        TEXT    NOT NULL,
  seven_tv_id TEXT    NOT NULL,
  width       INTEGER NOT NULL,
  height      INTEGER NOT NULL,
  animated    INTEGER NOT NULL DEFAULT 0,
  added_by    TEXT    NOT NULL REFERENCES users(id),
  created_at  INTEGER NOT NULL
) STRICT;
