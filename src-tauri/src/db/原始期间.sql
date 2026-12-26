-- rawp 保留原始期间。p 只用于按年月筛选排序，扩展标识与第 99 期同在年末，按 rawp 区分。
-- 旧凭证键、行号、勾选与人工记录均不重写。旧 cover 仍表示连续覆盖的数字上限。
ALTER TABLE entries ADD COLUMN rawp TEXT;
ALTER TABLE entries ADD COLUMN included TEXT NOT NULL DEFAULT '[]';
UPDATE entries SET rawp=CAST(p AS TEXT);
CREATE INDEX original_period ON entries(k,rawp,code);
ALTER TABLE issues ADD COLUMN rawp TEXT;
UPDATE issues SET rawp=CAST(p AS TEXT);
-- 复用旧汇总，不重新扫描全部分录。新汇总按原始期间独立更新。
DROP VIEW monthly;
ALTER TABLE flows RENAME TO old_flows;
CREATE TABLE flows(
 p INTEGER,code TEXT,name TEXT,dr INTEGER,cr INTEGER,src INTEGER,line INTEGER,
 qty REAL,min_unit TEXT,max_unit TEXT,rawp TEXT,PRIMARY KEY(rawp,code));
INSERT INTO flows SELECT *,CAST(p AS TEXT) FROM old_flows;
DROP TABLE old_flows;
CREATE INDEX flow_code ON flows(code,p);
CREATE INDEX flow_period ON flows(p,code);
CREATE VIEW monthly AS
 SELECT p,code,name,sum(dr) dr,sum(cr) cr,src,min(line) line,sum(CAST(qty AS REAL)) qty,min(unit) min_unit,max(unit) max_unit,rawp
 FROM entries WHERE k='J' GROUP BY rawp,code;
UPDATE schema_version SET version=4;
