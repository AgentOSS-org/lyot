CREATE TABLE settings(
  id INTEGER PRIMARY KEY CHECK(id = 1),
  retention_hours INTEGER NOT NULL CHECK(retention_hours BETWEEN 0 AND 720),
  max_entries INTEGER NOT NULL CHECK(max_entries BETWEEN 1 AND 10000)
) STRICT;
INSERT INTO settings VALUES(1,0,500);

CREATE TABLE revisions(
  source TEXT NOT NULL,
  version INTEGER NOT NULL,
  undo_to INTEGER,
  profile TEXT NOT NULL,
  PRIMARY KEY(source,version)
) STRICT;

-- The sequence is independent of wall time and public IDs. When multiple
-- commands finish within one second, evict in commit order.
CREATE TABLE events(
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  source TEXT NOT NULL,
  created INTEGER NOT NULL,
  format TEXT NOT NULL,
  input_tokens INTEGER NOT NULL,
  output_tokens INTEGER NOT NULL,
  reads INTEGER NOT NULL DEFAULT 0,
  expires INTEGER,
  bytes INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX events_source ON events(source,seq);
CREATE INDEX events_expiration ON events(expires) WHERE expires IS NOT NULL;

-- JSON Pointer segments can reveal private keys. Discard lookups when
-- the entry is removed or its cached payload expires or is evicted.
CREATE TABLE lookups(
  seq INTEGER NOT NULL REFERENCES events(seq) ON DELETE CASCADE,
  path TEXT NOT NULL,
  reads INTEGER NOT NULL,
  PRIMARY KEY(seq,path)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER forget_fields AFTER UPDATE OF expires ON events
WHEN NEW.expires IS NULL
BEGIN
  DELETE FROM lookups WHERE seq=OLD.seq;
END;

-- Only opted-in payloads enter this virtual table. Keeping raw input in the
-- FTS content table eliminates a second complete raw copy.
CREATE VIRTUAL TABLE payload USING fts5(input, output UNINDEXED, profile UNINDEXED);
INSERT INTO payload(payload, rank) VALUES('secure-delete', 1);
PRAGMA application_id=1179332657;
PRAGMA user_version=1;
