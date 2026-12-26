CREATE TABLE flows(
 p INTEGER,code TEXT,name TEXT,dr INTEGER,cr INTEGER,src INTEGER,line INTEGER,
 qty REAL,min_unit TEXT,max_unit TEXT,PRIMARY KEY(p,code));
CREATE INDEX flow_code ON flows(code,p);
CREATE VIEW monthly AS
 SELECT p,code,name,sum(dr) dr,sum(cr) cr,src,min(line) line,sum(CAST(qty AS REAL)) qty,min(unit) min_unit,max(unit) max_unit
 FROM entries WHERE k='J' GROUP BY p,code;
INSERT INTO flows SELECT * FROM monthly;
UPDATE schema_version SET version=3;
