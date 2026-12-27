use anyhow::{ensure, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeSet;

pub fn sets(c: &Connection, sql: &str) -> Result<Vec<Vec<String>>> {
    let mut st = c.prepare(sql)?;
    let n = st.column_count();
    let data = st
        .query_map([], |r| {
            (0..n)
                .map(|i| {
                    Ok(match r.get_ref(i)? {
                        rusqlite::types::ValueRef::Integer(v) => v.to_string(),
                        rusqlite::types::ValueRef::Real(v) => v.to_string(),
                        rusqlite::types::ValueRef::Text(v) => {
                            String::from_utf8_lossy(v).into_owned()
                        }
                        _ => String::new(),
                    })
                })
                .collect()
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(data)
}
pub const IDENTITY: &str =
    "json_array(v,day,code,name,memo,dr,cr,dims,qty,unit,price,fx,ref,extra)";
pub fn signature(c: &Connection, kind: &str, key: &str) -> Result<Option<String>> {
    let sql = if kind == "分录" {
        format!("SELECT {IDENTITY} FROM entries WHERE k='J' AND id=?")
    } else {
        format!("SELECT json_group_array(json(x)) FROM (SELECT {IDENTITY} x FROM entries WHERE k='J' AND v=? ORDER BY x) HAVING count(*)>0")
    };
    Ok(c.query_row(&sql, [key], |r| r.get(0)).optional()?)
}
pub fn mark(c: &mut Connection, kind: &str, key: &str) -> Result<()> {
    mark_details(c, kind, key, None, None)
}
pub fn mark_details(
    c: &mut Connection,
    kind: &str,
    key: &str,
    tag: Option<&str>,
    note: Option<&str>,
) -> Result<()> {
    ensure!(matches!(kind, "分录" | "凭证"), "未知标记");
    let tx = c.transaction()?;
    if tag.is_some()
        || note.is_some()
        || tx.execute("DELETE FROM marks WHERE kind=? AND key=?", [kind, key])? == 0
    {
        let summary =
            signature(&tx, kind, key)?.ok_or_else(|| anyhow::anyhow!("无主账匹配记录"))?;
        tx.execute("INSERT INTO marks(kind,key,summary,tag,note) VALUES(?1,?2,?3,coalesce(?4,''),coalesce(?5,''))
 ON CONFLICT(kind,key) DO UPDATE SET tag=coalesce(?4,tag),note=coalesce(?5,note)",params![kind,key,summary,tag,note])?;
    }
    tx.commit()?;
    Ok(())
}
// 在更新原账之前先核对旧记录的唯一性。旧表两笔相同、新表只剩一笔时也不能转移勾选。
pub fn suspend_duplicates(c: &Connection) -> Result<()> {
    let sql = format!(
        "SELECT key,summary FROM marks m JOIN entries e ON e.id=CAST(m.key AS INTEGER)
        WHERE m.kind='分录' AND EXISTS(SELECT 1 FROM scope WHERE k='J' AND rawp=e.rawp)
        AND (SELECT count(*) FROM entries WHERE k='J' AND v=e.v AND {IDENTITY}=m.summary)>1"
    );
    for row in sets(c, &sql)? {
        c.execute(
            "INSERT INTO pending VALUES('分录',?,'旧账存在相同分录，不能唯一对应')",
            [&row[1]],
        )?;
        c.execute("DELETE FROM marks WHERE kind='分录' AND key=?", [&row[0]])?;
    }
    Ok(())
}
pub fn restore(c: &Connection) -> Result<()> {
    let targets = "SELECT kind,key,summary FROM marks WHERE kind='凭证'
        OR NOT EXISTS(SELECT 1 FROM entries WHERE id=CAST(marks.key AS INTEGER))
        OR EXISTS(SELECT 1 FROM entries e JOIN scope s ON s.rawp=e.rawp AND s.k='A'
                  WHERE e.id=CAST(marks.key AS INTEGER))";
    for row in sets(c, targets)? {
        let (kind, key, s) = (&row[0], &row[1], &row[2]);
        let keep = if kind == "凭证" {
            signature(c, kind, key)?.as_ref() == Some(s)
        } else {
            let sql = format!(
                "SELECT count(*),min(id) FROM entries
                WHERE v=json_extract(?1,'$[0]') AND k='J' AND {IDENTITY}=?1"
            );
            let (count, id): (i64, Option<i64>) =
                c.query_row(&sql, [s], |r| Ok((r.get(0)?, r.get(1)?)))?;
            if count == 1 {
                c.execute(
                    "UPDATE marks SET key=? WHERE kind=? AND key=?",
                    params![id, kind, key],
                )?;
            }
            count == 1
        };
        if !keep {
            c.execute(
                "INSERT INTO pending VALUES(?,?,'来源变化、缺失或不唯一，请复核')",
                [kind, s],
            )?;
            c.execute("DELETE FROM marks WHERE kind=? AND key=?", [kind, key])?;
        }
    }
    Ok(())
}
pub fn journal_only(c: &Connection) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM flows) AND NOT EXISTS(SELECT 1 FROM entries WHERE k='B')",
        [],
        |r| r.get(0),
    )?)
}

