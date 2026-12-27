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
fn suspend(c: &Connection, kind: &str, key: &str, reason: &str) -> Result<()> {
    ensure!(c.execute("INSERT INTO pending(kind,summary,reason,original_key,tag,note) SELECT kind,summary,?,key,tag,note FROM marks WHERE kind=? AND key=?",[reason,kind,key])?==1,"挂起的勾选已变化");
    c.execute("DELETE FROM marks WHERE kind=? AND key=?", [kind, key])?;
    Ok(())
}
pub fn pending_marks(c: &Connection) -> Result<serde_json::Value> {
    let mut out = Vec::new();
    for r in sets(c,"SELECT rowid,kind,original_key,summary,reason,tag,note FROM pending WHERE kind IN ('凭证','分录') ORDER BY rowid")?{
        out.push(serde_json::json!({"id":r[0].parse::<i64>()?,"kind":r[1],"originalKey":r[2],"summary":r[3],"reason":r[4],"tag":r[5],"note":r[6]}));
    }
    Ok(serde_json::Value::Array(out))
}
pub fn restore_pending(c: &mut Connection, id: i64, key: &str) -> Result<serde_json::Value> {
    let tx = c.transaction()?;
    let kind: String = tx.query_row(
        "SELECT kind FROM pending WHERE rowid=? AND kind IN ('分录','凭证')",
        [id],
        |r| r.get(0),
    )?;
    let summary =
        signature(&tx, &kind, key)?.ok_or_else(|| anyhow::anyhow!("未找到重新关联的记录"))?;
    ensure!(tx.execute("INSERT OR IGNORE INTO marks(kind,key,summary,tag,note) SELECT kind,?,?,tag,note FROM pending WHERE rowid=?",params![key,summary,id])?==1,"目标已有勾选，请先复核");
    tx.execute("DELETE FROM pending WHERE rowid=?", [id])?;
    tx.commit()?;
    Ok(serde_json::Value::Bool(true))
}
// 在更新原账之前先核对旧记录的唯一性。旧表两笔相同、新表只剩一笔时也不能转移勾选。
pub fn suspend_duplicates(c: &Connection) -> Result<()> {
    let sql = format!(
        "SELECT key,summary FROM marks m JOIN entries e ON e.id=CAST(m.key AS INTEGER)
        WHERE m.kind='分录' AND EXISTS(SELECT 1 FROM scope WHERE k='J' AND rawp=e.rawp)
        AND (SELECT count(*) FROM entries WHERE k='J' AND v=e.v AND {IDENTITY}=m.summary)>1"
    );
    for row in sets(c, &sql)? {
        suspend(c, "分录", &row[0], "旧账存在相同分录，不能唯一对应")?;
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
            suspend(c, kind, key, "来源变化、缺失或不唯一，请复核")?;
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
            "INSERT INTO {out}(p,item,result,code,v,src,line,evidence,rawp) SELECT *,{key} FROM ({select});\n"
        ))
    };
    if !trial {
        add("SELECT #,'导入范围',count(*)||' 行','', '',src,min(line),NULL FROM @ WHERE k IN ('J','B','A','H') AND p=# GROUP BY src");
    }
    add("SELECT #,'序时账全表',CASE WHEN count(*)=0 THEN '未提供' WHEN coalesce(sum(dr),0)=coalesce(sum(cr),0) THEN '相符' ELSE printf('差额 %.4f',(coalesce(sum(dr),0)-coalesce(sum(cr),0))/10000.0) END,'','',src,min(line),json_object('sources',group_concat(DISTINCT src),'bookAmount',CASE WHEN count(*)>0 THEN coalesce(sum(dr),0) END,'refAmount',CASE WHEN count(*)>0 THEN coalesce(sum(cr),0) END) FROM @ WHERE k='J' AND p=#");
    add("SELECT #,'凭证借贷','借贷不平 '||printf('%.4f',(coalesce(sum(dr),0)-coalesce(sum(cr),0))/10000.0),code,v,src,min(line),json_object('sources',group_concat(DISTINCT src),'bookAmount',coalesce(sum(dr),0),'refAmount',coalesce(sum(cr),0)) FROM @ WHERE k='J' AND p=# GROUP BY v HAVING coalesce(sum(dr),0)!=coalesce(sum(cr),0) OR count(dr)+count(cr)=0");
    add("SELECT #,'逐凭证平衡',CASE WHEN EXISTS(SELECT 1 FROM @ WHERE k='J' AND p=#) THEN '相符' ELSE '未提供' END,'','',0,0,NULL WHERE NOT EXISTS(SELECT 1 FROM OUTTAB WHERE rawp=KEY_LITERAL AND item='凭证借贷')".replace("OUTTAB",out).as_str());
    add("SELECT #,'疑似重复',count(*)||' 行，保留原记录',code,v,src,min(line),NULL FROM @ WHERE k='J' AND p=# GROUP BY v,day,code,memo,dr,cr,dims,ref HAVING count(*)>1");
    add("SELECT #,'辅助待核',dims,code,v,src,line,NULL FROM @ WHERE k IN ('J','B','A','H') AND p=# AND (dims LIKE '%未拆分:%' OR dims LIKE '%原文%' OR main='待核' OR ((name LIKE '%应收%' OR code LIKE '1122%') AND dims!='' AND party=''))");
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
        let (debit, credit) = if label == "发生" {
            ("sum(dr)".to_owned(), "sum(cr)".to_owned())
        } else {
            let col = if label == "期初" {
                "opening"
            } else {
                "closing"
            };
            (format!("sum(max({col},0))"), format!("sum(max(-{col},0))"))
        };
        add(&format!("SELECT #,'余额表{label}平衡',CASE WHEN count(*)=0 OR {valid}<count(*) THEN '未提供完整资料' WHEN {calc}=0 THEN '相符' ELSE printf('差额 %.4f',({calc})/10000.0) END,'','',src,min(line),json_object('sources',group_concat(DISTINCT src),'bookAmount',CASE WHEN {valid}=count(*) AND count(*)>0 THEN coalesce({debit},0) END,'refAmount',CASE WHEN {valid}=count(*) AND count(*)>0 THEN coalesce({credit},0) END,'from',min(firstp)) FROM @ a WHERE {leaf}"))
    }
    add("SELECT #,'科目余额变动','期初加净发生不等于期末',code,'',src,line,json_object('bookAmount',opening+coalesce(dr,0)-coalesce(cr,0),'refAmount',closing,'from',firstp,'bookDr',dr,'bookCr',cr,'cover',cover,'included',json(included),'kind',k) FROM @ WHERE k IN ('B','H') AND p=# AND opening+coalesce(dr,0)-coalesce(cr,0)<>closing");
    // 差异和相符摘要取自同一组金额。按各科目的累计起点取数，调整期保留原始标识。
    add(&format!("WITH b AS (
        SELECT code,sum(dr) d,sum(cr) t,min(firstp) f,src,min(line) line,cover,included,group_concat(DISTINCT src) srcs FROM @ a WHERE {leaf} GROUP BY code
    ), journal AS (
        SELECT j.code,sum(j.dr) d,sum(j.cr) t,j.src,min(j.p) start,min(j.line) line,group_concat(DISTINCT j.src) srcs,
            group_concat(DISTINCT CASE WHEN j.p%100>12 THEN j.rawp END) adj
        FROM @ j LEFT JOIN b ON b.code=j.code
        WHERE j.k='J' AND j.p BETWEEN coalesce((SELECT min(f) FROM b),#) AND #+CASE WHEN #%100=12 THEN 87 ELSE 0 END
        AND (j.p BETWEEN coalesce(b.f,(SELECT min(f) FROM b),#) AND # OR
             j.p># AND (j.rawp IN (SELECT value FROM json_each(b.included)) OR j.p<=b.cover AND j.rawp=CAST(j.p AS TEXT)))
        GROUP BY j.code
    ), pairs AS (
        SELECT coalesce(b.code,j.code) code,coalesce(b.f,j.start) firstp,b.cover,b.included,j.adj,
               j.src js,j.line jl,b.src bs,b.line bl,j.srcs jss,b.srcs bss,
               CASE WHEN j.code IS NOT NULL THEN coalesce(j.d,0) END jd,
               CASE WHEN j.code IS NOT NULL THEN coalesce(j.t,0) END jc,
               CASE WHEN b.code IS NOT NULL THEN coalesce(b.d,0) END bd,
               CASE WHEN b.code IS NOT NULL THEN coalesce(b.t,0) END bc
        FROM b FULL JOIN journal j USING(code)
    ), diff AS (SELECT * FROM pairs WHERE jd IS NULL OR bd IS NULL OR jd!=bd OR jc!=bc),
    shown AS (
        SELECT *,CASE WHEN jd IS NULL OR bd IS NULL THEN '未匹配' ELSE printf('借差 %.4f 贷差 %.4f',(bd-jd)/10000.0,(bc-jc)/10000.0) END result FROM diff
        UNION ALL
        SELECT '',min(firstp),max(cover),NULL,group_concat(adj),min(js),NULL,min(bs),NULL,group_concat(jss),group_concat(bss),sum(jd),sum(jc),sum(bd),sum(bc),
               CASE WHEN count(*)=0 THEN '未提供' ELSE '相符' END FROM pairs HAVING NOT EXISTS(SELECT 1 FROM diff)
    )
    SELECT #,'账表发生核对',result,code,'',coalesce(bs,js),coalesce(bl,jl),
        json_object('from',firstp,'cover',cover,'included',json(included),'adj',adj,
            'bookAmount',jd,'refAmount',bd,'bookDr',jd,'bookCr',jc,'refDr',bd,'refCr',bc,
            'bookSrc',js,'bookLine',jl,'refSrc',bs,'refLine',bl,'bookIds',jss,'refIds',bss) FROM shown"));
    add("SELECT #,'累计覆盖','缺少分月资料，累计额不能作本月发生额','','',src,min(line),NULL FROM @ WHERE k='B' AND p=# AND firstp<p AND (SELECT count(DISTINCT p) FROM @ WHERE k='J' AND p BETWEEN (#/100)*100+1 AND #)<#%100 HAVING count(*)>0");
    let subtotal = super::balance::aux_subtotal("@");
    add(&format!("SELECT #,'辅助余额核对',CASE WHEN b.code IS NULL OR b.enabled IN ('否','未启用','0') THEN '范围未确定' WHEN b.closing IS NULL OR h.x IS NULL THEN '未提供期末' WHEN b.closing=h.x THEN '相符' WHEN b.enabled='' AND NOT EXISTS(SELECT 1 FROM @ j WHERE j.p=# AND j.k='J' AND j.code=b.code AND j.dims!='') THEN printf('范围待核，差 %.4f',(b.closing-h.x)/10000.0) ELSE printf('差额 %.4f',(b.closing-h.x)/10000.0) END,h.code,'',h.src,h.line,json_object('bookAmount',b.closing,'refAmount',h.x,'refIds',h.srcs,'bookSrc',b.src,'bookLine',b.line,'from',b.firstp,'cover',b.cover,'included',json(b.included)) FROM (SELECT code,sum(closing) x,src,min(line) line,group_concat(DISTINCT src) srcs FROM @ h WHERE k='H' AND p=# AND NOT {subtotal} GROUP BY code) h LEFT JOIN @ b ON b.k='B' AND b.p=# AND b.code=h.code"));
    add("SELECT #,'辅助余额核对','未提供或范围待核',b.code,'',b.src,b.line,json_object('bookAmount',b.closing,'refAmount',NULL,'refSrc',NULL,'refLine',NULL) FROM @ b WHERE b.p=# AND b.k='B' AND b.enabled IN ('是','启用','1') AND NOT EXISTS(SELECT 1 FROM @ h WHERE h.p=# AND h.k='H' AND h.code=b.code)");
    if !trial {
        add("SELECT #,'辅助范围','未提供辅助余额，无法核对','','',0,0,NULL WHERE NOT EXISTS(SELECT 1 FROM @ WHERE p=# AND k='H')");
        add("SELECT #,'调整期覆盖',CASE WHEN cover<0 THEN '原表已失效，请重核' ELSE '是否已含调整期待核' END,code,'',src,line,NULL FROM @ WHERE k IN ('B','H') AND p=# AND #%100=12 AND cover<=0 AND EXISTS(SELECT 1 FROM entries j WHERE j.k='J' AND j.p BETWEEN #+1 AND #+87)");
        add("SELECT #,'辅助关联','未唯一匹配 '||dims,code,v,src,line,NULL FROM @ WHERE k='A' AND p=# AND link IS NULL");
        add("SELECT #,'辅助冲突',j.dims||' / '||a.dims,a.code,a.v,a.src,a.line,NULL FROM @ a JOIN entries j ON j.id=a.link WHERE a.k='A' AND a.p=# AND a.extra LIKE '冲突%'");
        add("SELECT #,'辅助分配','与主账金额不一致',a.code,a.v,a.src,min(a.line),json_object('bookAmount',j.dr,'refAmount',sum(a.dr),'bookDr',j.dr,'bookCr',j.cr,'refDr',sum(a.dr),'refCr',sum(a.cr),'bookSrc',j.src,'bookLine',j.line) FROM @ a JOIN entries j ON j.id=a.link WHERE a.k='A' AND a.p=# GROUP BY a.link HAVING coalesce(sum(a.dr),0)<>coalesce(j.dr,0) OR coalesce(sum(a.cr),0)<>coalesce(j.cr,0)");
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
    carry(c)
}
// 旧版只保存了差额，升级时从原分录重算，不改原账或勾选。
pub(super) fn rebuild_evidence(c: &Connection) -> Result<()> {
    let periods = sets(
        c,
        "SELECT DISTINCT p FROM issues WHERE item!='状态排除' AND p IS NOT NULL",
    )?;
    if periods.is_empty() {
        return Ok(());
    }
    for r in periods {
        run(c, false, r[0].parse()?)?;
    }
    carry(c)
}
fn carry(c: &Connection) -> Result<()> {
    c.execute_batch("DELETE FROM issues WHERE item='跨年衔接';
 INSERT INTO issues SELECT b.p,'跨年衔接',CASE WHEN a.closing IS NULL OR b.opening IS NULL OR a.cover<0 OR a.cover=0 AND EXISTS(SELECT 1 FROM flows WHERE p BETWEEN a.p+1 AND a.p+87) THEN '待核' WHEN a.closing+coalesce(f.net,0)=b.opening THEN '相符' ELSE printf('差额 %.4f',(a.closing+coalesce(f.net,0)-b.opening)/10000.0) END,b.code,'',b.src,b.line,b.rawp,json_object('bookAmount',a.closing+coalesce(f.net,0),'refAmount',b.opening,'from',b.p-89,'cover',a.cover,'included',json(a.included),'adj',f.adj,'bookIds',f.srcs,'bookSrc',a.src,'bookLine',a.line) FROM entries b LEFT JOIN entries a ON a.k='B' AND a.code=b.code AND a.p=b.p-89 LEFT JOIN (SELECT a.id,group_concat(DISTINCT f.src) srcs,group_concat(DISTINCT f.rawp) adj,sum(coalesce(f.dr,0)-coalesce(f.cr,0)) net FROM entries a JOIN flows f ON a.code=f.code AND f.p BETWEEN a.p+1 AND a.p+87 AND (f.p>a.cover OR f.rawp!=CAST(f.p AS TEXT)) AND f.rawp NOT IN (SELECT value FROM json_each(a.included)) WHERE a.k='B' AND a.p%100=12 GROUP BY a.id) f ON f.id=a.id WHERE b.k='B' AND b.p%100=1;")?;
    Ok(())
}
