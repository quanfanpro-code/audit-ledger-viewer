use crate::importer::dims;
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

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
// 补新不会替换主账。只更新原签名仍可核实、且新辅助确实挂到的分录和凭证。
pub fn supplement_marks(c: &Connection, before: &[(String, String, String)]) -> Result<()> {
    for (kind, key, old) in before {
        let now = signature(c, kind, key)?.ok_or_else(|| anyhow::anyhow!("补新后主账缺失"))?;
        if &now != old
            && c.execute(
                "UPDATE marks SET summary=? WHERE kind=? AND key=? AND summary=?",
                params![now, kind, key, old],
            )? == 0
        {
            suspend(c, kind, key, "补新前来源特征已变化，请复核")?;
        }
    }
    Ok(())
}
pub fn affected_marks(c: &Connection) -> Result<Vec<(String, String, String)>> {
    let mut before = Vec::new();
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM marks) AND EXISTS(SELECT 1 FROM scope WHERE k='A')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(before);
    }
    // 首次补入辅助、且原主账不替换时，可用原分录编号证明勾选仍属于同一笔。
    for r in sets(c,"SELECT DISTINCT m.kind,m.key FROM stage a
        JOIN entries j ON j.k='J' AND j.v=a.v AND j.code=a.code AND j.day=a.day
        JOIN marks m ON (m.kind='分录' AND m.key=CAST(j.id AS TEXT)) OR (m.kind='凭证' AND m.key=j.v)
        WHERE a.k='A' AND NOT EXISTS(SELECT 1 FROM scope s WHERE s.k='J' AND s.rawp=a.rawp)
        AND NOT EXISTS(SELECT 1 FROM entries old WHERE old.k='A' AND old.rawp=a.rawp)")? {
        if let Some(sig)=signature(c,&r[0],&r[1])? {before.push((r[0].clone(),r[1].clone(),sig))}
    }
    Ok(before)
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
fn run(c: &Connection, p: i64) -> Result<()> {
    c.execute(
        "DELETE FROM issues WHERE p=? AND item NOT IN ('状态排除','升级核验')",
        [p],
    )?;
    if p % 100 == 99 {
        for key in sets(c, &format!("SELECT DISTINCT rawp FROM entries WHERE p={p}"))? {
            run_period(c, p, &key[0])?;
        }
        return Ok(());
    }
    run_period(c, p, &p.to_string())
}
fn balance_amounts(r: &rusqlite::Row<'_>) -> rusqlite::Result<Amounts> {
    let (d, t): (Option<i64>, Option<i64>) = (r.get(2)?, r.get(3)?);
    Ok(Amounts([
        r.get(1)?,
        d.or(t.map(|_| 0)),
        t.or(d.map(|_| 0)),
        r.get(4)?,
    ]))
}

// 与余额表一样，有直接记账的两位编码不能当作历史分类小计。
fn summary_candidate(
    c: &Connection,
    code: &str,
    name: &str,
    first: i64,
    p: i64,
    staged: bool,
) -> Result<bool> {
    if !super::balance::summary_label(code, name) {
        return Ok(false);
    }
    let posted = |table: &str| {
        c.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM {table} WHERE k='J' AND code=? AND p BETWEEN ? AND ?)"
            ),
            params![code, first, if p % 100 == 12 { p + 87 } else { p }],
            |r| r.get::<_, bool>(0),
        )
    };
    Ok(!posted("entries")? && (!staged || !posted("stage")?))
}

pub(crate) fn excluded_balances(
    c: &Connection,
    table: &str,
    p: i64,
    key: &str,
) -> Result<Vec<i64>> {
    let mut stmt = c.prepare_cached(&format!(
        "SELECT code,opening,dr,cr,closing,rowid,firstp,coalesce(name,'') FROM {table}
        WHERE k='B' AND p=?1 AND (?1%100<>99 OR rawp=?2)"
    ))?;
    let mut rows = stmt.query(params![p, key])?;
    let mut groups = BTreeMap::<
        i64,
        (
            BTreeMap<String, Amounts>,
            Vec<String>,
            BTreeMap<String, i64>,
        ),
    >::new();
    while let Some(row) = rows.next()? {
        let code: String = row.get(0)?;
        let first = row.get(6)?;
        let (balances, summaries, ids) = groups.entry(first).or_default();
        if summary_candidate(
            c,
            &code,
            row.get_ref(7)?.as_str()?,
            first,
            p,
            table == "stage",
        )? {
            summaries.push(code.clone());
        }
        ids.insert(code.clone(), row.get(5)?);
        balances.insert(code, balance_amounts(row)?);
    }
    let mut excluded = vec![];
    for (balances, summaries, ids) in groups.into_values() {
        excluded.extend(
            super::balance::non_leaves(&balances, &summaries)?
                .keys()
                .map(|k| ids[k]),
        );
    }
    Ok(excluded)
}

fn adjustment_match() -> String {
    let child = super::balance::CHILD_SQL;
    format!(
        "j.kind=b.k AND (j.code=b.code OR ({child}))
        AND (b.k='B' OR b.dims=j.dims OR b.dims!='' AND NOT EXISTS(
            SELECT 1 FROM json_each('['||replace(json_quote(b.dims),'；','\",\"')||']') d
            WHERE instr('；'||j.dims||'；','；'||d.value||'；')=0))"
    )
}

