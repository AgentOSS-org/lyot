-- Lifetime counters predate day-level measurements. Never infer dates from
-- their last update. Day values are Unix seconds at midnight UTC.
CREATE TABLE usage_days (
  source TEXT NOT NULL, day INTEGER NOT NULL, calls INTEGER NOT NULL,
  input INTEGER NOT NULL, output INTEGER NOT NULL,
  PRIMARY KEY(source,day)
) STRICT, WITHOUT ROWID;
CREATE INDEX usage_days_expiry ON usage_days(day);
CREATE TABLE pending_days (
  client TEXT NOT NULL, source TEXT NOT NULL, day INTEGER NOT NULL,
  calls INTEGER NOT NULL, input INTEGER NOT NULL, output INTEGER NOT NULL,
  dirty INTEGER NOT NULL, PRIMARY KEY(client,source,day)
) STRICT, WITHOUT ROWID;
CREATE INDEX pending_days_expiry ON pending_days(day);
CREATE TABLE remote_days (
  developer TEXT NOT NULL, client TEXT NOT NULL, source TEXT NOT NULL,
  day INTEGER NOT NULL, calls INTEGER NOT NULL, input INTEGER NOT NULL,
  output INTEGER NOT NULL, PRIMARY KEY(source,day,developer,client)
) STRICT, WITHOUT ROWID;
CREATE INDEX remote_days_expiry ON remote_days(day);

-- A sync happens on the client, possibly days after publication. Track
-- this independently from the original author's provenance.
CREATE TABLE revision_times (
  source TEXT NOT NULL, version INTEGER NOT NULL, created INTEGER NOT NULL,
  PRIMARY KEY(source,version),
  FOREIGN KEY(source,version) REFERENCES revisions(source,version) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE TRIGGER stamp_revision AFTER INSERT ON revisions BEGIN
  INSERT INTO revision_times VALUES(NEW.source,NEW.version,unixepoch());
END;
CREATE TABLE IF NOT EXISTS revision_notes (
  source TEXT NOT NULL, version INTEGER NOT NULL, note TEXT NOT NULL,
  PRIMARY KEY(source,version),
  FOREIGN KEY(source,version) REFERENCES revisions(source,version) ON DELETE CASCADE
) STRICT;
INSERT INTO revision_times
  SELECT source,version,json_extract(note,'$.created') FROM revision_notes
  WHERE json_extract(note,'$.team_version') IS NULL AND json_type(note,'$.created')='integer';

DROP TRIGGER IF EXISTS count_success;
CREATE TRIGGER count_success AFTER INSERT ON events BEGIN
  INSERT INTO usage_local VALUES(NEW.source,1,NEW.input_tokens,NEW.output_tokens,NEW.created)
  ON CONFLICT(source) DO UPDATE SET calls=calls+1,input=input+excluded.input,
    output=output+excluded.output,updated=max(updated,excluded.updated);
  INSERT INTO usage_days VALUES(NEW.source,NEW.created/86400*86400,1,NEW.input_tokens,NEW.output_tokens)
  ON CONFLICT(source,day) DO UPDATE SET calls=calls+1,input=input+excluded.input,
    output=output+excluded.output;
  INSERT OR IGNORE INTO usage_clients SELECT project_id,user,lower(hex(randomblob(16))) FROM enrollment;
  INSERT INTO usage_pending SELECT client,NEW.source,1,NEW.input_tokens,NEW.output_tokens,1
    FROM usage_clients JOIN enrollment USING(project_id,user) WHERE enrollment.id=1
  ON CONFLICT(client,source) DO UPDATE SET calls=calls+1,input=input+excluded.input,
    output=output+excluded.output,dirty=1;
  INSERT INTO pending_days SELECT client,NEW.source,NEW.created/86400*86400,1,NEW.input_tokens,NEW.output_tokens,1
    FROM usage_clients JOIN enrollment USING(project_id,user) WHERE enrollment.id=1
  ON CONFLICT(client,source,day) DO UPDATE SET calls=calls+1,input=input+excluded.input,
    output=output+excluded.output,dirty=1;
END;
