use super::*;
use crate::{
    db::{
        self,
        audit::sets,
        query::{money, quote},
    },
    importer::parse::amount,
};
use anyhow::{ensure, Context};
use regex::Regex;
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        Arc, Mutex,
    },
};
#[derive(Default, Clone)]
pub struct Job {
    token: Arc<AtomicU64>,
    status: Arc<Mutex<String>>,
}
impl Job {
    pub fn stop(&self) {
        self.token.fetch_add(1, SeqCst);
        *self.status.lock().unwrap() = "已停止".into()
    }
    pub fn status(&self) -> String {
        self.status.lock().unwrap().clone()
    }
    pub fn start(&self, path: PathBuf, v: String, ms: u64) {
        let this = self.clone();
        let id = this.token.fetch_add(1, SeqCst) + 1;
        *self.status.lock().unwrap() = "准备中".into();
        std::thread::spawn(move || {
            let update = |s: String| {
                let mut msg = this.status.lock().unwrap();
                if this.token.load(SeqCst) == id {
                    *msg = s
                }
            };
            let work = || -> Result<()> {
                let mut c = Connection::open(path)?;
                db::resources::tune(&c, 1)?;
                c.busy_timeout(Duration::from_secs(5))?;
                let total: i64 = if v.is_empty() {
                    c.query_row(
                        "SELECT count(DISTINCT v) FROM entries WHERE k='J'",
                        [],
                        |r| r.get(0),
                    )?
                } else {
                    1
                };
                let mut last = String::new();
                let mut done = 0;
                let width = (db::resources::budget().workers * 128)
                    .min((total as usize / 8).clamp(256, 4096));
                loop {
                    if this.token.load(SeqCst) != id {
                        return Ok(());
                    }
                    let batch = if !v.is_empty() {
                        vec![vec![v.clone()]]
                    } else {
                        sets(&c,&format!("SELECT DISTINCT v FROM entries INDEXED BY voucher WHERE k='J' AND v>{} ORDER BY v LIMIT {width}",quote(&last)))?
                    };
                    if batch.is_empty() {
                        break;
                    }
                    last = batch.last().unwrap()[0].clone();
                    let mut inputs = Vec::with_capacity(batch.len());
                    for row in &batch {
                        if this.token.load(SeqCst) != id {
                            return Ok(());
                        }
                        let r = crate::closing::voucher(&c, &row[0])?;
                        let reversal = if r.iter().any(|x| x.memo.starts_with(['[', '【'])) {
                            Some(reverse(&c, &r, ms)?)
                        } else {
                            None
                        };
                        inputs.push((r, reversal));
                    }
                    let results = db::resources::chunks(&inputs, 128, |part| {
                        let mut pairs = Vec::with_capacity(part.len());
                        for (r, rev) in part {
                            if this.token.load(SeqCst) != id {
                                break;
                            }
                            pairs.push(rev.clone().unwrap_or_else(|| split(r, ms)));
                        }
                        Ok(pairs)
                    })?;
                    let tx =
                        c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                    if this.token.load(SeqCst) != id {
                        return Ok(());
                    }
                    for ((key, (r, _)), pairs) in
                        batch.iter().zip(inputs).zip(results.into_iter().flatten())
                    {
                        if this.token.load(SeqCst) != id {
                            return Ok(());
                        }
                        store(&tx, &key[0], &r, &pairs, false)?;
                        done += 1;
                    }
                    tx.commit()?;
                    update(format!("拆分中 {done} / {total}"));
                    if !v.is_empty() {
                        break;
                    }
                }
                drop(c);
                update(format!("已完成 {done} 张"));
                Ok(())
            };
            if let Err(e) = work() {
                update(format!("拆分停止 {e}"))
            }
        });
    }
}
pub fn reverse(c: &Connection, r: &[Line], ms: u64) -> Result<Vec<Edge>> {
    if !r.iter().any(|x| {
        x.memo.starts_with(['[', '【'])
            && ["冲销", "红冲", "冲回"].iter().any(|w| x.memo.contains(w))
    }) {
        return Ok(split(r, ms));
    }
    let started = Instant::now();
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[\[【](?:冲销|冲回|红冲)\s*(\d{4})[./-](\d{1,2})[./-](\d{1,2})\s*([^\s\-－\]】]+)\s*[-－]\s*(\d+)号凭证[\]】](.*)$").unwrap()
    });
    let mut old = BTreeMap::<String, Vec<(usize, String)>>::new();
    let mut fresh = vec![];
    let mut out = vec![];
    let pending = |i: usize| Edge {
        i,
        j: i,
        a: r[i].net(),
        b: 0,
        why: "原凭证引用待核",
    };
    for (i, x) in r.iter().enumerate() {
        if let Some(m) = RE.captures(&x.memo) {
            let date = format!("{}-{:0>2}-{:0>2}", &m[1], &m[2], &m[3]);
            if !x.day.starts_with(&m[1]) || date >= x.day {
                out.push(pending(i));
                continue;
            }
            let mut s=c.prepare_cached("SELECT DISTINCT v FROM entries WHERE k='J' AND day=? AND word=? AND ltrim(no,'0')=? LIMIT 2")?;
            let keys = s
                .query_map(params![date, &m[4], m[5].trim_start_matches('0')], |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if keys.len() == 1 {
                old.entry(keys[0].clone())
                    .or_default()
                    .push((i, m[6].trim().into()))
            } else {
                out.push(pending(i))
            }
        } else if x.memo.starts_with(['[', '【'])
            && ["冲销", "红冲", "冲回"].iter().any(|w| x.memo.contains(w))
        {
            out.push(pending(i))
        } else {
            fresh.push(i)
        }
    }
    let left = || ms.saturating_sub(started.elapsed().as_millis() as u64);
    for (key, refs) in old {
        let source = crate::closing::voucher(c, &key)?;
        let mut map = vec![];
        for x in &source {
            let found = refs
                .iter()
                .filter(|(i, m)| {
                    let y = &r[*i];
                    x.memo.trim() == m
                        && x.name == y.name
                        && !x.code.is_empty()
                        && x.code == y.code
                        && x.net() == -y.net()
                        && !conflict(x, y)
                })
                .collect::<Vec<_>>();
            if found.len() == 1 {
                map.push(found[0].0)
            }
        }
        if map.len() != source.len()
            || map.iter().collect::<BTreeSet<_>>().len() != refs.len()
            || map.len() != refs.len()
        {
            out.extend(refs.iter().map(|v| pending(v.0)));
            continue;
        }
        for e in split(&source, left()) {
            out.push(Edge {
                i: map[e.i],
                j: map[e.j],
                a: -e.a,
                b: -e.b,
                why: if e.why.contains("待核") {
                    "原凭证分配待核"
                } else {
                    "原凭证冲销"
                },
            })
        }
    }
    for e in split(
        &fresh.iter().map(|&i| r[i].clone()).collect::<Vec<_>>(),
        left(),
    ) {
        out.push(Edge {
            i: fresh[e.i],
            j: fresh[e.j],
            ..e
        })
    }
    Ok(out)
}
pub fn store(c: &Connection, v: &str, r: &[Line], pairs: &[Edge], manual: bool) -> Result<()> {
    // 同期更新会整批替换分录，自增行号可识别后台计算时读取的旧凭证。
    let first = r.first().context("原凭证已不存在")?;
    ensure!(
        c.prepare_cached("SELECT EXISTS(SELECT 1 FROM entries WHERE id=? AND k='J' AND v=?)")?
            .query_row(params![first.id, v], |row| row.get::<_, bool>(0))?,
        "原凭证已更新，请重新拆分"
    );
    if !manual
        && c.prepare_cached("SELECT EXISTS(SELECT 1 FROM allocation WHERE v=? AND manual=1)")?
            .query_row([v], |row| row.get::<_, bool>(0))?
    {
        return Ok(());
    }
    let mut check = vec![0i128; r.len()];
    for e in pairs {
        check[e.i] += e.a as i128;
        check[e.j] += e.b as i128
    }
    ensure!(
        r.iter()
            .zip(check)
            .all(|(x, n)| !x.valid() && !manual || x.net() as i128 == n),
        "拆分未还原原行金额"
    );
    c.prepare_cached("DELETE FROM allocation WHERE v=?")?
        .execute([v])?;
    let mut ins = c.prepare_cached("INSERT INTO allocation VALUES(?,?,?,?,?,?,?)")?;
    for e in pairs {
        ins.execute(params![v, r[e.i].id, r[e.j].id, e.a, e.b, e.why, manual])?;
    }
    Ok(())
}
pub fn manual(c: &mut Connection, a: &Value) -> Result<Value> {
    let v = a["key"].as_str().context("凭证缺失")?;
    let r = lines(c, v)?;
    let mut pairs = vec![];
    for item in a["pairs"].as_array().context("请指定分配明细")? {
        let idx = |k: usize| {
            r.iter()
                .position(|x| Some(x.id) == item[k].as_i64())
                .context("原行不存在")
        };
        let i = idx(0)?;
        let j = idx(1)?;
        let n = amount(item[2].as_str().unwrap_or(""))?.context("金额必填")?;
        ensure!(
            n > 0 && r[i].valid() && r[j].valid() && r[i].net().signum() != r[j].net().signum(),
            "请选择相反方向并填写正数"
        );
        pairs.push(Edge {
            i,
            j,
            a: r[i].net().signum() * n,
            b: r[j].net().signum() * n,
            why: "人工拆分",
        })
    }
    let tx = c.transaction()?;
    store(&tx, v, &r, &pairs, true)?;
    tx.commit()?;
    Ok(json!(true))
}
fn pair_sql(a: &Value) -> (String, String, String) {
    let from = a["from"].as_i64().unwrap_or(0);
    let to = a["to"].as_i64().unwrap_or(0);
    let end = if to % 100 == 12 { to + 87 } else { to };
    let tags = a["tags"] == true;
    let source = if tags {
        "SELECT e.id i,e.id j,coalesce(e.dr,0)-coalesce(e.cr,0) n,z.why,z.amt FROM entries e JOIN closing z ON z.id=e.id"
    } else {
        "SELECT i,j,a n,why,0 amt FROM allocation UNION ALL SELECT j,i,b,why,0 FROM allocation WHERE i!=j"
    };
    let mut sql=format!("FROM ({source}) x JOIN entries e ON e.id=i JOIN entries f ON f.id=j WHERE e.p BETWEEN {from} AND {end}");
    for (k, expr) in [
        ("code", "e.code||e.name"),
        ("other", "f.code||f.name"),
        ("aux", "e.dims||e.extra"),
    ] {
        if let Some(q) = a[k].as_str().filter(|s| !s.is_empty()) {
            sql.push_str(" AND ");
            if k == "aux" {
                sql.push_str(&format!(
                    "instr({},{})>0",
                    crate::importer::dims::sql_text(expr),
                    quote(q)
                ));
            } else {
                let alias = if k == "code" { "e" } else { "f" };
                sql.push_str(&db::query::account_search(alias, expr, q));
            }
        }
    }
    if let Some(code) = a["peerCode"].as_str() {
        sql.push_str(&format!(
            " AND CASE WHEN i=j THEN '' ELSE f.code END={}",
            quote(code)
        ));
    }
    if let Some(code) = a["accountCode"].as_str() {
        sql.push_str(&format!(" AND e.code={}", quote(code)));
    }
    if a["pending"] == true {
        sql.push_str(" AND why LIKE '%待核%'")
    }
    let dr = "CASE WHEN i=j AND e.cr!=0 THEN ifnull(e.dr,0) WHEN e.dr!=0 THEN n ELSE 0 END";
    let cr = "CASE WHEN i=j AND e.dr!=0 THEN ifnull(e.cr,0) WHEN e.cr!=0 THEN -n ELSE 0 END";
    (sql, dr.into(), cr.into())
}
pub fn export_table(c: &Connection, a: &Value) -> Result<db::query::Table> {
    let (sql, dr, cr) = pair_sql(a);
    let extra = if a["tags"] == true { "" } else { ",f.line" };
    let mut t=db::query::Table::small("原始期间|凭证|原行ID|来源行|编码|科目|摘要|辅助|对方科目|对方ID|借方金额|贷方金额|结转净额|依据");
    if !extra.is_empty() {
        t.cols.push("对方来源行".into())
    }
    c.execute_batch(&format!("CREATE TEMP TABLE export_pairs AS SELECT e.rawp,e.word||'-'||e.no,e.id,e.line,e.code,e.name,e.memo,e.dims,CASE WHEN i=j THEN '' ELSE f.name END,CASE WHEN i=j THEN NULL ELSE f.id END,{dr},{cr},amt,why{extra} {sql} ORDER BY e.id,f.id"))?;
    t.pairs = Some(c.query_row("SELECT count(*) FROM export_pairs", [], |r| r.get(0))?);
    Ok(t)
}
pub fn list(c: &Connection, a: &Value) -> Result<Value> {
    let (sql, dr, cr) = pair_sql(a);
    let sum = sets(c, &format!("SELECT count(*),sum({dr}),sum({cr}) {sql}"))?;
    let offset = a["offset"].as_u64().unwrap_or(0);
    let mut rows=sets(c,&format!("SELECT e.rawp,e.word||'-'||e.no,e.id,e.line,e.code,e.name,e.memo,e.dims,CASE WHEN i=j THEN '' ELSE f.name END,CASE WHEN i=j THEN NULL ELSE f.id END,{dr},{cr},amt,why,e.v,f.line,CASE WHEN i=j THEN '' ELSE f.code END {sql} ORDER BY e.id,f.id LIMIT 500 OFFSET {offset}"))?;
    for row in &mut rows {
        row[7] = crate::importer::dims::decode(&row[7]).into_owned();
        for k in 10..13 {
            row[k] = money(row[k].parse()?)
        }
    }
    let rows = if a["structured"] == true {
        Value::Array(
            rows.into_iter()
                .map(|r| json!({"code":r[4],"peerCode":r[16],"cells":r}))
                .collect(),
        )
    } else {
        json!(rows)
    };
    Ok(
        json!({"rows":rows,"peerCodeIndex":16,"total":sum[0][0],"debit":money(sum[0][1].parse().unwrap_or(0)),"credit":money(sum[0][2].parse().unwrap_or(0)),"auto":db::setting(c,"自动拆分")?=="1"}),
    )
}

