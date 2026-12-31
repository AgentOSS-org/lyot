-- Local lifetime and daily counters survive history rotation.
-- Day values are Unix seconds at midnight UTC.
CREATE TABLE IF NOT EXISTS usage_days (
  source TEXT NOT NULL, day INTEGER NOT NULL, calls INTEGER NOT NULL,
  input INTEGER NOT NULL, output INTEGER NOT NULL,
  PRIMARY KEY(source,day)
) STRICT, WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS usage_days_expiry ON usage_days(day);

CREATE TABLE IF NOT EXISTS usage_formats (
  format TEXT PRIMARY KEY, calls INTEGER NOT NULL,
  input INTEGER NOT NULL, output INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS revision_times (
  source TEXT NOT NULL, version INTEGER NOT NULL, created INTEGER NOT NULL,
  PRIMARY KEY(source,version),
  FOREIGN KEY(source,version) REFERENCES revisions(source,version) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS stamp_revision AFTER INSERT ON revisions BEGIN
  INSERT INTO revision_times VALUES(NEW.source,NEW.version,unixepoch());
END;
CREATE TABLE IF NOT EXISTS revision_notes (
  source TEXT NOT NULL, version INTEGER NOT NULL, note TEXT NOT NULL,
  PRIMARY KEY(source,version),
  FOREIGN KEY(source,version) REFERENCES revisions(source,version) ON DELETE CASCADE
) STRICT;
INSERT OR IGNORE INTO revision_times
  SELECT source,version,json_extract(note,'$.created') FROM revision_notes
  WHERE json_type(note,'$.created')='integer';

DROP TRIGGER IF EXISTS count_success;
CREATE TRIGGER count_success AFTER INSERT ON events BEGIN
  INSERT INTO usage_local VALUES(NEW.source,1,NEW.input_tokens,NEW.output_tokens,NEW.created)
  ON CONFLICT(source) DO UPDATE SET calls=calls+1,input=input+excluded.input,
    output=output+excluded.output,updated=max(updated,excluded.updated);
  INSERT INTO usage_days VALUES(NEW.source,NEW.created/86400*86400,1,NEW.input_tokens,NEW.output_tokens)
  ON CONFLICT(source,day) DO UPDATE SET calls=calls+1,input=input+excluded.input,
    output=output+excluded.output;
END;
