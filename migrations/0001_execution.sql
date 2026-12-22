CREATE TABLE store_meta (
  id         INTEGER PRIMARY KEY CHECK (id = 1),
  created_at INTEGER NOT NULL CHECK (created_at > 0)
) STRICT;

CREATE TABLE execution (
  nonce       TEXT    NOT NULL PRIMARY KEY CHECK (length(nonce) = 32),
  proposal_id TEXT    NOT NULL UNIQUE,
  action      TEXT    NOT NULL,
  target      TEXT    NOT NULL,
  envelope    BLOB    NOT NULL,
  state       TEXT    NOT NULL CHECK (state IN ('started', 'succeeded', 'failed', 'unknown')),
  reason      TEXT    NOT NULL,
  detail      TEXT    NOT NULL,
  external_ref TEXT   NOT NULL,
  claimed_at  INTEGER NOT NULL CHECK (claimed_at > 0),
  calling_at  INTEGER,
  finished_at INTEGER,
  notified_at INTEGER,
  resolved_by TEXT    NOT NULL,
  CHECK (state <> 'succeeded' OR calling_at IS NOT NULL),
  CHECK (state <> 'unknown' OR calling_at IS NOT NULL),
  CHECK ((state IN ('succeeded', 'failed')) = (finished_at IS NOT NULL))
) STRICT;

CREATE INDEX execution_open ON execution (action, target) WHERE state IN ('started', 'unknown');