pub fn groups(c: &Connection, a: &Value) -> Result<Value> {
    let (sql, dr, cr) = pair_sql(a);
    let mut groups = Vec::new();
    let query=format!("SELECT e.code,max(e.name),CASE WHEN i=j THEN '' ELSE f.code END peerCode,
        max(CASE WHEN i=j THEN '' ELSE f.name END),count(*),sum({dr}),sum({cr}),
        count(DISTINCT e.v),group_concat(DISTINCT CASE
            WHEN i=j OR why LIKE '%待核%' OR why LIKE '%未决%' THEN '尚未确定'
            WHEN why LIKE '%人工%' THEN '人工确认'
            WHEN why LIKE '%直接%' OR why LIKE '%一借一贷%' OR why LIKE '%一对一%' OR why LIKE '%两行%' THEN '直接对应'
            ELSE '按规则分配' END)
        {sql} GROUP BY e.code,peerCode ORDER BY e.code,peerCode");
    for r in sets(c, &query)? {
        groups.push(json!({"code":r[0],"name":r[1],"peerCode":r[2],"peer":r[3],
            "count":r[4].parse::<u64>()?,"debit":money(r[5].parse()?),"credit":money(r[6].parse()?),
            "voucherCount":r[7].parse::<u64>()?,"types":r[8].split(',').collect::<Vec<_>>() }));
    }
    Ok(json!({"groups":groups}))
}
