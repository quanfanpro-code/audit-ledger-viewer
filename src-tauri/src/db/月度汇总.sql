-- 视图和已缓存的旧账汇总使用相同缺数口径，真实零数量仍可参与合计。
DROP VIEW IF EXISTS monthly;
CREATE VIEW monthly AS
 SELECT p,code,name,sum(dr) dr,sum(cr) cr,src,min(line) line,
 CASE WHEN count(*) FILTER(WHERE (ifnull(dr,0)<>0 OR ifnull(cr,0)<>0) AND nullif(trim(qty),'') IS NULL)=0 THEN sum(CAST(qty AS REAL)) END qty,
 min(unit) min_unit,max(unit) max_unit,rawp
 FROM entries WHERE k='J' GROUP BY rawp,code;
UPDATE flows SET qty=NULL WHERE qty IS NOT NULL AND (rawp,code) IN
 (SELECT rawp,code FROM entries WHERE k='J' AND (ifnull(dr,0)<>0 OR ifnull(cr,0)<>0)
  AND nullif(trim(qty),'') IS NULL);