// 试算与正式体检共用一套检查，缺资料不能判为相符。
pub fn run(c: &Connection, trial: bool, p: i64) -> Result<()> {
    let (rows, out) = if trial {
        ("stage", "trial")
    } else {
        ("entries", "issues")
    };
    if !trial {
        c.execute("DELETE FROM issues WHERE p=? AND item!='状态排除'", [p])?;
    }
    if p % 100 == 99 {
        for key in sets(c, &format!("SELECT DISTINCT rawp FROM {rows} WHERE p={p}"))? {
            run_period(c, trial, p, &key[0], rows, out)?;
        }
        return Ok(());
    }
    run_period(c, trial, p, &p.to_string(), rows, out)
}

fn run_period(c: &Connection, trial: bool, p: i64, key: &str, rows: &str, out: &str) -> Result<()> {
    let mut sql = String::new();
    let key = super::query::quote(key);
    let rows = if p % 100 == 99 {
        format!("(SELECT * FROM {rows} WHERE rawp=KEY_LITERAL)")
    } else {
        rows.to_owned()
    };
    let mut add = |select: &str| {
        let select = select
            .replace('#', &p.to_string())
            .replace('@', &rows)
            .replace("KEY_LITERAL", &key);
        sql.push_str(&format!(
            "INSERT INTO {out} SELECT *,{key} FROM ({select});\n"
        ))
    };
    if !trial {
        add("SELECT #,'导入范围',count(*)||' 行','', '',src,min(line) FROM @ WHERE k IN ('J','B','A','H') AND p=# GROUP BY src");
    }
    add("SELECT #,'序时账全表',CASE WHEN count(*)=0 THEN '未提供' WHEN coalesce(sum(dr),0)=coalesce(sum(cr),0) THEN '相符' ELSE printf('差额 %.4f',(coalesce(sum(dr),0)-coalesce(sum(cr),0))/10000.0) END,'','',min(src),min(line) FROM @ WHERE k='J' AND p=#");
    add("SELECT #,'凭证借贷','借贷不平 '||printf('%.4f',(coalesce(sum(dr),0)-coalesce(sum(cr),0))/10000.0),code,v,src,min(line) FROM @ WHERE k='J' AND p=# GROUP BY v HAVING coalesce(sum(dr),0)!=coalesce(sum(cr),0) OR count(dr)+count(cr)=0");
    add("SELECT #,'逐凭证平衡',CASE WHEN EXISTS(SELECT 1 FROM @ WHERE k='J' AND p=#) THEN '相符' ELSE '未提供' END,'','',0,0 WHERE NOT EXISTS(SELECT 1 FROM OUTTAB WHERE rawp=KEY_LITERAL AND item='凭证借贷')".replace("OUTTAB",out).as_str());
    add("SELECT #,'疑似重复',count(*)||' 行，保留原记录',code,v,src,min(line) FROM @ WHERE k='J' AND p=# GROUP BY v,day,code,memo,dr,cr,dims,ref HAVING count(*)>1");
    add("SELECT #,'辅助待核',dims,code,v,src,line FROM @ WHERE k IN ('J','B','A','H') AND p=# AND (dims LIKE '%未拆分:%' OR dims LIKE '%原文%' OR main='待核' OR ((name LIKE '%应收%' OR code LIKE '1122%') AND dims!='' AND party=''))");
    let leaf="k='B' AND p=# AND NOT EXISTS(SELECT 1 FROM @ b WHERE b.k='B' AND b.p=# AND b.code>a.code AND b.code<a.code||char(1114111))";
    for (label, calc, valid) in [
        ("期初", "sum(opening)", "count(opening)"),
        (
            "发生",
            "coalesce(sum(dr),0)-coalesce(sum(cr),0)",
            "count(coalesce(dr,cr))",
        ),
        ("期末", "sum(closing)", "count(closing)"),
    ] {
        add(&format!("SELECT #,'余额表{label}平衡',CASE WHEN count(*)=0 OR {valid}<count(*) THEN '未提供完整资料' WHEN {calc}=0 THEN '相符' ELSE printf('差额 %.4f',({calc})/10000.0) END,'','',src,min(line) FROM @ a WHERE {leaf}"))
    }
    add("SELECT #,'科目余额变动','期初加净发生不等于期末',code,'',src,line FROM @ WHERE k IN ('B','H') AND p=# AND opening+coalesce(dr,0)-coalesce(cr,0)<>closing");
    let covered = if p % 100 == 12 {
        " OR (p BETWEEN #+1 AND #+87 AND EXISTS(SELECT 1 FROM b WHERE b.code=j.code AND (j.rawp IN (SELECT value FROM json_each(b.included)) OR j.p<=b.cover AND j.rawp=CAST(j.p AS TEXT))))"
    } else {
        ""
    };
    add(&format!("WITH b AS (SELECT code,sum(dr) d,sum(cr) t,min(firstp) f,src,line,cover,included FROM @ a WHERE {leaf} GROUP BY code),
 j AS (SELECT code,sum(dr) d,sum(cr) t,src,min(line) line FROM @ j WHERE k='J' AND (p BETWEEN coalesce((SELECT min(f) FROM b),#) AND # {covered}) GROUP BY code)
 SELECT #,'账表发生核对',CASE WHEN b.code IS NULL OR j.code IS NULL THEN '未匹配' ELSE printf('借差 %.4f 贷差 %.4f',(coalesce(b.d,0)-coalesce(j.d,0))/10000.0,(coalesce(b.t,0)-coalesce(j.t,0))/10000.0) END,
 coalesce(b.code,j.code),'',coalesce(b.src,j.src),coalesce(b.line,j.line) FROM b FULL JOIN j USING(code)
 WHERE b.code IS NULL OR j.code IS NULL OR coalesce(b.d,0)!=coalesce(j.d,0) OR coalesce(b.t,0)!=coalesce(j.t,0)"));
    add(&format!("SELECT #,'账表发生核对',CASE WHEN EXISTS(SELECT 1 FROM @ WHERE k='B' AND p=#) AND EXISTS(SELECT 1 FROM @ WHERE k='J' AND p=#) THEN '相符' ELSE '未提供' END,'','',0,0 WHERE NOT EXISTS(SELECT 1 FROM {out} WHERE item='账表发生核对' AND rawp=KEY_LITERAL)"));
    add("SELECT #,'累计覆盖','缺少分月资料，累计额不能作本月发生额','','',src,min(line) FROM @ WHERE k='B' AND p=# AND firstp<p AND (SELECT count(DISTINCT p) FROM @ WHERE k='J' AND p BETWEEN (#/100)*100+1 AND #)<#%100 HAVING count(*)>0");
    let subtotal = super::balance::aux_subtotal("@");
    add(&format!("SELECT #,'辅助余额核对',CASE WHEN b.code IS NULL OR b.enabled IN ('否','未启用','0') THEN '范围未确定' WHEN b.closing IS NULL OR h.x IS NULL THEN '未提供期末' WHEN b.closing=h.x THEN '相符' WHEN b.enabled='' AND NOT EXISTS(SELECT 1 FROM @ j WHERE j.p=# AND j.k='J' AND j.code=b.code AND j.dims!='') THEN printf('范围待核，差 %.4f',(b.closing-h.x)/10000.0) ELSE printf('差额 %.4f',(b.closing-h.x)/10000.0) END,h.code,'',h.src,h.line FROM (SELECT code,sum(closing) x,src,min(line) line FROM @ h WHERE k='H' AND p=# AND NOT {subtotal} GROUP BY code) h LEFT JOIN @ b ON b.k='B' AND b.p=# AND b.code=h.code"));
    add("SELECT #,'辅助余额核对','未提供或范围待核',b.code,'',b.src,b.line FROM @ b WHERE b.p=# AND b.k='B' AND b.enabled IN ('是','启用','1') AND NOT EXISTS(SELECT 1 FROM @ h WHERE h.p=# AND h.k='H' AND h.code=b.code)");
    if !trial {
        add("SELECT #,'辅助范围','未提供辅助余额，无法核对','','',0,0 WHERE NOT EXISTS(SELECT 1 FROM @ WHERE p=# AND k='H')");
        add("SELECT #,'调整期覆盖',CASE WHEN cover<0 THEN '原表已失效，请重核' ELSE '是否已含调整期待核' END,code,'',src,line FROM @ WHERE k IN ('B','H') AND p=# AND #%100=12 AND cover<=0 AND EXISTS(SELECT 1 FROM entries j WHERE j.k='J' AND j.p BETWEEN #+1 AND #+87)");
        add("SELECT #,'辅助关联','未唯一匹配 '||dims,code,v,src,line FROM @ WHERE k='A' AND p=# AND link IS NULL");
        add("SELECT #,'辅助冲突',j.dims||' / '||a.dims,a.code,a.v,a.src,a.line FROM @ a JOIN entries j ON j.id=a.link WHERE a.k='A' AND a.p=# AND a.extra LIKE '冲突%'");
        add("SELECT #,'辅助分配','与主账金额不一致',a.code,a.v,a.src,min(a.line) FROM @ a JOIN entries j ON j.id=a.link WHERE a.k='A' AND a.p=# GROUP BY a.link HAVING coalesce(sum(a.dr),0)<>coalesce(j.dr,0) OR coalesce(sum(a.cr),0)<>coalesce(j.cr,0)");
    }
    c.execute_batch(&sql)?;
    Ok(())
}
pub fn refresh(c: &Connection, periods: &BTreeSet<i64>) -> Result<()> {
    for &p in periods {
        c.execute_batch(&format!("UPDATE entries SET extra='' WHERE k='A' AND p={p}; UPDATE entries AS a SET link=(SELECT CASE WHEN count(*)=1 THEN min(id) END FROM entries j WHERE j.k='J' AND j.v=a.v AND j.code=a.code AND j.day=a.day AND (a.ref='' OR j.ref=a.ref)) WHERE a.k='A' AND a.p={p};
 UPDATE entries AS j SET extra=coalesce((SELECT group_concat(a.dims,'；') FROM entries a WHERE a.link=j.id),'') WHERE j.k='J' AND j.p={p} AND (extra!='' OR EXISTS(SELECT 1 FROM entries WHERE p={p} AND k='A'));"))?;
        let mut stmt=c.prepare("SELECT a.id,a.dims,j.dims FROM entries a JOIN entries j ON a.link=j.id WHERE a.k='A' AND a.p=?")?;
        let mut update = c.prepare("UPDATE entries SET extra=? WHERE id=?")?;
        let mut rows = stmt.query([p])?;
        while let Some(r) = rows.next()? {
            let a: String = r.get(1)?;
            let j: String = r.get(2)?;
            let mut extra = vec![];
            let mut conflict = false;
            for part in j.split('；').filter(|v| !v.is_empty()) {
                let Some((k, _)) = part.split_once(':') else {
                    continue;
                };
                if a.split('；').any(|s| s == part) {
                    continue;
                }
                if a.split('；')
                    .any(|s| s.split_once(':').is_some_and(|(x, _)| x == k))
                {
                    conflict = true;
                } else {
                    extra.push(part)
                }
            }
            let label = if conflict {
                format!("冲突 {j}")
            } else {
                extra.join("；")
            };
            update.execute(params![label, r.get::<_, i64>(0)?])?;
        }
        run(c, false, p)?;
        if p % 100 > 12
            && !periods.contains(&(p / 100 * 100 + 12))
            && c.query_row(
                "SELECT EXISTS(SELECT 1 FROM entries WHERE k='B' AND p=?)",
                [p / 100 * 100 + 12],
                |r| r.get::<_, bool>(0),
            )?
        {
            run(c, false, p / 100 * 100 + 12)?;
        }
    }
    c.execute_batch("DELETE FROM issues WHERE item='跨年衔接';
 INSERT INTO issues SELECT b.p,'跨年衔接',CASE WHEN a.closing IS NULL OR b.opening IS NULL OR a.cover<0 OR a.cover=0 AND EXISTS(SELECT 1 FROM flows WHERE p BETWEEN a.p+1 AND a.p+87) THEN '待核' WHEN a.closing+coalesce(f.net,0)=b.opening THEN '相符' ELSE printf('差额 %.4f',(a.closing+coalesce(f.net,0)-b.opening)/10000.0) END,b.code,'',b.src,b.line,b.rawp FROM entries b LEFT JOIN entries a ON a.k='B' AND a.code=b.code AND a.p=b.p-89 LEFT JOIN (SELECT a.id,sum(coalesce(f.dr,0)-coalesce(f.cr,0)) net FROM entries a JOIN flows f ON a.code=f.code AND f.p BETWEEN a.p+1 AND a.p+87 AND (f.p>a.cover OR f.rawp!=CAST(f.p AS TEXT)) AND f.rawp NOT IN (SELECT value FROM json_each(a.included)) WHERE a.k='B' AND a.p%100=12 GROUP BY a.id) f ON f.id=a.id WHERE b.k='B' AND b.p%100=1;")?;
    Ok(())
}