// 体检证据与跨年衔接共用原始调整期。凭证优先，独立表仅补未覆盖的末级。
fn adjustment_sources(c: &Connection, dec: i64, end: i64) -> Result<String> {
    let aux = super::balance::aux_flows(c)?;
    let dims = effective("entries");
    let matches = adjustment_match();
    let period = if end > dec + 87 {
        format!("(p BETWEEN {dec}+1 AND {dec}+87 OR p BETWEEN {dec}+101 AND {end})")
    } else {
        format!("p BETWEEN {dec}+1 AND {end}")
    };
    let leaves = super::balance::aux_leaves(c, &format!("({period}) AND firstp=p"))?;
    Ok(format!("WITH journals AS (
        SELECT 'B' kind,p,code,rawp,dr,cr,dims,day,v,memo,ref,name,qty,unit,price,fx,src,line,NULL opening,NULL closing,pairs
        FROM entries WHERE k='J' AND {period}
        UNION ALL
        SELECT 'H',p,code,rawp,dr,cr,{dims},day,v,memo,ref,name,qty,unit,price,fx,src,line,NULL,NULL,pairs
        FROM entries WHERE {period} AND ({aux})
    ), raw_sheets AS (
        SELECT * FROM entries WHERE k IN ('B','H') AND {period} AND cover>=0 AND firstp=p
        AND (coalesce(dr,cr) IS NOT NULL OR opening IS NOT NULL AND closing IS NOT NULL)
    ), sheets AS (
        SELECT k,k kind,p,code,rawp,dr,cr,dims,day,v,memo,ref,name,qty,unit,price,fx,src,line,opening,closing,pairs
        FROM raw_sheets h WHERE 1=1 {leaves}
    ), standalone AS (
        SELECT kind,p,code,rawp,dr,cr,dims,day,v,memo,ref,name,qty,unit,price,fx,src,line,opening,closing,pairs
        FROM sheets b WHERE NOT EXISTS(SELECT 1 FROM journals j WHERE j.rawp=b.rawp AND {matches})
        AND NOT EXISTS(SELECT 1 FROM sheets j WHERE j.rawp=b.rawp AND j.code<>b.code AND {matches})
    ), totals AS (
        SELECT kind k,rawp,code,CASE WHEN kind='H' THEN dims ELSE '' END dims,
            sum(ifnull(dr,0)) dr,sum(ifnull(cr,0)) cr FROM journals
        GROUP BY kind,rawp,code,CASE WHEN kind='H' THEN dims ELSE '' END
    ), covered AS (
        SELECT b.k,b.rawp,b.code,b.dims FROM totals b JOIN standalone j ON j.rawp=b.rawp AND {matches}
        GROUP BY b.k,b.rawp,b.code,b.dims
        HAVING CASE WHEN count(coalesce(j.dr,j.cr))=count(*)
            THEN sum(ifnull(j.dr,0))=b.dr AND sum(ifnull(j.cr,0))=b.cr
            ELSE sum(CASE WHEN coalesce(j.dr,j.cr) IS NULL THEN j.closing-j.opening
                ELSE ifnull(j.dr,0)-ifnull(j.cr,0) END)=b.dr-b.cr END
    ), adj AS (
        SELECT * FROM journals j WHERE NOT EXISTS(SELECT 1 FROM covered b
            WHERE b.k=j.kind AND b.rawp=j.rawp AND b.code=j.code AND (b.k='B' OR b.dims=j.dims))
        UNION ALL SELECT * FROM standalone
    )"))
}

fn adjustment_part(sheet: bool) -> String {
    let balances = if sheet { ",opening,closing" } else { "" };
    format!("json_array(code,rawp,day,v,name,memo,dr,cr,dims,ref,qty,unit,price,fx{balances})")
}

fn run_period(c: &Connection, p: i64, key: &str) -> Result<()> {
    let rows = "entries";
    let excluded = json!(excluded_balances(c, "entries", p, key)?);
    let mut sql = String::new();
    let key = super::query::quote(key);
    let rows = if p % 100 == 99 {
        format!("(SELECT * FROM {rows} WHERE rawp=KEY_LITERAL)")
    } else {
        rows.to_owned()
    };
    let mut add = |state: &str, select: &str| {
        let select = select
            .replace('#', &p.to_string())
            .replace('@', &rows)
            .replace("KEY_LITERAL", &key);
        sql.push_str(&format!(
            "INSERT INTO issues(p,item,result,code,v,src,line,evidence,rawp,raw_period,status,group_key,row_count) SELECT *,{key},{key},{state},json_array(item,CASE WHEN item!='多维辅助' THEN {key} END,json_extract(evidence,'$.from'),code,CASE WHEN item LIKE '辅助%' OR item='导入范围' THEN src END,coalesce(json_extract(evidence,'$.object'),v)),coalesce(json_extract(evidence,'$.rows'),1) FROM (WITH parts(p,item,result,code,v,src,line,evidence) AS ({select}) SELECT * FROM parts);\n"
        ))
    };
    {
        add("'说明'","SELECT #,'导入范围',count(*)||' 行','', '',src,min(line),json_object('rows',count(*)) FROM @ WHERE k IN ('J','B','A','H') AND p=# GROUP BY src");
    }
    let compared="CASE WHEN json_extract(evidence,'$.bookAmount') IS NULL OR json_extract(evidence,'$.refAmount') IS NULL THEN '未执行' WHEN json_extract(evidence,'$.bookAmount')=json_extract(evidence,'$.refAmount') THEN '已相符' WHEN json_extract(evidence,'$.scope')=0 THEN '待核实' ELSE '有差异' END";
    add(compared,"SELECT #,'序时账全表',CASE WHEN count(*)=0 THEN '未提供' WHEN coalesce(sum(dr),0)=coalesce(sum(cr),0) THEN '相符' ELSE printf('差额 %.4f',(coalesce(sum(dr),0)-coalesce(sum(cr),0))/10000.0) END,'','',src,min(line),json_object('rows',count(*),'sources',group_concat(DISTINCT src),'bookAmount',CASE WHEN count(*)>0 THEN coalesce(sum(dr),0) END,'refAmount',CASE WHEN count(*)>0 THEN coalesce(sum(cr),0) END) FROM @ WHERE k='J' AND p=#");
    add("'有差异'","SELECT #,'凭证借贷','借贷不平 '||printf('%.4f',(coalesce(sum(dr),0)-coalesce(sum(cr),0))/10000.0),code,v,src,min(line),json_object('rows',count(*),'sources',group_concat(DISTINCT src),'bookAmount',coalesce(sum(dr),0),'refAmount',coalesce(sum(cr),0)) FROM @ WHERE k='J' AND p=# GROUP BY v HAVING coalesce(sum(dr),0)!=coalesce(sum(cr),0) OR count(dr)+count(cr)=0");
    add("CASE WHEN json_extract(evidence,'$.rows')>0 THEN '已相符' ELSE '未执行' END","SELECT #,'逐凭证平衡',CASE WHEN EXISTS(SELECT 1 FROM @ WHERE k='J' AND p=#) THEN '相符' ELSE '未提供' END,'','',0,0,json_object('rows',(SELECT count(*) FROM @ WHERE k='J' AND p=#)) WHERE NOT EXISTS(SELECT 1 FROM issues WHERE rawp=KEY_LITERAL AND item='凭证借贷')");
    add("'待核实'","SELECT #,'疑似重复',count(*)||' 行，保留原记录',code,v,src,min(line),json_object('rows',count(*),'object',min(id),'memberCount',count(*)) FROM @ WHERE k='J' AND p=# GROUP BY v,day,code,memo,dr,cr,dims,ref HAVING count(*)>1");
    add("'待核实'","SELECT #,'辅助待核',dims,code,v,src,line,json_object('id',id,'object',dims) FROM @ WHERE k IN ('J','B','A','H') AND p=# AND unparsed_dims(dims)");
    let leaf = format!("k='B' AND p=# AND id NOT IN (SELECT value FROM json_each('{excluded}'))");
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
        add(compared,&format!("SELECT #,'余额表{label}平衡',CASE WHEN count(*)=0 OR {valid}<count(*) THEN '未提供完整资料' WHEN {calc}=0 THEN '相符' ELSE printf('差额 %.4f',({calc})/10000.0) END,'','',src,min(line),json_object('rows',count(*),'sources',group_concat(DISTINCT src),'bookAmount',CASE WHEN {valid}=count(*) AND count(*)>0 THEN coalesce({debit},0) END,'refAmount',CASE WHEN {valid}=count(*) AND count(*)>0 THEN coalesce({credit},0) END,'from',min(firstp)) FROM @ a WHERE {leaf} GROUP BY firstp"))
    }
    add(compared,"SELECT #,'科目余额变动',CASE WHEN dr IS NULL AND cr IS NULL THEN '未提供借贷发生额' ELSE '期初加净发生不等于期末' END,code,'',src,line,json_object('object',dims,'bookAmount',CASE WHEN dr IS NOT NULL OR cr IS NOT NULL THEN opening+coalesce(dr,0)-coalesce(cr,0) END,'refAmount',closing,'from',firstp,'bookDr',dr,'bookCr',cr,'cover',cover,'included',json(included),'kind',k) FROM @ WHERE k IN ('B','H') AND p=# AND opening IS NOT NULL AND closing IS NOT NULL AND (dr IS NULL AND cr IS NULL OR opening+coalesce(dr,0)-coalesce(cr,0)<>closing)");
    add("'说明'","SELECT #,'多维辅助',count(*)||' 行挂接多个维度',code,'',src,min(line),json_object('rows',count(*)) FROM @ WHERE p=# AND instr(dims,'；')>0 AND NOT unparsed_dims(dims) GROUP BY code");
    add(compared,"SELECT #,'辅助余额核对','未提供或范围待核',b.code,'',b.src,b.line,json_object('from',b.firstp,'bookAmount',b.closing,'refAmount',NULL,'refSrc',NULL,'refLine',NULL) FROM @ b WHERE b.p=# AND b.k='B' AND b.enabled IN ('是','启用','1') AND NOT EXISTS(SELECT 1 FROM @ h WHERE h.p=# AND h.k='H' AND h.code=b.code AND h.firstp=b.firstp)");
    {
        add("'未执行'","SELECT #,'辅助范围','未提供辅助余额，无法核对','','',0,0,json_object('rows',0) WHERE NOT EXISTS(SELECT 1 FROM @ WHERE p=# AND k='H')");
        // 科目取主账，分户沿用辅助明细的去重和补充维度规则。重导产生的新行号不参与核实。
        if p % 100 == 12
            || c.query_row(
                "SELECT EXISTS(SELECT 1 FROM entries WHERE k IN ('B','H') AND p=? AND cover<0)",
                [p],
                |r| r.get::<_, bool>(0),
            )?
        {
            let dec = p / 100 * 100 + 12;
            let adj = adjustment_sources(c, dec, dec + 87)?;
            let matches = adjustment_match();
            // 计额沿用去重结果。指纹按原始凭证和原表逐行取证，保留重复行的件数。
            let journal = adjustment_part(false);
            let sheet = adjustment_part(true);
            add("'待核实'", &format!("{adj}, amounts AS (
            SELECT b.id,sum(j.dr) dr,sum(j.cr) cr,group_concat(DISTINCT j.rawp ORDER BY j.rawp) periods
            FROM @ b JOIN adj j ON {matches}
            WHERE b.p=# AND b.cover<=0 GROUP BY b.id
        ), original_parts AS (
            SELECT kind,code,dims,dr,cr,1 voucher,{journal} part FROM journals
            UNION ALL SELECT k,code,dims,NULL,NULL,0,{sheet} FROM raw_sheets
        ), evidence_totals AS (
            SELECT b.id,sum(j.dr) dr,sum(j.cr) cr,sum(j.voucher) vouchers,
                json_group_array(json(j.part) ORDER BY j.part) details
            FROM @ b JOIN original_parts j ON {matches}
            WHERE b.p=# AND b.cover<=0 GROUP BY b.id
        )
        SELECT #,'调整期覆盖',CASE WHEN b.cover<0 THEN '原表已失效，请重核' ELSE '是否已含调整期待核' END,
            b.code,'',b.src,b.line,json_object('from',b.firstp,'object',b.dims,'kind',b.k,
            'opening',b.opening,'dr',b.dr,'cr',b.cr,'closing',b.closing,'cover',b.cover,'included',json(b.included),
            'adj',coalesce(t.periods,''),'adjustDr',coalesce(t.dr,0),'adjustCr',coalesce(t.cr,0),
            'journalDr',coalesce(e.dr,0),'journalCr',coalesce(e.cr,0),'journalCount',coalesce(e.vouchers,0),'details',json(coalesce(e.details,'[]')))
        FROM @ b LEFT JOIN amounts t ON b.id=t.id LEFT JOIN evidence_totals e ON b.id=e.id
        WHERE b.k IN ('B','H') AND b.p=# AND (b.cover<0 OR #%100=12 AND b.cover=0
            AND t.id IS NOT NULL)"));
        }
        add("'待核实'","SELECT #,'辅助关联','未唯一匹配 '||dims,code,v,src,line,json_object('id',id,'object',dims) FROM @ WHERE k='A' AND p=# AND link IS NULL");
        add("'待核实'","SELECT #,'辅助冲突',j.dims||' / '||a.dims,a.code,a.v,a.src,a.line,json_object('object',a.dims,'id',a.id) FROM @ a JOIN entries j ON j.id=a.link WHERE a.k='A' AND a.p=# AND a.extra LIKE '冲突%'");
        add("'有差异'","SELECT #,'辅助分配','与主账金额不一致',a.code,a.v,a.src,min(a.line),json_object('rows',count(*)+1,'object',a.link,'bookAmount',j.dr,'refAmount',sum(a.dr),'bookDr',j.dr,'bookCr',j.cr,'refDr',sum(a.dr),'refCr',sum(a.cr),'bookSrc',j.src,'bookLine',j.line) FROM @ a JOIN entries j ON j.id=a.link WHERE a.k='A' AND a.p=# GROUP BY a.link HAVING coalesce(sum(a.dr),0)<>coalesce(j.dr,0) OR coalesce(sum(a.cr),0)<>coalesce(j.cr,0)");
    }
    c.execute_batch(&sql)?;
    if p % 100 <= 12 {
        compare_aux(c, p)?;
    } else {
        compare_aux_scope(c, p, &key)?;
    }

    if p % 100 == 12 {
        c.execute("INSERT INTO issues(p,item,result,rawp,raw_period,status,group_key,row_count) SELECT ?1,'调整期覆盖','未涉及调整期',?1,?1,'不适用',json_array('调整期覆盖',?1),0 WHERE NOT EXISTS(SELECT 1 FROM entries WHERE p BETWEEN ?1+1 AND ?1+87 OR p=?1 AND (cover<0 OR cover>p OR included!='[]'))",[p])?;
    }
    Ok(())
}
// 总账和辅助只在科目合计层补齐覆盖差额，不把总账调整分摊给单个客商。
fn compare_aux(c: &Connection, p: i64) -> Result<()> {
    compare_aux_scope(c, p, &p.to_string())
}
fn compare_aux_scope(c: &Connection, p: i64, raw: &str) -> Result<()> {
    let filter = format!("p={p} AND rawp={raw}");
    let (skip, groups) = super::balance::aux_subtotals(c, "entries", &filter)?;
    let leaves = super::balance::exclude_ids(&skip);
    let mut stmt=c.prepare(&format!("WITH totals AS (
        SELECT code,firstp,count(*) n,CASE WHEN count(closing)=count(*) THEN sum(closing) END x,
        src,min(line) line,group_concat(DISTINCT src) srcs,min(cover) cover,min(included) included,
        count(DISTINCT json_array(cover,included)) scopes,
        CASE WHEN count(opening)=count(*) THEN sum(opening) END op,
        CASE WHEN count(coalesce(dr,cr))=count(*) THEN sum(ifnull(dr,0)) END debit,
        CASE WHEN count(coalesce(dr,cr))=count(*) THEN sum(ifnull(cr,0)) END credit
        FROM entries h WHERE k='H' AND {filter} {leaves} GROUP BY code,firstp)
        SELECT h.code,h.firstp,h.n,h.x,h.src,h.line,h.srcs,h.cover,h.included,h.scopes,
          b.closing,b.src,b.line,b.cover,b.included,
          b.code IS NOT NULL AND b.enabled NOT IN ('否','未启用','0') AND (b.enabled!='' OR EXISTS(
          SELECT 1 FROM entries j WHERE j.p=?1 AND j.k='J' AND j.code=b.code AND j.dims!='')),
          h.op,h.debit,h.credit,b.opening,b.dr,b.cr
        FROM totals h LEFT JOIN entries b ON b.k='B' AND b.p=?1 AND b.rawp={raw} AND b.code=h.code AND b.firstp=h.firstp"))?;
    let mut rows = stmt.query([p])?;
    let mut changes = BTreeMap::<String, BTreeMap<String, Option<i128>>>::new();
    if p % 100 == 12 {
        let mut st = c.prepare(
            "SELECT code,rawp,dr,cr FROM entries WHERE k='J' AND p BETWEEN ?1+1 AND ?1+87",
        )?;
        let mut rs = st.query([p])?;
        while let Some(r) = rs.next()? {
            let n = changes
                .entry(r.get(0)?)
                .or_default()
                .entry(r.get(1)?)
                .or_insert(Some(0));
            let (d, t): (Option<i64>, Option<i64>) = (r.get(2)?, r.get(3)?);
            *n = if d.is_none() && t.is_none() {
                None
            } else {
                n.map(|v| v + i128::from(d.unwrap_or(0)) - i128::from(t.unwrap_or(0)))
            };
        }
    }
    while let Some(r) = rows.next()? {
        let code: String = r.get(0)?;
        let mut h: Option<i64> = r.get(3)?;
        let mut b: Option<i64> = r.get(10)?;
        let scope = r.get::<_, Option<bool>>(15)?.unwrap_or(false);
        let coverage = |idx| -> Result<_> {
            let cover = r.get::<_, Option<i64>>(idx)?.unwrap_or(0);
            let mut tags: BTreeSet<String> = serde_json::from_str(
                &r.get::<_, Option<String>>(idx + 1)?
                    .unwrap_or_else(|| "[]".into()),
            )?;
            tags.extend((p + 1..=cover.min(p + 87)).map(|m| m.to_string()));
            Ok((cover, tags))
        };
        let (hc, ht) = coverage(7)?;
        let (bc, bt) = coverage(13)?;
        let mut uncertain = r.get::<_, i64>(9)? > 1
            || hc < 0
            || bc < 0
            || p % 100 == 12 && (hc == 0 || bc == 0) && (changes.contains_key(&code) || ht != bt);
        if let (Some(x), Some(y)) = (b, h) {
            let (mut left, mut right) = (i128::from(x), i128::from(y));
            for raw in ht.symmetric_difference(&bt) {
                if let Some(Some(net)) = changes.get(&code).and_then(|m| m.get(raw)) {
                    if ht.contains(raw) {
                        left += net
                    } else {
                        right += net
                    }
                } else {
                    uncertain = true;
                }
            }
            if !uncertain {
                b = Some(left.try_into()?);
                h = Some(right.try_into()?);
            }
        }
        let (status, result) = match (b, h) {
            _ if uncertain => ("待核实", "调整期覆盖不同或不明，无法统一核对".to_owned()),
            (Some(x), Some(y)) if x == y => ("已相符", "相符".into()),
            (Some(x), Some(y)) if scope => (
                "有差异",
                format!(
                    "差额 {:.4}",
                    (i128::from(x) - i128::from(y)) as f64 / 10000.
                ),
            ),
            (Some(_), Some(_)) => ("待核实", "范围待核".into()),
            _ => ("未执行", "未提供期末".into()),
        };
        let first: i64 = r.get(1)?;
        let mut ev = json!({"from":first,"rows":r.get::<_,i64>(2)?+i64::from(b.is_some()),"bookAmount":b,"refAmount":h,"refSrc":r.get::<_,Option<i64>>(4)?,"refLine":r.get::<_,Option<i64>>(5)?,"refIds":r.get::<_,Option<String>>(6)?,"bookSrc":r.get::<_,Option<i64>>(11)?,"bookLine":r.get::<_,Option<i64>>(12)?,"scope":i64::from(scope),"cover":bc,"included":bt,"auxCover":hc,"auxIncluded":ht});
        let mut related = groups
            .values()
            .filter(|g| g.group.code == code && g.group.firstp == first)
            .peekable();
        let (d, t): (Option<i64>, Option<i64>) = (r.get(20)?, r.get(21)?);
        let book = [r.get(19)?, d.or(t.map(|_| 0)), t.or(d.map(|_| 0)), b];
        let aux = [r.get(16)?, r.get(17)?, r.get(18)?, h];
        let mut diff = Vec::new();
        let mut compared = vec![];
        for (i, name) in ["期初", "借方", "贷方", "期末"].iter().enumerate() {
            let comparable = i == 0 || !uncertain && (i == 3 || ht == bt);
            match (book[i], aux[i]) {
                (Some(x), Some(y)) if comparable => {
                    compared.push(*name);
                    if x != y {
                        diff.push(*name)
                    }
                }
                _ => {}
            }
        }
        ev["bookOpening"] = json!(book[0]);
        ev["refOpening"] = json!(aux[0]);
        if !uncertain && ht == bt {
            ev["bookDr"] = json!(book[1]);
            ev["bookCr"] = json!(book[2]);
            ev["refDr"] = json!(aux[1]);
            ev["refCr"] = json!(aux[2]);
        }
        ev["checked"] = json!(compared);
        let grouped = related.peek().is_some();
        let (state, mut reason) =
            if !grouped && (diff.is_empty() || diff == ["期末"]) && compared.contains(&"期末") {
                (status, result)
            } else if !diff.is_empty() {
                let reason = format!("{}不一致", diff.join("、"));
                if scope {
                    ("有差异", reason)
                } else {
                    ("待核实", format!("范围待核，{reason}"))
                }
            } else if compared.len() != 4 {
                (
                    if !grouped && compared.is_empty() {
                        status
                    } else {
                        "待核实"
                    },
                    "资料不完整或覆盖范围待核".to_owned(),
                )
            } else {
                ("已相符", "主辅期初、借方、贷方、期末相符".to_owned())
            };
        if compared.len() != 4 {
            reason.push_str(&if compared.is_empty() {
                "，无可比项目".to_owned()
            } else {
                format!("，仅核对{}", compared.join("、"))
            });
        }
        if let Some(g) = related.peek() {
            ev["auxRaw"] = json!(g.group.rawp);
        } else if p % 100 > 12 {
            ev["auxRaw"] = json!(raw.trim_matches('\''));
        }
        record(c, p, "辅助余额核对", state, &reason, &code, ev.clone())?;
        for g in related {
            let mut evidence = ev.clone();
            evidence["object"] = json!(g.group.dims);
            evidence["rows"] = json!(g.members.len());
            evidence["memberCount"] = json!(g.members.len());
            evidence["members"] = json!(g.members);
            evidence["refSrc"] = json!(g.src);
            evidence["refLine"] = json!(g.group.lines[0]);
            let identical = g.members.windows(2).all(|x| x[0] == x[1]);
            let partial = g.amounts.contains(&None);
            let status = if state != "已相符" {
                state
            } else if identical || partial {
                "待核实"
            } else {
                "说明"
            };
            let note = if identical {
                "，成员金额完全相同，请核实是否重复复制"
            } else if partial {
                "，成员资料不完整"
            } else {
                ""
            };
            record(
                c,
                p,
                "辅助余额同维度多行",
                status,
                &format!(
                    "{}，由原表 {} 行汇总，{reason}{note}",
                    g.group.dims,
                    g.members.len()
                ),
                &code,
                evidence,
            )?;
        }
    }
    Ok(())
}

// 旧账套已在关联时写入补充项。读取时再核对整组借贷及冲突，原文仍可追溯。
pub(crate) fn verified_link(alias: &str) -> String {
    format!("EXISTS(SELECT 1 FROM entries j JOIN entries a ON a.link=j.id
 WHERE j.id={alias}.link AND j.k='J' AND a.k='A'
 GROUP BY j.id HAVING sum(ifnull(a.dr,0))=ifnull(j.dr,0) AND sum(ifnull(a.cr,0))=ifnull(j.cr,0)
 AND min(a.rawp=j.rawp AND a.v=j.v AND a.day=j.day AND a.code=j.code AND a.extra NOT LIKE '冲突 %')=1)")
}

pub(crate) fn effective(alias: &str) -> String {
    let verified = verified_link(alias);
    format!(
        "CASE WHEN {alias}.k='A' AND {alias}.link IS NOT NULL AND {alias}.extra<>'' AND {verified}
 THEN trim({alias}.dims||'；'||{alias}.extra,'；') ELSE {alias}.dims END"
    )
}

pub fn link(c: &Connection, periods: &BTreeSet<i64>, upgrading: bool) -> Result<()> {
    for &p in periods {
        c.execute_batch(&format!("UPDATE entries SET extra='' WHERE k='A' AND p={p}; UPDATE entries AS a SET link=(SELECT CASE WHEN count(*)=1 THEN min(id) END FROM entries j WHERE j.k='J' AND j.v=a.v AND j.code=a.code AND j.day=a.day AND (a.ref='' OR j.ref=a.ref)) WHERE a.k='A' AND a.p={p};"))?;
    }
    if upgrading {
        // 整组均无法重读时保留原关联及附加字段。任一端重解析过，旧、新两侧主账都要重新生成。
        c.execute_batch("UPDATE entries AS e SET (dims,main,party,link,extra)=(SELECT dims,main,party,link,extra FROM original WHERE id=e.id) WHERE id NOT IN(SELECT id FROM clean);
            CREATE TEMP TABLE relink(id INTEGER PRIMARY KEY);
            INSERT INTO relink SELECT id FROM clean UNION SELECT link FROM original JOIN clean USING(id) WHERE link IS NOT NULL
                UNION SELECT link FROM entries JOIN clean USING(id) WHERE link IS NOT NULL;")?;
        ensure!(sets(c,"SELECT a.id FROM entries a LEFT JOIN entries j ON j.id=a.link
            WHERE a.k='A' AND a.link IS NOT NULL AND (j.id IS NULL OR j.k!='J' OR j.rawp IS NOT a.rawp OR j.v IS NOT a.v OR j.code IS NOT a.code OR j.day IS NOT a.day OR (a.ref!='' AND j.ref IS NOT a.ref)) LIMIT 1")?.is_empty(),"升级后辅助明细与主账关联不一致");
    }
    let scope = if upgrading {
        " AND j.id IN (SELECT id FROM relink)"
    } else {
        ""
    };
    for &p in periods {
        c.execute(&format!("UPDATE entries AS j SET extra=coalesce((SELECT group_concat(a.dims,'；' ORDER BY a.id) FROM entries a WHERE a.k='A' AND a.link=j.id),'') WHERE j.k='J' AND j.p=?1 AND (extra!='' OR EXISTS(SELECT 1 FROM entries WHERE p=?1 AND k='A')){scope}"),[p])?;
        let mut stmt=c.prepare(&format!("SELECT a.id,a.dims,j.dims FROM entries a JOIN entries j ON a.link=j.id WHERE a.k='A' AND a.p=?{scope}"))?;
        let mut update = c.prepare("UPDATE entries SET extra=? WHERE id=?")?;
        let mut rows = stmt.query([p])?;
        while let Some(r) = rows.next()? {
            let a: String = r.get(1)?;
            let j: String = r.get(2)?;
            let mut extra = vec![];
            let mut conflict = false;
            for part in dims::parts(&j).filter(|v| !v.is_empty()) {
                let Some((k, _)) = part.split_once(':') else {
                    continue;
                };
                if dims::parts(&a).any(|s| s == part) {
                    continue;
                }
                if dims::parts(&a).any(|s| s.split_once(':').is_some_and(|(x, _)| x == k)) {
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
    }
    Ok(())
}

const RETRY: &str = "体检待刷新";
pub fn refresh_optional(c: &Connection, periods: &BTreeSet<i64>) -> Result<()> {
    c.execute_batch("SAVEPOINT audit_refresh")?;
    if let Err(e) = refresh(c, periods) {
        c.execute_batch("ROLLBACK TO audit_refresh")?;
        super::put(c, RETRY, &e.to_string())?;
    }
    c.execute_batch("RELEASE audit_refresh")?;
    Ok(())
}
pub fn try_again(c: &Connection) -> Result<()> {
    if let Err(e) = retry(c) {
        super::put(c, RETRY, &format!("{e:#}"))?;
    }
    Ok(())
}
pub fn retry(c: &Connection) -> Result<()> {
    if super::setting(c, RETRY)?.is_empty() {
        return Ok(());
    }
    let tx = c.unchecked_transaction()?;
    let periods = sets(
        &tx,
        "SELECT DISTINCT p FROM entries UNION SELECT DISTINCT p FROM issues WHERE p IS NOT NULL",
    )?
    .into_iter()
    .map(|r| r[0].parse())
    .collect::<Result<_, _>>()?;
    refresh(&tx, &periods).context("体检刷新未完成，请稍后重试")?;
    super::put(&tx, RETRY, "")?;
    tx.commit()?;
    Ok(())
}
pub fn refresh(c: &Connection, periods: &BTreeSet<i64>) -> Result<()> {
    let mut affected = periods.clone();
    for p in periods {
        if p % 100 > 12 {
            affected.insert(p / 100 * 100 + 12);
        }
    }
    for p in &affected {
        run(c, *p)?;
    }
    reconcile(c, &affected)?;
    for &p in &affected {
        if p % 100 <= 12 {
            compare(c, p)?;
        }
    }
    let saved = super::setting(c, ACKS)?;
    if !saved.is_empty() && saved != "{}" {
        let reviews = Reviews::load(c, "", &saved, true)?;
        super::put(c, ACKS, &serde_json::to_string(&reviews.saved)?)?;
    }
    Ok(())
}

use super::balance::Amounts;

fn record(
    c: &Connection,
    p: i64,
    item: &str,
    status: &str,
    result: &str,
    code: &str,
    ev: Value,
) -> Result<()> {
    let key = if item == "辅助余额同维度多行" {
        json!([item, ev["auxRaw"], ev["from"], code, ev["object"]])
    } else {
        json!([
            item,
            ev["from"],
            p,
            ev["cover"],
            ev["included"],
            code,
            ev["kind"],
            ev["object"]
        ])
    };
    let delta = |side: &str| -> Result<Option<i64>> {
        let a = ev[format!("ref{side}")].as_i64();
        let b = ev[format!("book{side}")].as_i64();
        Ok(a.zip(b)
            .map(|(x, y)| i64::try_from(i128::from(x) - i128::from(y)))
            .transpose()?)
    };
    c.prepare_cached("INSERT INTO issues(p,rawp,raw_period,item,status,result,code,v,src,line,evidence,group_key,row_count,dr_delta,cr_delta)
        VALUES(?1,CAST(coalesce(?14,?1) AS TEXT),CAST(coalesce(?14,?13,?1) AS TEXT),?2,?3,?4,?5,'',?6,?7,?8,?9,?10,?11,?12)")?.execute(
        params![p,item,status,result,code,ev["refSrc"].as_i64().or(ev["bookSrc"].as_i64()),ev["refLine"].as_i64().or(ev["bookLine"].as_i64()),ev.to_string(),key.to_string(),ev["rows"].as_i64().unwrap_or(1),delta("Dr")?,delta("Cr")?,ev["rawSource"].as_i64(),ev["auxRaw"].as_str()])?;
    Ok(())
}

// 只保留每科目的汇总和定位。按需读取与红冲原文复核共用同一覆盖条件。
#[derive(Default)]
struct JournalTotal {
    count: usize,
    dr: i128,
    cr: i128,
    missing: bool,
    pending: bool,
    active: bool,
    removed: i128,
    src: Option<i64>,
    line: Option<i64>,
    sources: BTreeSet<String>,
    adj: BTreeSet<String>,
}
const MEMBER_SCOPE:&str="e.k='J' AND e.code=?1 AND e.p BETWEEN ?2 AND ?3 AND
    (e.p<=?4 OR (e.p<=?5 AND e.rawp=CAST(e.p AS TEXT)) OR e.rawp IN (SELECT value FROM json_each(?6)))";

pub fn members(c: &Connection, a: &Value) -> Result<Value> {
    let id = a["issueId"]
        .as_i64()
        .ok_or_else(|| anyhow::anyhow!("缺少体检事项编号"))?;
    let after = a["afterId"].as_i64().unwrap_or(0);
    let limit = a["limit"].as_i64().unwrap_or(100);
    ensure!((1..=500).contains(&limit) && after >= 0, "分页范围无效");
    let (item,code,p,first,cover,included,seed):(String,String,i64,Option<i64>,Option<i64>,Option<String>,Option<i64>)=c.query_row(
        "SELECT item,code,p,json_extract(evidence,'$.from'),json_extract(evidence,'$.cover'),json_extract(evidence,'$.included'),CASE WHEN item='辅助余额同维度多行' THEN rowid ELSE json_extract(evidence,'$.object') END FROM issues WHERE rowid=? AND item IN ('账表发生核对','红冲归零','疑似重复','辅助余额同维度多行')",[id],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?)))?;
    let duplicate = item == "疑似重复";
    let group = item == "辅助余额同维度多行";
    ensure!(group || duplicate || cover.is_some(), "该事项没有分录成员");
    let predicate = if group {
        "e.k='H' AND e.code=?1 AND e.firstp=?2 AND EXISTS(SELECT 1 FROM issues i WHERE i.rowid=?6 AND e.src=i.src AND e.rawp=i.rawp AND e.dims=json_extract(i.evidence,'$.object'))"
    } else if duplicate {
        "e.k='J' AND e.v=b.v AND e.p=b.p AND e.rawp=b.rawp AND e.day IS b.day AND e.code IS b.code
        AND e.memo IS b.memo AND e.dr IS b.dr AND e.cr IS b.cr AND e.dims IS b.dims AND e.ref IS b.ref AND b.id=?6"
    } else {
        MEMBER_SCOPE
    };
    let join = if duplicate { ",entries b" } else { "" };
    let mut stmt=c.prepare(&format!("SELECT e.id,e.src,e.line,e.rawp,e.v,e.memo,e.dr,e.cr,e.opening,e.closing FROM entries e{join} WHERE {predicate} AND e.id>?7 ORDER BY e.id LIMIT ?8"))?;
    let until = if p % 100 == 12 { p + 87 } else { p };
    let mut rows = stmt.query(params![
        code,
        first,
        until,
        p,
        cover,
        if duplicate || group {
            seed.map(|n| n.to_string())
        } else {
            included
        },
        after,
        limit + 1
    ])?;
    let mut list = vec![];
    while let Some(r) = rows.next()? {
        let mut member = json!([
            r.get::<_, i64>(0)?,
            r.get::<_, Option<i64>>(1)?,
            r.get::<_, Option<i64>>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, Option<String>>(5)?,
            r.get::<_, Option<i64>>(6)?.map(super::query::money),
            r.get::<_, Option<i64>>(7)?.map(super::query::money)
        ]);
        if group {
            for i in [8, 9] {
                member
                    .as_array_mut()
                    .unwrap()
                    .push(json!(r.get::<_, Option<i64>>(i)?.map(super::query::money)));
            }
        }
        list.push(member);
    }
    let more = list.len() > limit as usize;
    list.truncate(limit as usize);
    Ok(json!({"issueId":id,"members":list,"hasMore":more,"nextAfterId":list.last().map(|v|&v[0])}))
}

// 用原表金额文本复核。各小数位分别累加再进位，避免再次四舍五入。
fn original_zero(
    c: &Connection,
    code: &str,
    first: i64,
    until: i64,
    p: i64,
    cover: i64,
    included: &str,
) -> Result<bool> {
    let mut totals = [BTreeMap::<i32, i128>::new(), BTreeMap::new()];
    let mut cache = BTreeMap::new();
    let mut stmt = c.prepare_cached(&format!(
        "SELECT src,line,dr,cr FROM entries e WHERE {MEMBER_SCOPE}"
    ))?;
    let mut rows = stmt.query(params![code, first, until, p, cover, included])?;
    while let Some(m) = rows.next()? {
        let (Some(src), Some(line)) = (m.get::<_, Option<i64>>(0)?, m.get::<_, Option<usize>>(1)?)
        else {
            return Ok(false);
        };
        if let std::collections::btree_map::Entry::Vacant(e) = cache.entry(src) {
            let Ok(sheet) = crate::importer::raw(c, src) else {
                return Ok(false);
            };
            e.insert(sheet);
        }
        let (s, card) = &cache[&src];
        let Some(r) = s.rows.get((line as usize).wrapping_sub(1)) else {
            return Ok(false);
        };
        let get = |k: &str| {
            card.fields
                .iter()
                .position(|x| x == k)
                .and_then(|i| r.get(i))
                .map(|s| s.trim())
                .unwrap_or("")
        };
        if card.kind != "J" || get("科目编码") != code {
            return Ok(false);
        }
        let mut seen = false;
        for (ix, k) in ["借", "贷"].iter().enumerate() {
            let mut raw = get(k);
            if raw.is_empty()
                && matches!(
                    (ix, get("方向")),
                    (0, "借" | "借方" | "D" | "S") | (1, "贷" | "贷方" | "C" | "H")
                )
            {
                raw = get("金额")
            }
            let Ok(value) = crate::importer::parse::amount(raw) else {
                return Ok(false);
            };
            if value.unwrap_or(0) != m.get::<_, Option<i64>>(2 + ix)?.unwrap_or(0) {
                return Ok(false);
            }
            if value.is_none() {
                continue;
            }
            seen = true;
            let sign = if raw.contains(['-', '−', '(', '（']) {
                -1
            } else {
                1
            };
            let raw = raw.replace(
                [',', '，', '￥', ' ', '-', '−', '(', ')', '（', '）', '+'],
                "",
            );
            let pos = raw.find('.').unwrap_or(raw.len()) as i32;
            for (i, digit) in raw.bytes().filter(|b| *b != b'.').enumerate() {
                *totals[ix].entry(i as i32 - pos).or_default() += sign * i128::from(digit - b'0');
            }
        }
        if !seen {
            return Ok(false);
        }
    }
    Ok(totals.iter().all(|digits| {
        let mut carry = 0;
        for n in digits.values().rev() {
            carry += n;
            if carry % 10 != 0 {
                return false;
            }
            carry /= 10
        }
        carry == 0
    }))
}

fn independent(
    c: &Connection,
    cache: &mut BTreeMap<
        i64,
        (
            crate::importer::read::Sheet,
            crate::importer::mapping::Card,
            [bool; 3],
        ),
    >,
    source: &Value,
    code: &str,
    first: i64,
    p: i64,
    control: Amounts,
) -> Result<bool> {
    use crate::importer::{
        parse::{amount, signed_balance},
        raw,
    };
    let (Some(id), Some(line)) = (source[1].as_i64(), source[2].as_u64()) else {
        return Ok(false);
    };
    if let std::collections::btree_map::Entry::Vacant(e) = cache.entry(id) {
        let (s, card) = raw(c, id)?;
        let signed = crate::importer::parse::signed_columns(&s, &card);
        e.insert((s, card, signed));
    }
    let (s, card, signed) = &cache[&id];
    let Some(row) = s.rows.get((line as usize).wrapping_sub(1)) else {
        return Ok(false);
    };
    let get = |k: &str| {
        card.fields
            .iter()
            .position(|x| x == k)
            .and_then(|i| row.get(i))
            .map(|s| s.trim())
            .unwrap_or("")
    };
    if card.kind != "B" || get("科目编码") != code {
        return Ok(false);
    }
    let cumulative = first < p || card.cumulative && first % 100 == 1;
    let opening = if cumulative || p % 100 == 1 {
        signed_balance(&get, "年初", signed)?.or(signed_balance(&get, "期初", signed)?)
    } else {
        signed_balance(&get, "期初", signed)?
    };
    let pref = if cumulative && card.fields.iter().any(|k| k == "累计借") {
        "累计"
    } else {
        ""
    };
    let dr = amount(get(&format!("{pref}借")))?;
    let cr = amount(get(&format!("{pref}贷")))?;
    Ok([
        opening,
        dr.or(cr.map(|_| 0)),
        cr.or(dr.map(|_| 0)),
        signed_balance(&get, "期末", signed)?,
    ] == control.0)
}
fn compare(c: &Connection, p: i64) -> Result<()> {
    let year = p / 100 * 100;
    let ranges=sets(c,&format!("SELECT DISTINCT firstp,cover,included FROM entries WHERE k='B' AND p={p} ORDER BY firstp"))?;
    if ranges.is_empty() {
        record(
            c,
            p,
            "账表发生核对",
            "未执行",
            "未提供月表，累计表按覆盖区间核对",
            "",
            json!({"rows":0}),
        )?;
    }
    for r in ranges {
        let first = r[0].parse::<i64>()?;
        let cover = r[1].parse::<i64>()?;
        let included: Vec<String> = serde_json::from_str(&r[2])?;
        let mut balances = BTreeMap::new();
        let mut refs = BTreeMap::new();
        let mut summaries = vec![];
        let mut stmt=c.prepare("SELECT code,opening,dr,cr,closing,id,src,line,rawp,coalesce(name,'') FROM entries WHERE k='B' AND p=? AND firstp=? AND cover=? AND included=? ORDER BY code")?;
        let mut rows = stmt.query(params![p, first, cover, r[2]])?;
        while let Some(x) = rows.next()? {
            let code: String = x.get(0)?;
            let a = balance_amounts(x)?;
            refs.insert(
                code.clone(),
                json!([
                    x.get::<_, i64>(5)?,
                    x.get::<_, Option<i64>>(6)?,
                    x.get::<_, Option<i64>>(7)?,
                    x.get::<_, String>(8)?
                ]),
            );
            if summary_candidate(c, &code, x.get_ref(9)?.as_str()?, first, p, false)? {
                summaries.push(code.clone());
            }
            balances.insert(code, a);
        }
        let parents = super::balance::non_leaves(&balances, &summaries)?;
        let mut controls = BTreeMap::new();
        for (code, &sum) in &parents {
            let mut delta = balances[code];
            delta.add(sum, true)?;
            let states = delta.0.map(|v| match v {
                Some(0) => "相符",
                Some(_) => "差异",
                None => "缺依据",
            });
            let source = &refs[code];
            let ok = states == ["相符"; 4];
            controls.insert(code.clone(), (states, ok));
            if !ok {
                record(
                    c,
                    p,
                    "上下级核对",
                    if states.contains(&"差异") {
                        "有差异"
                    } else {
                        "待核实"
                    },
                    "按期初、借、贷、期末逐项核对",
                    code,
                    json!({"from":first,"states":states,"delta":delta.0,"refSrc":source[1],"refLine":source[2]}),
                )?;
            }
        }
        let mut journal = BTreeMap::<String, JournalTotal>::new();
        let mut months = BTreeSet::new();
        let mut unknown = false;
        let mut uncovered = false;
        let until = if p % 100 == 12 { year + 99 } else { p };
        let mut stmt=c.prepare("SELECT e.id,src,line,rawp,dr,cr,p,code,z.why,z.amt FROM entries e LEFT JOIN closing z ON z.id=e.id WHERE k='J' AND p BETWEEN ? AND ? ORDER BY p,code,e.id")?;
        let mut rows = stmt.query((first, until))?;
        while let Some(x) = rows.next()? {
            let raw: String = x.get(3)?;
            let m: i64 = x.get(6)?;
            if m > p {
                unknown |= cover == 0;
                if !included.contains(&raw) && (m > cover || raw != m.to_string()) {
                    uncovered = true;
                    continue;
                }
            } else {
                months.insert(m);
            }
            let item = journal.entry(x.get(7)?).or_default();
            let (d, t): (Option<i64>, Option<i64>) = (x.get(4)?, x.get(5)?);
            if item.count == 0 {
                item.src = x.get(1)?;
                item.line = x.get(2)?;
            }
            item.count += 1;
            item.active |= d.unwrap_or(0) != 0 || t.unwrap_or(0) != 0;
            item.missing |= d.is_none() && t.is_none();
            item.dr += i128::from(d.unwrap_or(0));
            item.cr += i128::from(t.unwrap_or(0));
            item.pending |= x
                .get::<_, Option<String>>(8)?
                .is_some_and(|s| s.contains("待核"));
            item.removed += i128::from(x.get::<_, Option<i64>>(9)?.unwrap_or(0));
            if let Some(src) = x.get::<_, Option<i64>>(1)? {
                item.sources.insert(src.to_string());
            }
            if m > p {
                item.adj.insert(raw);
            }
        }
        let dated:bool=c.query_row("SELECT NOT EXISTS(SELECT 1 FROM entries WHERE k='B' AND p=?1 AND firstp=?2 AND (length(rawp)=4 OR p=0))",params![p,first],|r|r.get(0))?;
        if !dated {
            record(
                c,
                p,
                "累计覆盖",
                "说明",
                "余额表未注明截止月，仅列资料范围",
                "",
                json!({"months":months,"rawSource":p/100}),
            )?;
            continue;
        }
        if first < p && !months.is_empty() && months.len() as i64 != p - first + 1 {
            record(
                c,
                p,
                "累计覆盖",
                "说明",
                "按已导入分录合计，未列分录的月份不推定发生额",
                "",
                json!({"from":first,"months":months}),
            )?;
        }
        if journal.is_empty() {
            record(
                c,
                p,
                "账表发生核对",
                "未执行",
                "未提供序时账",
                "",
                json!({"from":first,"rows":0}),
            )?;
            continue;
        }
        let mut originals = BTreeMap::new();
        let mut verified = None;
        let keys = journal
            .keys()
            .chain(balances.keys().filter(|k| !parents.contains_key(*k)))
            .collect::<BTreeSet<_>>();
        for code in keys {
            let empty = JournalTotal::default();
            let j = journal.get(code).unwrap_or(&empty);
            let (jd, jc) = if j.missing || j.count == 0 {
                (None, None)
            } else {
                (Some(i64::try_from(j.dr)?), Some(i64::try_from(j.cr)?))
            };
            let b = balances.get(code);
            let (bd, bc) = (b.and_then(|v| v.0[1]), b.and_then(|v| v.0[2]));
            let src = refs.get(code).unwrap_or(&Value::Null);
            let join =
                |s: &BTreeSet<String>| s.iter().map(String::as_str).collect::<Vec<_>>().join(",");
            let mut ev = json!({"from":first,"kind":"B","cover":cover,"included":included,"adj":join(&j.adj),"bookAmount":jd,"bookDr":jd,"bookCr":jc,"refAmount":bd,"refDr":bd,"refCr":bc,"bookSrc":j.src,"bookLine":j.line,"bookIds":join(&j.sources),"refSrc":src[1],"refLine":src[2],"reference":src,"rows":j.count+usize::from(b.is_some()),"memberCount":j.count});
            let reliable = !unknown && cover >= 0;
            let mut status = "待核实";
            let mut result = "未匹配".to_string();
            if let (Some(d), Some(t), Some(x), Some(y)) = (bd, bc, jd, jc) {
                if reliable {
                    if (d, t) == (x, y) {
                        status = "已相符";
                        result = "相符".into();
                    } else {
                        status = "有差异";
                        result = format!(
                            "借差 {:.4} 贷差 {:.4}",
                            (i128::from(d) - i128::from(x)) as f64 / 10000.,
                            (i128::from(t) - i128::from(y)) as f64 / 10000.
                        );
                    }
                } else {
                    result = "区间或调整期覆盖待核".into();
                }
            } else if reliable && j.count == 0 && (bd, bc) == (Some(0), Some(0)) {
                status = "已相符";
                result = "静止科目".into();
            } else if b.is_none() && (jd, jc) == (Some(0), Some(0)) {
                let parent = controls
                    .keys()
                    .filter(|k| super::balance::is_child_code(k, code))
                    .max_by_key(|k| k.len());
                let known = !j.pending;
                let removed = j.removed;
                ev["transfer"] = json!(i64::try_from(removed)?);
                ev["actualNet"] = json!(if known {
                    Some(i64::try_from(-removed)?)
                } else {
                    None
                });
                let exact = original_zero(c, code, first, until, p, cover, &r[2])?;
                let clean=!c.query_row("SELECT EXISTS(SELECT 1 FROM entries WHERE k='B' AND code=?1 AND p/100=?2 AND (cover<0 OR opening!=0 OR closing!=0)
                 UNION ALL SELECT 1 FROM issues WHERE code=?1 AND p/100=?2 AND status IN ('有差异','待核实') AND item NOT IN ('账表发生核对','跨年衔接','辅助跨年衔接','年初依据','年初冲突','期末冲突','疑似重复'))",params![code,p/100],|x|x.get::<_,bool>(0))?;
                // 有独立上级时仍可先核到原表截止，再滚入另列的调整期。
                if verified.is_none() {
                    let balanced = c.query_row(
                        "SELECT count(DISTINCT item)=3 AND min(status='已相符') FROM issues
                             WHERE p=?1 AND json_extract(evidence,'$.from')=?2
                             AND item IN ('余额表期初平衡','余额表发生平衡','余额表期末平衡')",
                        params![p, first],
                        |r| r.get::<_, bool>(0),
                    )?;
                    let conflict = c.query_row(
                            "SELECT EXISTS(SELECT 1 FROM entries WHERE k='B' AND p=?1 AND firstp=?2
                                AND (cover<>?3 OR included<>?4)
                             UNION ALL SELECT 1 FROM issues WHERE p/100=?1/100 AND (
                                (item IN ('年初冲突','期末冲突') AND json_extract(evidence,'$.kind')='B')
                                OR (p=?1 AND item LIKE '余额表%平衡' AND status<>'已相符')
                                OR (p=?1 AND item='科目余额变动' AND json_extract(evidence,'$.kind')='B'))
                             UNION ALL SELECT 1 FROM entries WHERE k='B' AND p BETWEEN ?1+1 AND ?5
                                AND (p>?3 OR rawp<>CAST(p AS TEXT))
                                AND rawp NOT IN (SELECT value FROM json_each(?4)))",
                            params![p, first, cover, r[2], until], |r| r.get::<_,bool>(0))?;
                    verified = Some(
                        balanced
                            && !conflict
                            && controls.values().all(|x| x.1)
                            && journal.iter().all(|(k, x)| {
                                !x.missing
                                    && !parents.contains_key(k)
                                    && (balances.contains_key(k)
                                        || x.active && x.dr == 0 && x.cr == 0)
                            })
                            && balances
                                .iter()
                                .filter(|(k, _)| !parents.contains_key(*k))
                                .all(|(k, a)| {
                                    let (d, t) = journal.get(k).map_or((0, 0), |x| (x.dr, x.cr));
                                    a.0[1].map(i128::from) == Some(d)
                                        && a.0[2].map(i128::from) == Some(t)
                                })
                            && balances.iter().all(|(k, &amount)| {
                                independent(c, &mut originals, &refs[k], k, first, p, amount)
                                    .unwrap_or(false)
                            }),
                    );
                }
                let mut history = clean;
                for ancestor in super::balance::ancestors(code) {
                    if !controls.contains_key(ancestor) && c.query_row(
                        "SELECT EXISTS(SELECT 1 FROM entries WHERE k='B' AND code=?1 AND p/100=?2
                         AND (cover<0 OR opening<>0 OR closing<>0))",params![ancestor,p/100],|r|r.get::<_,bool>(0))? {
                        history=false;
                        break;
                    }
                }
                let proof = [
                    reliable && (!uncovered || parent.is_some()),
                    exact,
                    clean,
                    verified == Some(true),
                    j.active,
                    history,
                ];
                ev["proof"] = json!(proof);
                ev["parent"] = json!(parent);
                ev["control"] = json!(parent.map(|k| controls[k].0));
                ev["parentSource"] = json!(parent.map(|k| &refs[k]));
                ev["flowZero"] = json!(proof[..5].iter().all(|&x| x));
                ev["balanceZero"] = json!(proof.iter().all(|&x| x));
                if ev["balanceZero"] == true {
                    status = "已相符";
                    result = "红冲归零".into();
                    record(
                        c,
                        p,
                        "红冲归零",
                        "说明",
                        "原表未列·红冲归零（余额推算）",
                        code,
                        ev.clone(),
                    )?;
                }
            }
            record(c, p, "账表发生核对", status, &result, code, ev)?;
        }
    }
    Ok(())
}

#[derive(Clone)]
struct Anchor {
    n: Option<i64>,
    name: String,
    dims: String,
    src: Option<i64>,
    line: Option<i64>,
    p: i64,
    cover: i64,
    included: Vec<String>,
    adj: Vec<String>,
    lines: Vec<Option<i64>>,
    adjustment_only: bool,
}

impl Anchor {
    fn combine(&mut self, other: &Self) -> Result<()> {
        self.n = self
            .n
            .zip(other.n)
            .map(|(a, b)| i64::try_from(i128::from(a) + i128::from(b)))
            .transpose()?;
        self.lines.push(other.line);
        Ok(())
    }
}

pub(super) type Adjustments = BTreeMap<(i64, String), Option<i128>>;

pub(super) fn adjusted_closing(
    closing: Option<i64>,
    cover: i64,
    included: &[String],
    flows: &Adjustments,
    added: &mut Vec<String>,
) -> Result<Option<i64>> {
    let mut net = closing.map(i128::from);
    for ((m, raw), n) in flows {
        if included.contains(raw) || *m <= cover && raw == &m.to_string() {
            continue;
        }
        net = net.zip(*n).map(|(x, v)| x + v);
        added.push(raw.clone());
    }
    Ok(net.map(i64::try_from).transpose()?)
}

fn reconcile(c: &Connection, periods: &BTreeSet<i64>) -> Result<()> {
    let years = periods
        .iter()
        .flat_map(|p| [p / 100, p / 100 + 1])
        .collect::<BTreeSet<_>>();
    let (aliases, invalid) = crate::analysis::active_aliases(c)?;
    c.execute("DELETE FROM issues WHERE item='客商合并规则'", [])?;
    for i in invalid {
        record(
            c,
            0,
            "客商合并规则",
            "待核实",
            &format!("第 {i} 条规则来源缺失或归并冲突，已停用"),
            "",
            json!({"object":i}),
        )?;
    }
    for y in years {
        let jan = y * 100 + 1;
        let dec = jan - 89;
        let adj = adjustment_sources(c, dec, jan + 98)?;
        c.execute("DELETE FROM issues WHERE p/100=? AND item IN ('跨年衔接','辅助跨年衔接','年初冲突','年初依据','期末冲突')",[y])?;
        for kind in ["B", "H"] {
            let aux = kind == "H";
            let item = if aux {
                "辅助跨年衔接"
            } else {
                "跨年衔接"
            };
            let object = |yr: i64, ds: &str, raw: String| -> Result<(String, String)> {
                let pairs: BTreeMap<String, [String; 2]> = if raw.is_empty() {
                    BTreeMap::new()
                } else {
                    serde_json::from_str(&raw)?
                };
                let mut keys = Vec::new();
                let mut names = Vec::new();
                for part in dims::parts(ds) {
                    let Some((k, v)) = part.split_once(':') else {
                        keys.push(part.to_owned());
                        names.push(part.to_owned());
                        continue;
                    };
                    // 独立列优先。组合原文没有可靠的编码边界，保留全称。
                    let (id, name) = if let Some([id, name]) = pairs.get(k) {
                        (
                            if id.is_empty() {
                                v.to_owned()
                            } else {
                                dims::encode(id).into_owned()
                            },
                            dims::encode(name).into_owned(),
                        )
                    } else if let Some((id, name)) = v.split_once(' ').filter(|(id, n)| {
                        !n.is_empty()
                            && id.bytes().any(|b| b.is_ascii_digit())
                            && id
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
                    }) {
                        // 旧账只把含数字的规范编码作为换码线索。
                        (id.to_owned(), name.to_owned())
                    } else {
                        (v.to_owned(), v.to_owned())
                    };
                    let alias = aliases.get(&format!("{yr}:{}", dims::decode(part)));
                    keys.push(
                        alias.map_or_else(|| format!("{k}:{id}"), |(id, _)| format!("合并:{id}")),
                    );
                    names.push(format!("{k}:{name}"));
                }
                Ok((keys.join("；"), names.join("；")))
            };
            let mut old = BTreeMap::new();
            let mut new = BTreeMap::new();
            let mut endings = BTreeMap::new();
            let mut conflicts = BTreeSet::new();
            let mut unverified = vec![];
            // 无法与辅助分户核平的科目调整不能直接分摊给客商。
            let mut unallocated = BTreeMap::<String, Vec<(i64, String)>>::new();
            if aux {
                for r in sets(
                    c,
                    &format!(
                        "{adj}, amounts AS (
                    SELECT kind,p,rawp,code,sum(ifnull(dr,0)) d,sum(ifnull(cr,0)) t,
                        count(coalesce(dr,cr))=count(*) complete,
                        sum(CASE WHEN coalesce(dr,cr) IS NULL THEN closing-opening
                            ELSE ifnull(dr,0)-ifnull(cr,0) END) net
                    FROM adj WHERE p<{jan} GROUP BY kind,p,rawp,code)
                    SELECT j.p,j.rawp,j.code FROM amounts j LEFT JOIN amounts h
                        ON h.kind='H' AND h.p=j.p AND h.rawp=j.rawp AND h.code=j.code
                    WHERE j.kind='B' AND (h.code IS NULL OR CASE WHEN j.complete AND h.complete THEN
                        j.d<>h.d OR j.t<>h.t ELSE j.net IS NOT h.net END)"
                    ),
                )? {
                    unallocated
                        .entry(r[2].clone())
                        .or_default()
                        .push((r[0].parse()?, r[1].clone()));
                }
            }
            // 同一来源内先按统一对象加总，再补调整发生额、比较不同来源。
            let mut sources = BTreeMap::new();
            let mut adjustments = BTreeMap::<(i64, String, String), Adjustments>::new();
            let mut extra_objects = BTreeMap::new();
            let mut st=c.prepare(&format!("{adj} SELECT p,rawp,code,coalesce(dims,''),dr,cr,src,line,coalesce(name,''),opening,closing,coalesce(pairs,'') FROM adj WHERE kind='{kind}'"))?;
            let mut rs = st.query([])?;
            while let Some(r) = rs.next()? {
                let (p, raw, code, dims): (i64, String, String, String) =
                    (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);

                let (obj, label) = if aux {
                    object(p / 100, &dims, r.get(11)?)?
                } else {
                    Default::default()
                };
                let (d, t): (Option<i64>, Option<i64>) = (r.get(4)?, r.get(5)?);
                let change = if d.is_none() && t.is_none() {
                    r.get::<_, Option<i64>>(10)?
                        .zip(r.get::<_, Option<i64>>(9)?)
                        .map(|(end, start)| i128::from(end) - i128::from(start))
                } else {
                    Some(i128::from(d.unwrap_or(0)) - i128::from(t.unwrap_or(0)))
                };
                for target in super::balance::ancestors(&code).chain(std::iter::once(code.as_str()))
                {
                    let net = adjustments
                        .entry((p / 100, target.to_owned(), obj.clone()))
                        .or_default()
                        .entry((p, raw.clone()))
                        .or_insert(Some(0));
                    *net = net.zip(change).map(|(x, n)| x + n);
                }
                if p / 100 == y - 1 {
                    let a = extra_objects.entry((code, obj)).or_insert(Anchor {
                        n: None,
                        name: if aux { label } else { r.get(8)? },
                        dims,
                        src: r.get(6)?,
                        line: r.get(7)?,
                        p,
                        cover: dec,
                        included: vec![],
                        adj: vec![],
                        lines: vec![],
                        adjustment_only: true,
                    });
                    if !a.adj.contains(&raw) {
                        a.adj.push(raw)
                    }
                }
            }
            let leaves = if aux {
                super::balance::aux_leaves(c, &format!("p={dec} OR p BETWEEN {jan} AND {jan}+11"))?
            } else {
                String::new()
            };
            let mut stmt=c.prepare(&format!("SELECT p,firstp,code,coalesce(name,''),coalesce(dims,''),opening,closing,cover,included,src,line,dr,cr,
                (SELECT CASE WHEN json_valid(card) THEN card END FROM sources s WHERE s.id=h.src),coalesce(h.pairs,'')
                FROM entries h WHERE k=?1 AND (p=?2 OR p BETWEEN ?3 AND ?3+11) {leaves} ORDER BY p,firstp"))?;
            let mut rows = stmt.query(params![kind, dec, jan])?;
            let mut cards = BTreeMap::new();
            while let Some(r) = rows.next()? {
                let (p, first, code, dims): (i64, i64, String, String) =
                    (r.get(0)?, r.get(1)?, r.get(2)?, r.get(4)?);
                let (obj, label) = object(p / 100, &dims, r.get(14)?)?;
                let key = (code.clone(), obj);
                let cover: i64 = r.get(7)?;
                let a = Anchor {
                    n: r.get(6)?,
                    name: if aux { label } else { r.get(3)? },
                    dims: dims.clone(),
                    src: r.get(9)?,
                    line: r.get(10)?,
                    p,
                    cover,
                    included: serde_json::from_str(&r.get::<_, String>(8)?)?,
                    adj: vec![],
                    lines: vec![r.get(10)?],
                    adjustment_only: false,
                };
                let evidence = |other: &Anchor| json!({"from":jan,"kind":kind,"dims":dims,"object":key.1,"bookSrc":other.src,"bookLine":other.line,"refSrc":a.src,"refLine":a.line,"rows":2});
                let mut opening = None;
                if p != dec && first == jan && cover >= 0 {
                    let mut start = a.clone();
                    start.n = r.get(5)?;
                    let card = cards.entry(a.src).or_insert_with(|| {
                        r.get::<_, String>(13).ok().and_then(|v| {
                            serde_json::from_str::<crate::importer::mapping::Card>(&v).ok()
                        })
                    });
                    if p != jan
                        && !card
                            .as_ref()
                            .is_some_and(|m| m.fields.iter().any(|x| x.starts_with("年初")))
                    {
                        let (d, t): (Option<i64>, Option<i64>) = (r.get(11)?, r.get(12)?);
                        let checked = start.n.zip(a.n).is_some_and(|(o, b)| {
                            (d.is_some() || t.is_some())
                                && i128::from(o) + i128::from(d.unwrap_or(0))
                                    - i128::from(t.unwrap_or(0))
                                    == i128::from(b)
                        });
                        let proven = card.as_ref().is_some_and(|m| {
                            m.labels.iter().any(|x| x.contains("本年累计"))
                                || m.year_start
                                || m.cumulative
                                || m.matched.contains("年度累计")
                        });
                        if !checked || !proven {
                            if start.n.is_some() {
                                unverified.push((p, key.clone(), evidence(&start)));
                            }
                            start.n = None;
                        }
                    }
                    opening = Some(start);
                }
                let source = (p, first, a.src, key, cover, a.included.clone());
                match sources.entry(source) {
                    std::collections::btree_map::Entry::Vacant(v) => {
                        v.insert((a, opening));
                    }
                    std::collections::btree_map::Entry::Occupied(mut o) => {
                        let (end, start) = o.get_mut();
                        end.combine(&a)?;
                        if let (Some(x), Some(z)) = (start, opening) {
                            x.combine(&z)?;
                        }
                    }
                }
            }
            // 按原表实际维度组合查找对象。调整分录多带部门时，也能匹配次年首次列示的客户。
            if aux && !adjustments.is_empty() {
                let mut layouts = BTreeMap::<_, BTreeSet<Vec<&str>>>::new();
                let mut objects = BTreeSet::new();
                for (p, first, _, (code, obj), _, _) in sources.keys() {
                    let layout = dims::parts(obj)
                        .map(|s| s.split_once(':').map_or(s, |(k, _)| k))
                        .collect::<Vec<_>>();
                    for yr in [
                        (*p % 100 == 12).then_some(p / 100),
                        (*first == jan).then_some(y - 1),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        layouts
                            .entry((yr, code.as_str()))
                            .or_default()
                            .insert(layout.clone());
                        objects.insert((yr, code.as_str(), obj.as_str()));
                    }
                }
                for ((yr, code, obj), flows) in std::mem::take(&mut adjustments) {
                    let parts = dims::parts(&obj)
                        .filter_map(|s| s.split_once(':').map(|(k, _)| (k, s)))
                        .collect::<BTreeMap<_, _>>();
                    let mut matches = vec![];
                    for layout in layouts.get(&(yr, code.as_str())).into_iter().flatten() {
                        if let Some(values) = layout
                            .iter()
                            .map(|k| parts.get(k).copied())
                            .collect::<Option<Vec<_>>>()
                        {
                            let dest = values.join("；");
                            if objects.contains(&(yr, code.as_str(), dest.as_str())) {
                                matches.push((layout.len(), dest));
                            }
                        }
                    }
                    matches.sort_unstable();
                    let mut dest = obj.clone();
                    if let Some((len, matched)) = matches.pop() {
                        if matches.last().is_none_or(|x| x.0 < len) {
                            dest = matched;
                        }
                    }
                    if yr == y - 1 && dest != obj {
                        if let Some(mut source) = extra_objects.remove(&(code.clone(), obj)) {
                            let target = extra_objects
                                .entry((code.clone(), dest.clone()))
                                .or_insert_with(|| source.clone());
                            target.adj.append(&mut source.adj);
                            target.adj.sort();
                            target.adj.dedup();
                        }
                    }
                    let target = adjustments.entry((yr, code, dest)).or_default();
                    for (tag, net) in flows {
                        let x = target.entry(tag).or_insert(Some(0));
                        *x = x.zip(net).map(|(a, b)| a + b);
                    }
                }
            }
            for ((p, _, _, key, cover, _), (mut a, opening)) in sources {
                let code = key.0.clone();
                let evidence = |other: &Anchor| json!({"from":jan,"kind":kind,"dims":a.dims,"object":key.1,"bookSrc":other.src,"bookLine":other.line,"refSrc":a.src,"refLine":a.line,"rows":other.lines.len()+a.lines.len()});
                if let Some(start) = opening {
                    let prev = new.entry(key.clone()).or_insert_with(|| start.clone());
                    if prev.n.is_none() && !conflicts.contains(&(0, key.clone())) {
                        *prev = start.clone();
                    }
                    if prev.n != start.n && prev.n.is_some() && start.n.is_some() {
                        record(
                            c,
                            p,
                            "年初冲突",
                            "待核实",
                            "不同原表年初余额冲突",
                            &code,
                            evidence(prev),
                        )?;
                        conflicts.insert((0, key.clone()));
                        prev.n = None;
                    }
                }
                if cover < 0 {
                    a.n = None;
                }
                if p % 100 == 12 {
                    if p == dec
                        && unallocated.get(&code).is_some_and(|missing| {
                            missing.iter().any(|(m, raw)| {
                                !a.included.contains(raw) && (*m > cover || raw != &m.to_string())
                            })
                        })
                    {
                        a.n = None;
                    }
                    if let Some(flows) = adjustments.get(&(p / 100, code.clone(), key.1.clone())) {
                        a.n = if cover == 0 && a.included.is_empty() {
                            None
                        } else {
                            adjusted_closing(a.n, cover, &a.included, flows, &mut a.adj)?
                        };
                    }
                }
                let prev = endings.entry((p, key.clone())).or_insert_with(|| a.clone());
                if prev.n.is_none() && !conflicts.contains(&(p, key.clone())) {
                    *prev = a.clone();
                }
                if prev.n != a.n && prev.n.is_some() && a.n.is_some() {
                    if p != dec {
                        record(
                            c,
                            p,
                            "期末冲突",
                            "待核实",
                            "统一调整期后期末余额不一致",
                            &code,
                            evidence(prev),
                        )?;
                    }
                    conflicts.insert((p, key.clone()));
                    prev.n = None;
                }
                if p == dec {
                    old.insert(key, prev.clone());
                }
            }
            // 仍提示单张原表证据不足，有其他已核实年初时保留其金额。
            for (p, key, mut ev) in unverified {
                ev["verifiedOpening"] = json!(new[&key].n);
                ev["rows"] = json!(1);
                record(
                    c,
                    p,
                    "年初依据",
                    "待核实",
                    "累计表年初起点或带符号勾稽未确认",
                    &key.0,
                    ev,
                )?;
            }
            let missing_table = old.is_empty() || new.is_empty();
            if missing_table {
                if !old.is_empty() || !new.is_empty() || aux {
                    let adjacent = c.query_row(
                        "SELECT count(DISTINCT p/100)=2 FROM entries WHERE p/100 IN (?1,?1-1)",
                        [y],
                        |x| x.get::<_, bool>(0),
                    )?;
                    if adjacent {
                        record(
                            c,
                            jan,
                            item,
                            "未执行",
                            "缺上年期末表或本年年初表",
                            "",
                            json!({"kind":kind,"rows":0}),
                        )?;
                    }
                }
                if extra_objects.is_empty()
                    || !c.query_row(
                        "SELECT EXISTS(SELECT 1 FROM entries WHERE p/100=?)",
                        [y],
                        |r| r.get::<_, bool>(0),
                    )?
                {
                    continue;
                }
            }
            for (key, a) in extra_objects {
                old.entry(key).or_insert(a);
            }
            let keys = old.keys().chain(new.keys()).collect::<BTreeSet<_>>();
            let mut deltas = BTreeMap::new();
            for k in &keys {
                let n = |x: Option<&Anchor>| x.map_or(Some(0), |v| v.n);
                let delta = n(new.get(*k))
                    .zip(n(old.get(*k)))
                    .and_then(|(a, b)| a.checked_sub(b));
                deltas.insert(*k, delta);
            }
            let label = |code: &str, name: &str| {
                if aux {
                    (code.to_owned(), name.to_owned())
                } else {
                    (String::new(), name.to_owned())
                }
            };
            let names = |map: &BTreeMap<(String, String), Anchor>| {
                let mut names = BTreeMap::new();
                for (k, x) in map {
                    if !x.name.is_empty() {
                        names.entry(label(&k.0, &x.name)).or_insert_with(|| {
                            if aux {
                                k.1.clone()
                            } else {
                                k.0.clone()
                            }
                        });
                    }
                }
                names
            };
            let (old_names, new_names) = (names(&old), names(&new));
            let mut offsets = BTreeMap::new();
            let mut children = BTreeMap::new();
            let mut seen = BTreeSet::new();
            for (k, d) in &deltas {
                if let Some(n) = d {
                    offsets.entry(*n).or_insert(&k.0);
                }
                if !aux {
                    if let Some(parent) = super::balance::ancestors(&k.0)
                        .rev()
                        .find(|s| seen.contains(s))
                    {
                        let total = children.entry(parent).or_insert(Some(0i128));
                        *total = total.zip(*d).map(|(v, n)| v + i128::from(n));
                    }
                    seen.insert(k.0.as_str());
                }
            }
            for key in &keys {
                let (a, b) = (old.get(*key), new.get(*key));
                let d = deltas[key];
                let name_changed = a.zip(b).is_some_and(|(x, y)| {
                    !x.adjustment_only
                        && !key.1.contains("合并:")
                        && !x.name.is_empty()
                        && !y.name.is_empty()
                        && x.name != y.name
                });
                if missing_table && !a.is_some_and(|v| v.adjustment_only) {
                    continue;
                }
                let explained = children
                    .get(key.0.as_str())
                    .is_some_and(|sum| *sum == d.map(i128::from));
                let tag = if a.is_some_and(|x| x.adjustment_only) {
                    "调整期首次出现"
                } else if a.is_none() {
                    "新增"
                } else if b.is_none() {
                    "消失"
                } else if name_changed {
                    "同编码名称变化"
                } else if d == Some(0) {
                    "相符"
                } else {
                    "金额变化"
                };
                let (status, result) = match d {
                    None if a.is_some_and(|x| x.adjustment_only) => {
                        ("待核实", "调整期首次出现，调整前余额缺依据".into())
                    }
                    None => ("待核实", "待核".to_owned()),
                    Some(0) if name_changed => ("待核实", tag.into()),
                    Some(0) => ("已相符", "相符".into()),
                    Some(_) if explained => ("说明", "上级差额已由直接下级解释".into()),
                    Some(n) => ("有差异", format!("{tag} {}", super::query::money(n))),
                };
                let recode = match (a, b) {
                    (Some(x), None) => new_names.get(&label(&key.0, &x.name)),
                    (None, Some(x)) => old_names.get(&label(&key.0, &x.name)),
                    _ => None,
                };
                let offset = d
                    .filter(|n| *n != 0)
                    .and_then(i64::checked_neg)
                    .and_then(|n| offsets.get(&n));
                let source = b.or(a).unwrap();
                record(
                    c,
                    jan,
                    item,
                    status,
                    &result,
                    &key.0,
                    json!({"kind":kind,"object":key.1,"dims":source.dims,"change":tag,"nameChanged":name_changed,"prior":a.map(|x|&x.name),"current":b.map(|x|&x.name),"delta":d,"offset":offset,"possibleRecode":recode,"from":dec,"cover":a.map(|x|x.cover),"included":a.map(|x|&x.included),"adj":a.map(|x|x.adj.join(",")),"bookAmount":a.and_then(|x|x.n),"refAmount":b.and_then(|x|x.n),"bookSrc":a.and_then(|x|x.src),"bookLine":a.and_then(|x|x.line),"refSrc":b.and_then(|x|x.src),"refLine":b.and_then(|x|x.line),"rawSource":source.p,"priorLines":a.map(|v|&v.lines),"currentLines":b.map(|v|&v.lines),"rows":a.map_or(0,|v|v.lines.len().max(1))+b.map_or(0,|v|v.lines.len())}),
                )?;
            }
        }
    }
    Ok(())
}

const ACKS: &str = "体检已核实";

pub(super) struct Reviews {
    fingerprints: BTreeMap<String, String>,
    saved: BTreeMap<String, Value>,
    history: BTreeMap<String, Vec<Value>>,
}
impl Reviews {
    pub(super) fn before_level_refresh(c: &Connection) -> Result<Option<Self>> {
        let raw = super::setting(c, ACKS)?;
        if raw.is_empty() || raw == "{}" {
            return Ok(None);
        }
        super::put(c, "层级复核前体检已核实", &raw)?;
        // 旧版只有三个证据字段。先按原事项验证，禁止用旧指纹覆盖已变更的完整证据。
        let fingerprints = Self::fingerprints(c, "调整期覆盖", false, true)?;
        let mut saved: BTreeMap<String, Value> = serde_json::from_str(&raw)?;
        saved.retain(|key, ack| {
            fingerprints
                .get(key)
                .is_some_and(|fp| ack["fingerprint"] == *fp)
        });
        Ok((!saved.is_empty()).then_some(Self {
            fingerprints,
            saved,
            history: Default::default(),
        }))
    }

    pub(super) fn restore_adjustments(self, c: &Connection) -> Result<()> {
        let prior = Self::fingerprints(c, "调整期覆盖", false, true)?;
        let mut current = Self::read(c, "")?;
        // 分组键包含期间、科目和对象。只升级前后同键、同旧指纹的单行事项。
        for (key, mut ack) in self.saved {
            if prior.get(&key) == self.fingerprints.get(&key) {
                ack["fingerprint"] = json!(current.fingerprints[&key]);
                current.saved.entry(key).or_insert(ack);
            }
        }
        super::put(c, ACKS, &serde_json::to_string(&current.saved)?)
    }

    pub(super) fn before_migration(c: &Connection) -> Result<Option<Self>> {
        let raw = super::setting(c, ACKS)?;
        if raw.is_empty() || raw == "{}" {
            return Ok(None);
        }
        // 与转义在同一事务内留存原件，连已失效、无法唯一匹配的历史备注也不丢。
        super::put(c, "辅助转义前体检已核实", &raw)?;
        Ok(Some(Self::load(c, "", &raw, false)?))
    }

    pub(super) fn restore_migrated(self, c: &Connection) -> Result<()> {
        let mut current = Self::read(c, "")?;
        // 仅迁移这一刻按旧编码比对。后续重导仍须区分展示同文的专栏值与组合值。
        let prior = Self::fingerprints(c, "", true, false)?;
        let mut targets = BTreeMap::new();
        for (key, fingerprint) in &current.fingerprints {
            // 分组数组只有末项可能是辅助对象。科目编码、凭证号等必须按字面比较。
            let mut old_key = key.clone();
            if !self.fingerprints.contains_key(key) && key.contains('\u{e000}') {
                if let Ok(mut fields) = serde_json::from_str::<Vec<Value>>(key) {
                    if let Some(Value::String(object)) = fields.last_mut() {
                        *object = dims::decode(object).into_owned();
                        old_key = serde_json::to_string(&fields)?;
                    }
                }
            }
            let identity = (old_key, &prior[key]);
            targets
                .entry(identity)
                .and_modify(|v| *v = None)
                .or_insert(Some((key, fingerprint)));
        }
        for (key, mut ack) in self.saved {
            if current.saved.contains_key(&key) {
                continue;
            }
            let identity = (key.clone(), &self.fingerprints[&key]);
            if let Some(Some((next, fingerprint))) = targets.get(&identity) {
                ack["fingerprint"] = json!(fingerprint);
                current.saved.entry((*next).clone()).or_insert(ack);
            }
        }
        super::put(c, ACKS, &serde_json::to_string(&current.saved)?)
    }

    pub(super) fn read(c: &Connection, item: &str) -> Result<Self> {
        Self::load(c, item, &super::setting(c, ACKS)?, false)
    }

    fn fingerprints(
        c: &Connection,
        item: &str,
        legacy: bool,
        old_adjustment: bool,
    ) -> Result<BTreeMap<String, String>> {
        // 只还原辅助字段。凭证摘要、科目名称、凭证号本身也可能包含字面转义符。
        let (entry, object, result, adjustment) = if legacy {
            ("coalesce((SELECT dims FROM original WHERE id=e.id),e.dims)",
             dims::sql_text("json_extract(i.evidence,'$.object')"),
             format!("CASE WHEN i.item IN ('辅助待核','辅助关联','辅助冲突') THEN {} ELSE i.result END",dims::sql_text("i.result")),
             // 调整明细按原编码重排。只转换主行辅助对象与每条明细的第九列。
             // 连接空串使结果仍为旧指纹存储的文本，避免 json_array 将其嵌成对象。
             format!("CASE WHEN instr(i.evidence,char(57344))=0 THEN i.evidence ELSE
                json_set(i.evidence,'$.object',{},'$.details',json((
                  SELECT json_group_array(json(part) ORDER BY part) FROM (
                    SELECT json_set(d.value,'$[8]',{}) part FROM json_each(i.evidence,'$.details') d
                  ))))||'' END",
                dims::sql_text("json_extract(i.evidence,'$.object')"),
                dims::sql_text("json_extract(d.value,'$[8]')")))
        } else {
            (
                "e.dims",
                "json_extract(i.evidence,'$.object')".into(),
                "i.result".into(),
                "i.evidence".into(),
            )
        };
        let evidence = if old_adjustment {
            "json_object('from',json_extract(i.evidence,'$.from'),'kind',json_extract(i.evidence,'$.kind'))"
        } else {
            "i.evidence"
        };
        let unique = if old_adjustment {
            "HAVING count(*)=1"
        } else {
            ""
        };
        let mut stmt = c.prepare(&format!(
            "WITH parts AS (
              SELECT i.group_key, json_array(i.item,i.status,coalesce(i.raw_period,i.rawp),i.code,i.v,
                {result},i.row_count,i.dr_delta,i.cr_delta,
                CASE WHEN i.item='辅助余额同维度多行' THEN json_extract(i.evidence,'$.members','$.bookOpening','$.refOpening','$.bookAmount','$.refAmount','$.bookDr','$.bookCr','$.refDr','$.refCr','$.cover','$.included','$.auxCover','$.auxIncluded')
                  WHEN i.item='调整期覆盖' AND NOT {old_adjustment} THEN {adjustment} ELSE json_extract({evidence},'$.from','$.cover','$.included','$.adj','$.kind',
                  '$.bookAmount','$.refAmount','$.bookDr','$.bookCr','$.refDr','$.refCr',
                  '$.delta','$.prior','$.current','$.memberCount','$.verifiedOpening') END,
                CASE WHEN i.item NOT IN ('疑似重复','辅助分配') THEN {object} END,
                e.day,e.memo,e.dr,e.cr,{entry},e.ref) part
              FROM issues i LEFT JOIN entries e ON e.id=CASE WHEN i.item IN ('疑似重复','辅助分配')
                THEN json_extract(i.evidence,'$.object') ELSE json_extract(i.evidence,'$.id') END
              WHERE i.status IN ('有差异','待核实') AND (?1='' OR i.item=?1)
              UNION ALL SELECT '挂起:'||rowid,json_array(kind,original_key,reason,summary,tag,note)
              FROM pending WHERE ?1 IN ('','挂起'))
             SELECT group_key,json_group_array(part ORDER BY part) FROM parts GROUP BY group_key {unique}"
        ))?;
        let rows = stmt.query_map([item], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn load(c: &Connection, item: &str, raw: &str, reimport: bool) -> Result<Self> {
        let mut saved: BTreeMap<String, Value> =
            serde_json::from_str(if raw.is_empty() { "{}" } else { raw })?;
        let fingerprints = Self::fingerprints(c, item, false, false)?;
        if reimport {
            // 原账重导时分录号和来源号会重排。只迁移能唯一对应的旧记录。
            let mut targets = BTreeMap::new();
            for (key, fingerprint) in &fingerprints {
                targets
                    .entry(fingerprint.as_str())
                    .and_modify(|v| *v = None)
                    .or_insert(Some(key));
            }
            let mut moved = BTreeMap::new();
            for (key, ack) in &saved {
                if fingerprints.contains_key(key) || !key.starts_with("[\"") {
                    continue;
                }
                if let Some(Some(next)) = targets.get(ack["fingerprint"].as_str().unwrap_or("")) {
                    moved
                        .entry(*next)
                        .and_modify(|v| *v = None)
                        .or_insert(Some(ack.clone()));
                }
            }
            for (key, ack) in moved {
                if let Some(ack) = ack {
                    saved.entry(key.clone()).or_insert(ack);
                }
            }
        }
        saved.retain(|k, v| fingerprints.get(k).is_some_and(|f| v["fingerprint"] == *f));
        Ok(Self {
            fingerprints,
            saved,
            history: serde_json::from_str(&super::setting(c, "体检处理记录")?).unwrap_or_default(),
        })
    }

    pub(super) fn filter(&self, field: &str) -> String {
        let keys = json!(self.saved.keys().collect::<Vec<_>>());
        format!(
            "{field} IN (SELECT value FROM json_each({}))",
            super::query::quote(&keys.to_string())
        )
    }

    pub(super) fn annotate(&self, data: &mut Value) {
        let key = data["groupKey"].as_str().unwrap_or_default();
        let actionable = matches!(data["status"].as_str(), Some("有差异" | "待核实"));
        let ack = self.saved.get(key).filter(|_| actionable);
        let fingerprint = self
            .fingerprints
            .get(key)
            .filter(|_| actionable)
            .cloned()
            .unwrap_or_else(|| json!([key, data["status"], data["rowCount"]]).to_string());
        let history = json!(self.history.get(key));
        data["history"] = history;
        data["fingerprint"] = json!(fingerprint);
        data["acked"] = json!(ack.is_some());
        data["ackStatus"] = json!(if ack.is_some() {
            "已核实"
        } else if actionable {
            "待核实"
        } else {
            "—"
        });
        data["ackNote"] = json!(ack.and_then(|v| v["note"].as_str()).unwrap_or(""));
        data["ackAt"] = json!(ack.and_then(|v| v["at"].as_str()).unwrap_or(""));
    }
}

pub fn acknowledge(c: &mut Connection, a: &Value, undo: bool) -> Result<usize> {
    let tx = c.transaction()?;
    let mut reviews = Reviews::read(&tx, "")?;
    let list = a[if undo { "groupKeys" } else { "items" }]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow::anyhow!("请选择体检事项"))?;
    let at: String = tx.query_row("SELECT datetime('now','localtime')", [], |r| r.get(0))?;
    let note = a["note"].as_str().unwrap_or("");
    for row in list {
        let key = if undo { row } else { &row["groupKey"] }
            .as_str()
            .unwrap_or("");
        if undo {
            let Some(old) = reviews.saved.remove(key) else {
                continue;
            };
            reviews.history.entry(key.into()).or_insert_with(|| {
                vec![json!({"action":"已核实","at":old["at"],"note":old["note"]})]
            });
        } else {
            ensure!(
                reviews
                    .fingerprints
                    .get(key)
                    .is_some_and(|f| row["fingerprint"] == *f),
                "账套已更新，请刷新体检后重新展开"
            );
            reviews.saved.insert(
                key.into(),
                json!({"fingerprint":row["fingerprint"],"note":note,"at":at}),
            );
        }
        reviews
            .history
            .entry(key.into())
            .or_default()
            .push(json!({"at":at,"note":note,"action":if undo {"撤销核实"} else {"已核实"}}));
    }
    super::put(
        &tx,
        "体检处理记录",
        &serde_json::to_string(&reviews.history)?,
    )?;
    super::put(&tx, ACKS, &serde_json::to_string(&reviews.saved)?)?;
    tx.commit()?;
    Ok(reviews.fingerprints.len() - reviews.saved.len())
}

pub fn overview(c: &Connection) -> Result<Value> {
    let reviews = Reviews::read(c, "")?;
    let mut groups = vec![];
    let mut pending = 0i64;
    for r in sets(
        c,
        &format!(
            "WITH data AS (
        SELECT item,status,group_key,row_count FROM issues
        UNION ALL SELECT '挂起','待核实','挂起:'||rowid,1 FROM pending)
        SELECT item,status,count(DISTINCT group_key),sum(row_count),
        count(DISTINCT group_key) FILTER (WHERE status IN ('有差异','待核实') AND {})
        FROM data GROUP BY item,status ORDER BY item,status",
            reviews.filter("group_key")
        ),
    )? {
        let count: i64 = r[2].parse()?;
        let acked: i64 = r[4].parse()?;
        let todo = if matches!(r[1].as_str(), "有差异" | "待核实") {
            count - acked
        } else {
            0
        };
        pending += todo;
        groups.push(json!({"item":r[0],"status":r[1],"count":count,"pending":todo,"acked":acked,"rowCount":r[3].parse::<i64>()?}));
    }
    let coverage=sets(c,"SELECT DISTINCT p/100,CASE WHEN p%100>12 THEN '调整期' WHEN k='J' THEN '序时账' WHEN k='A' THEN '辅助明细' WHEN k='H' THEN '辅助余额' WHEN firstp=p THEN '月表' ELSE '累计表' END,rawp,firstp,cover,included FROM entries ORDER BY 1,2,3,4")?;
    let mut sources = Vec::new();
    for r in sets(c, "SELECT id,file,sheet,card FROM sources ORDER BY id DESC")? {
        let card: Value = serde_json::from_str(&r[3]).unwrap_or_default();
        let lines = |name: &str| card[name].as_array().cloned().unwrap_or_default();
        let period = card["period"]
            .as_str()
            .filter(|v| !v.is_empty())
            .or_else(|| card["year"].as_str())
            .unwrap_or_default();
        sources.push(json!({"id":r[0].parse::<i64>()?,"file":r[1],"sheet":r[2],"period":period,"dates":lines("date_conflicts"),"states":lines("status_conflicts"),"skipped":lines("skipped"),"warning":([card["error"].as_str(),card["warning"].as_str()].into_iter().flatten().filter(|s|!s.is_empty()).collect::<Vec<_>>().join("，"))}));
    }
    Ok(
        json!({"retryMessage":super::setting(c,RETRY)?,"sources":sources,"coverage":coverage,"groups":groups,"pending":pending,"acked":reviews.saved.len()}),
    )
}
pub fn refresh_where(c: &Connection, predicate: &str) -> Result<()> {
    let ps = sets(
        c,
        &format!("SELECT DISTINCT p FROM entries WHERE {predicate}"),
    )?
    .into_iter()
    .map(|r| r[0].parse())
    .collect::<Result<_, _>>()?;
    refresh_optional(c, &ps)
}

#[cfg(test)]
mod 六轮调整 {
    use super::*;

    fn 样本(kind: &str, opening: i64) -> Connection {
        let mut c = Connection::open_in_memory().unwrap();
        crate::db::resources::tune(&c, 1).unwrap();
        crate::db::migrate(&mut c, false).unwrap();
        for (p, start, dr) in [(202512, 0, 100), (202513, 100, 20), (202601, opening, 40)] {
            c.execute("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
                VALUES(?1,?2,?2,?2,?2,'1002','银行存款',?3,?4,?5,0,?4+?5,1,1,'','')",
                params![kind, p, if kind == "H" { "客户:甲" } else { "" }, start*10000, dr*10000]).unwrap();
        }
        c
    }

    fn 衔接(c: &Connection, kind: &str) -> (String, i64, i64) {
        refresh(c, &[202513].into()).unwrap();
        c.query_row(
            "SELECT status,json_extract(evidence,'$.bookAmount'),json_extract(evidence,'$.delta')
            FROM issues WHERE item=? AND code='1002' AND p=202601",
            [if kind == "H" {
                "辅助跨年衔接"
            } else {
                "跨年衔接"
            }],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    }

    fn 多层表(first: i64) -> Connection {
        let mut c = Connection::open_in_memory().unwrap();
        crate::db::resources::tune(&c, 1).unwrap();
        crate::db::migrate(&mut c, false).unwrap();
        for (k, ds, n) in [
            ("B", "", 200),
            ("H", "客户:甲", 100),
            ("H", "客户:甲；部门:销售部；项目:A", 60),
            ("H", "客户:甲；部门:销售部；项目:B", 40),
        ] {
            c.execute("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price,enabled)
                VALUES(?1,202502,'202502',?2,202502,'1122','应收账款',?3,0,?4,0,?4,1,1,'','','是')",
                params![k,first,ds,n*10000]).unwrap();
        }
        c
    }

    #[test]
    fn 十轮01_单边留空与填零均只核对末级项目() {
        for first in [202502, 202501] {
            for zero in ["0", "NULL"] {
                let c = 多层表(first);
                c.execute_batch(&format!("UPDATE entries SET
                    dr=CASE WHEN dims LIKE '%项目:B' THEN {zero} ELSE 1200000 END,
                    cr=CASE WHEN dims LIKE '%项目:A' THEN {zero} ELSE 200000 END,
                    closing=CASE WHEN dims LIKE '%项目:A' THEN 1200000 WHEN dims LIKE '%项目:B' THEN -200000 ELSE 1000000 END
                    WHERE k='H'")).unwrap();
                let q = crate::db::query::Query {
                    from: first,
                    to: 202502,
                    ..Default::default()
                };
                let t = crate::db::balance::build(&c, &q, true).unwrap();
                assert_eq!(t.rows.len(), 2);
                assert!(t.rows.iter().all(|r| r[3].contains("项目:")));
                compare_aux(&c, 202502).unwrap();
                assert_eq!(sets(&c, "SELECT status,result,json_extract(evidence,'$.refAmount') FROM issues WHERE item='辅助余额核对'").unwrap(),
                    [["有差异", "借方、贷方、期末不一致", "1000000"]]);
            }
        }
    }

    #[test]
    fn 十轮01_双空发生额及缺失期初期末不可当零() {
        for missing in ["dr=NULL,cr=NULL", "opening=NULL", "closing=NULL"] {
            let c = 多层表(202502);
            c.execute_batch(&format!(
                "UPDATE entries SET dr=0,closing=0 WHERE dims LIKE '%项目:A';
                UPDATE entries SET dr=400000,closing=400000 WHERE dims='客户:甲';
                UPDATE entries SET {missing} WHERE dims LIKE '%项目:A'"
            ))
            .unwrap();
            compare_aux(&c, 202502).unwrap();
            assert_eq!(
                sets(
                    &c,
                    "SELECT json_extract(evidence,'$.rows') FROM issues WHERE item='辅助余额核对'"
                )
                .unwrap(),
                [["4"]]
            );
        }
    }

    #[test]
    fn 十轮02_同净额调整逐边比较单边凭证和分户() {
        let mut results = Vec::new();
        for case in ["仅余额", "明确零", "贷方空", "两笔凭证", "两个分户"] {
            let c = 样本("H", 120);
            c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
                SELECT 'B',p,rawp,firstp,cover,code,name,'',opening,300000,100000,closing,2,1,'','' FROM entries WHERE p=202513").unwrap();
            c.execute_batch(match case {
                "仅余额" => "UPDATE entries SET dr=NULL,cr=NULL WHERE p=202513",
                "明确零" => "",
                "贷方空" => "UPDATE entries SET cr=NULL WHERE p=202513 AND k='H'",
                "两笔凭证" => "UPDATE entries SET k='J',cr=NULL WHERE k='B';
                    INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,cr,src,line,unit,price)
                    VALUES('J',202513,'202513',202513,202513,'1002','银行存款','',100000,2,2,'','')",
                _ => "UPDATE entries SET dr=400000,cr=NULL,closing=1400000 WHERE k='H' AND p=202513;
                    UPDATE entries SET opening=1400000,closing=1800000 WHERE p=202601;
                    INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
                    SELECT k,p,rawp,firstp,cover,code,name,'客户:乙',CASE WHEN p=202601 THEN -200000 ELSE 0 END,
                    NULL,CASE WHEN p=202513 THEN 200000 ELSE 0 END,CASE WHEN p=202512 THEN 0 ELSE -200000 END,src,2,'',''
                    FROM entries WHERE k='H'",
            }).unwrap();
            refresh(&c, &[202513].into()).unwrap();
            let rows = sets(&c, "SELECT status FROM issues WHERE item='辅助跨年衔接'").unwrap();
            assert_eq!(rows.len(), if case == "两个分户" { 2 } else { 1 });
            assert!(rows.iter().all(|r| r == &rows[0]));
            results.push(rows[0][0].clone());
        }
        assert_eq!(results, ["已相符", "待核实", "待核实", "待核实", "待核实"]);
    }

    #[test]
    fn 九轮01_普通月与累计表不得掩盖主账差额() {
        for first in [202502, 202501] {
            let c = 多层表(first);
            compare_aux(&c, 202502).unwrap();
            assert_eq!(sets(&c, "SELECT status,json_extract(evidence,'$.refAmount') FROM issues WHERE item='辅助余额核对'").unwrap(), [["有差异","1000000"]]);
        }
    }

    #[test]
    fn 九轮01_空白总计在客户小计之后核平() {
        for first in [202502, 202501] {
            let c = 多层表(first);
            c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
                SELECT k,p,rawp,firstp,cover,code,name,'',opening,dr,cr,closing,src,4,'','' FROM entries WHERE dims='客户:甲'").unwrap();
            let q = super::super::query::Query {
                from: first,
                to: 202502,
                ..Default::default()
            };
            let t = super::super::balance::build(&c, &q, true).unwrap();
            assert_eq!(t.rows.len(), 2);
            assert!(t.rows.iter().all(|r| r[3].contains("项目:")));
            compare_aux(&c, 202502).unwrap();
            assert_eq!(sets(&c, "SELECT status,json_extract(evidence,'$.refAmount') FROM issues WHERE item='辅助余额核对'").unwrap(), [["有差异","1000000"]]);
        }
    }

    #[test]
    fn 九轮01_跨年仅衔接末级项目并保留异源余额() {
        let c = 样本("H", 120);
        c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            SELECT k,p,rawp,firstp,cover,code,name,d,opening,dr,cr,closing,src,2,'','' FROM entries
            CROSS JOIN (SELECT '' d UNION ALL SELECT '客户:甲；项目:A')").unwrap();
        refresh(&c, &[202513].into()).unwrap();
        assert_eq!(
            sets(&c, "SELECT status FROM issues WHERE item='辅助跨年衔接'").unwrap(),
            [["已相符"]]
        );
        c.execute_batch("UPDATE entries SET src=2 WHERE dims='客户:甲' AND p=202512")
            .unwrap();
        refresh(&c, &[202513].into()).unwrap();
        assert_eq!(
            sets(&c, "SELECT count(*) FROM issues WHERE item='辅助跨年衔接'").unwrap(),
            [["2"]]
        );
    }

    #[test]
    fn 九轮02_主辅调整表同按净变动衔接() {
        let c = 样本("H", 120);
        c.execute_batch("UPDATE entries SET dr=NULL,cr=NULL WHERE p=202513;
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,closing,src,line,unit,price)
            SELECT 'B',p,rawp,firstp,cover,code,name,'',opening,closing,2,1,'','' FROM entries WHERE p=202513").unwrap();
        assert_eq!(衔接(&c, "H"), ("已相符".into(), 1200000, 0));
        c.execute_batch("UPDATE entries SET dr=200000,cr=0 WHERE p=202513 AND k='H'")
            .unwrap();
        assert_eq!(衔接(&c, "H"), ("已相符".into(), 1200000, 0));
        c.execute_batch("UPDATE entries SET dr=300000,cr=100000 WHERE p=202513 AND k='B'")
            .unwrap();
        refresh(&c, &[202513].into()).unwrap();
        assert_eq!(
            sets(&c, "SELECT status FROM issues WHERE item='辅助跨年衔接'").unwrap(),
            [["待核实"]]
        );
    }

    #[test]
    fn 独立调整表揭示跨年差额() {
        for kind in ["B", "H"] {
            let c = 样本(kind, 100);
            assert_eq!(衔接(&c, kind), ("有差异".into(), 1200000, -200000));
        }
    }

    #[test]
    fn 独立调整表衔接相符且凭证不重计() {
        for kind in ["B", "H"] {
            let c = 样本(kind, 120);
            let expected = ("已相符".into(), 1200000, 0);
            assert_eq!(衔接(&c, kind), expected);
            c.execute(
                "INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line)
                SELECT ?,p,rawp,firstp,cover,code,name,dims,dr,cr,2,1 FROM entries WHERE p=202513",
                [if kind == "H" { "A" } else { "J" }],
            )
            .unwrap();
            assert_eq!(衔接(&c, kind), expected);
        }
    }

    #[test]
    fn 只列期初期末的调整表按净变动衔接() {
        let c = 样本("B", 120);
        c.execute_batch("UPDATE entries SET dr=NULL,cr=NULL WHERE p=202513")
            .unwrap();
        let q = crate::db::query::Query {
            from: 202512,
            to: 202512,
            ..Default::default()
        };
        let t = crate::db::balance::build(&c, &q, false).unwrap();
        assert_eq!(t.rows[0][9], "120.00");
        assert_eq!(衔接(&c, "B"), ("已相符".into(), 1200000, 0));
    }

    #[test]
    fn 八轮01_跳层调整小计与中间小计均不重计() {
        let c = 样本("H", 140);
        c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price) VALUES
            ('H',202513,'202513',202513,202513,'1002','银行存款','客户:甲；部门:销售部；项目:A',700000,120000,0,820000,1,2,'',''),
            ('H',202513,'202513',202513,202513,'1002','银行存款','客户:甲；部门:销售部；项目:B',300000,80000,0,380000,1,3,'','')").unwrap();
        assert_eq!(衔接(&c, "H"), ("有差异".into(), 1200000, 200000));
        c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            SELECT k,p,rawp,firstp,cover,code,name,'客户:甲；部门:销售部',opening,dr,cr,closing,src,4,'',''
            FROM entries WHERE p=202513 AND line=1").unwrap();
        assert_eq!(衔接(&c, "H"), ("有差异".into(), 1200000, 200000));
        c.execute_batch("UPDATE entries SET src=2 WHERE p=202513 AND line=1")
            .unwrap();
        assert_eq!(衔接(&c, "H"), ("已相符".into(), 1400000, 0));
    }

    #[test]
    fn 原账170_筛选批量核实撤销仍留记录() {
        let mut c = 样本("H", 120);
        c.execute_batch("WITH RECURSIVE nums(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM nums WHERE x<360)
            INSERT INTO issues(p,item,result,code,v,status,group_key,evidence)
            SELECT 202601,'批次测试','同额',printf('%04d',x),'','待核实','测试组'||x,'{}' FROM nums").unwrap();
        let all = Reviews::read(&c, "批次测试").unwrap();
        assert_eq!(all.fingerprints.len(), 360);
        let batch = all
            .fingerprints
            .iter()
            .take(320)
            .map(|(k, v)| json!({"groupKey":k,"fingerprint":v}))
            .collect::<Vec<_>>();
        acknowledge(&mut c, &json!({"items":batch,"note":"已对原表"}), false).unwrap();
        assert_eq!(Reviews::read(&c, "批次测试").unwrap().saved.len(), 320);
        let keys = batch
            .iter()
            .map(|x| x["groupKey"].clone())
            .collect::<Vec<_>>();
        acknowledge(&mut c, &json!({"groupKeys":keys}), true).unwrap();
        let check = Reviews::read(&c, "批次测试").unwrap();
        assert!(check.saved.is_empty());
        let mut row = json!({"groupKey":keys[0],"status":"待核实"});
        check.annotate(&mut row);
        assert_eq!(row["history"][0]["note"], "已对原表");
        assert_eq!(row["history"][1]["action"], "撤销核实");
    }

    #[test]
    fn 八轮02_被净额覆盖的凭证借贷变化撤销核实() {
        let mut c = 样本("H", 120);
        c.execute_batch(
            "UPDATE entries SET cover=0 WHERE p=202512;
            UPDATE entries SET dims='客户:甲；项目:A',dr=NULL,cr=NULL WHERE p=202513;
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line,v) VALUES
            ('J',202513,'202513',202513,202513,'1002','银行存款','客户:甲',200000,0,2,1,'1'),
            ('J',202513,'202513',202513,202513,'2202','应付账款','',0,200000,2,2,'1')",
        )
        .unwrap();
        let check = |c: &Connection| {
            refresh(c, &[202513].into()).unwrap();
            let sql = adjustment_sources(c, 202512, 202599).unwrap();
            let net: i64 = c
                .query_row(
                    &format!(
                        "{sql} SELECT sum(coalesce(closing-opening,dr-cr)) FROM adj WHERE kind='H'"
                    ),
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(net, 200000);
            Reviews::read(c, "调整期覆盖").unwrap()
        };
        let old = check(&c);
        let (key, fp) = old.fingerprints.first_key_value().unwrap();
        acknowledge(
            &mut c,
            &json!({"items":[{"groupKey":key,"fingerprint":fp}]}),
            false,
        )
        .unwrap();
        assert_eq!(check(&c).saved.len(), 1);
        c.execute_batch("UPDATE entries SET dr=dr+100000,cr=cr+100000 WHERE k='J'")
            .unwrap();
        let new = check(&c);
        assert_ne!(&new.fingerprints[key], fp);
        assert!(new.saved.is_empty());
        let evidence: String = c
            .query_row(
                "SELECT evidence FROM issues WHERE item='调整期覆盖' AND code='1002'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let e: Value = serde_json::from_str(&evidence).unwrap();
        assert_eq!(e["journalDr"], 300000);
        assert_eq!(e["journalCr"], 100000);
        assert_eq!(e["journalCount"], 1);
        assert_eq!(e["details"].as_array().unwrap().len(), 2);
        c.execute_batch("UPDATE entries SET cover=p WHERE p=202512")
            .unwrap();
        assert_eq!(衔接(&c, "H"), ("已相符".into(), 1200000, 0));
    }

    #[test]
    fn 七轮01_辅助调整小计与明细只计一次() {
        let c = 样本("H", 140);
        c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            SELECT k,p,rawp,firstp,cover,code,name,'客户:甲；项目:A',opening,dr,cr,closing,src,2,'',''
            FROM entries WHERE p=202513").unwrap();
        assert_eq!(衔接(&c, "H"), ("有差异".into(), 1200000, 200000));
    }

    #[test]
    fn 七轮01_上级凭证与下级净变动只计一次() {
        let c = 样本("B", 120);
        c.execute_batch(
            "UPDATE entries SET code='100201',dr=NULL,cr=NULL WHERE p=202513;
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line)
            VALUES('J',202513,'202513',202513,202513,'1002','银行存款','',200000,0,2,1)",
        )
        .unwrap();
        assert_eq!(衔接(&c, "B"), ("已相符".into(), 1200000, 0));
    }

    #[test]
    fn 七轮02_调整净变动不能当成完整发生额() {
        let mut c = 样本("B", 120);
        c.execute_batch("UPDATE entries SET dr=NULL,cr=NULL WHERE p=202513;
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            SELECT k,p,rawp,firstp,cover,'6001','主营业务收入','',-opening,cr,dr,-closing,src,2,'',''
            FROM entries WHERE p<202601").unwrap();
        let args = json!({"from":202512,"to":202512});
        let r = crate::reports::run(&mut c, &args).unwrap();
        assert_eq!(r["reliability"]["6001"]["movement"], "缺依据");
        assert!(r["income"]
            .as_array()
            .unwrap()
            .contains(&json!(["营业收入", ""])));
        let q = serde_json::from_value(args.clone()).unwrap();
        let t = crate::db::balance::build(&c, &q, false).unwrap();
        assert_eq!(&t.rows[0][6..10], ["", "", "借", "120.00"]);
        assert_eq!(&t.rows[1][6..10], ["", "", "贷", "120.00"]);
        assert_eq!(t.incomplete_flows.len(), 2);
        c.execute_batch("UPDATE entries SET cover=202513,dr=dr*12/10,cr=cr*12/10,closing=closing*12/10 WHERE p=202512").unwrap();
        let r = crate::reports::run(&mut c, &args).unwrap();
        assert_eq!(r["reliability"]["6001"]["movement"], "有效数值");
        assert!(r["income"]
            .as_array()
            .unwrap()
            .contains(&json!(["营业收入", "120.00"])));
    }

    #[test]
    fn 七轮03_调整净变动变更撤销原核实() {
        let mut c = 样本("B", 120);
        c.execute_batch(
            "UPDATE entries SET cover=0 WHERE p=202512;
            UPDATE entries SET dr=NULL,cr=NULL WHERE p=202513",
        )
        .unwrap();
        let ps = [202513].into();
        refresh(&c, &ps).unwrap();
        let old = Reviews::read(&c, "调整期覆盖").unwrap();
        let (key, fp) = old.fingerprints.first_key_value().unwrap();
        acknowledge(
            &mut c,
            &json!({"items":[{"groupKey":key,"fingerprint":fp}]}),
            false,
        )
        .unwrap();
        refresh(&c, &ps).unwrap();
        assert_eq!(Reviews::read(&c, "调整期覆盖").unwrap().saved.len(), 1);
        c.execute_batch("UPDATE entries SET closing=1300000 WHERE p=202513")
            .unwrap();
        refresh(&c, &ps).unwrap();
        let new = Reviews::read(&c, "调整期覆盖").unwrap();
        assert_ne!(&new.fingerprints[key], fp);
        assert!(new.saved.is_empty());
    }

    #[test]
    fn 体检只取调整表末级() {
        let c = 样本("B", 120);
        c.execute_batch("UPDATE entries SET cover=0 WHERE p=202512;
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line)
            SELECT k,p,rawp,firstp,cover,'100201',name,dims,opening,dr,cr,closing,1,2 FROM entries WHERE p=202513").unwrap();
        refresh(&c, &[202512].into()).unwrap();
        let dr: i64 = c
            .query_row(
                "SELECT json_extract(evidence,'$.adjustDr') FROM issues
            WHERE item='调整期覆盖' AND code='1002'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(dr, 200000);
        c.execute_batch("UPDATE entries SET cover=p WHERE p=202512")
            .unwrap();
        assert_eq!(衔接(&c, "B"), ("已相符".into(), 1200000, 0));
        c.execute_batch(
            "INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line)
            VALUES('J',202513,'202513',202513,202513,'1002','银行存款','',200000,0,2,1)",
        )
        .unwrap();
        assert_eq!(衔接(&c, "B"), ("已相符".into(), 1200000, 0));
    }
}
