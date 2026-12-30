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
    pub fn start(&self, path: PathBuf, v: String, app: Option<tauri::AppHandle>) {
        let ms = SPLIT_MS;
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
                let mut c = Connection::open(&path)?;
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
                        let reversal = if r.iter().any(|x| hint(&x.memo)) {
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
                if let Some(app) = app.filter(|_| this.token.load(SeqCst) == id) {
                    use tauri::Emitter;
                    let _ = app.emit("ledger-split-done", path.to_string_lossy().as_ref());
                }
                Ok(())
            };
            if let Err(e) = work() {
                update(format!("拆分停止 {e}"))
            }
        });
    }
}
fn hint(s: &str) -> bool {
    s.trim_start()
        .strip_prefix(['[', '【', '［'])
        .is_some_and(|v| {
            ["冲销", "冲回", "红冲"]
                .iter()
                .any(|w| v.trim_start().starts_with(w))
        })
}

fn day(s: &str) -> Option<chrono::NaiveDate> {
    let s = judge::normalized(s).replace(['.', '/', '年', '月'], "-");
    chrono::NaiveDate::parse_from_str(s.trim_end_matches('日'), "%Y-%m-%d").ok()
}
fn number(word: &str, no: &str) -> Option<(String, String)> {
    static NO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:([^\s-]+)-)?([0-9]+)(?:\.0+)?$").unwrap());
    let no = judge::normalized(no);
    let m = NO.captures(&no)?;
    let mut word = judge::normalized(word).into_owned();
    if let Some(prefix) = m.get(1) {
        if !word.is_empty() && word != prefix.as_str() {
            return None;
        }
        word = prefix.as_str().into()
    }
    (!word.is_empty()).then(|| (word, m[2].trim_start_matches('0').into()))
}
type Reference = (chrono::NaiveDate, (String, String));
fn reference(s: &str) -> Option<(Reference, String)> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[\[【]\s*(?:冲销|冲回|红冲)\s*([0-9]{4}(?:[./-][0-9]{1,2}[./-][0-9]{1,2}|年[0-9]{1,2}月[0-9]{1,2}日))\s*([^\s\-\]】]+)\s*-\s*([0-9]+(?:\.0+)?)号凭证[\]】](.+)$").unwrap()
    });
    let norm = judge::normalized(s);
    let m = RE.captures(&norm)?;
    let text = m[4].trim();
    if text.is_empty() {
        return None;
    }
    Some(((day(&m[1])?, number(&m[2], &m[3])?), text.to_owned()))
}
fn account_code(s: &str) -> String {
    let code = judge::normalized(s);
    if let Some((a, b)) = code.split_once('.') {
        if !b.is_empty() && b.bytes().all(|c| c == b'0') && a.bytes().all(|c| c.is_ascii_digit()) {
            return a.into();
        }
    }
    code.into_owned()
}

pub fn reverse(c: &Connection, r: &[Line], ms: u64) -> Result<Vec<Edge>> {
    use chrono::Datelike;
    if !r.iter().any(|x| hint(&x.memo)) || r.iter().any(|x| equity(&x.name)) {
        return Ok(split(r, ms));
    }
    let start = Instant::now();
    let left = || ms.saturating_sub(start.elapsed().as_millis() as u64);
    let (refs, fresh): (Vec<_>, Vec<_>) = (0..r.len()).partition(|&i| hint(&r[i].memo));
    // 同张凭证的所有引用均须可核实。未核实的冲销不得与新业务互相抵销。
    let verify = || -> Result<Vec<Edge>> {
        let current = day(&r[0].day).context("日期不完整")?;
        ensure!(
            r.iter().all(|x| day(&x.day) == Some(current) && x.valid())
                && r.iter().map(|x| x.net() as i128).sum::<i128>() == 0,
            "原行不完整"
        );
        let mut groups = BTreeMap::<Reference, Vec<(usize, String)>>::new();
        for &i in &refs {
            let (key, memo) = reference(&r[i].memo).context("引用不完整")?;
            ensure!(
                key.0.year() == current.year() && key.0 < current,
                "日期不符"
            );
            groups.entry(key).or_default().push((i, memo));
        }
        let mut originals = BTreeMap::<Reference, BTreeSet<String>>::new();
        let mut q = c.prepare_cached(
            "SELECT DISTINCT v,day,word,no FROM entries WHERE k='J' AND substr(day,1,4)=?",
        )?;
        let mut rows = q.query([current.year().to_string()])?;
        while let Some(row) = rows.next()? {
            ensure!(left() > 0, "搜索超时");
            let Some(date) = day(row.get_ref(1)?.as_str()?) else {
                continue;
            };
            if !groups.keys().any(|k| k.0 == date) {
                continue;
            }
            if let Some(no) = number(row.get_ref(2)?.as_str()?, row.get_ref(3)?.as_str()?) {
                originals.entry((date, no)).or_default().insert(row.get(0)?);
            }
        }
        let mut other=c.prepare_cached("SELECT id,memo,code,ifnull(dr,0)-ifnull(cr,0) FROM entries WHERE k='J' AND (instr(memo,'冲销') OR instr(memo,'冲回') OR instr(memo,'红冲'))")?;
        let mut rows = other.query([])?;
        while let Some(row) = rows.next()? {
            ensure!(left() > 0, "搜索超时");
            let id: i64 = row.get(0)?;
            if r.iter().any(|x| x.id == id) {
                continue;
            }
            if let Some((key, text)) = reference(row.get_ref(1)?.as_str()?) {
                if let Some(items) = groups.get(&key) {
                    let code = account_code(row.get_ref(2)?.as_str()?);
                    let n: i64 = row.get(3)?;
                    ensure!(
                        !items.iter().any(|(i, s)| s == &text
                            && r[*i].net() == n
                            && account_code(&r[*i].code) == code),
                        "重复冲销"
                    );
                }
            }
        }
        let mut out = vec![];
        for (key, items) in groups {
            let keys = originals.get(&key).context("缺少原凭证")?;
            ensure!(keys.len() == 1, "原凭证不唯一");
            let source = crate::closing::voucher(c, keys.first().unwrap())?;
            ensure!(
                source
                    .iter()
                    .all(|x| x.valid() && day(&x.day) == Some(key.0))
                    && source.iter().map(|x| x.net() as i128).sum::<i128>() == 0,
                "原凭证异常"
            );
            let mut map = BTreeMap::new();
            for (i, memo) in &items {
                let y = &r[*i];
                let code = account_code(&y.code);
                let mut found = source.iter().enumerate().filter(|(_, x)| {
                    !hint(&x.memo)
                        && x.net().checked_neg() == Some(y.net())
                        && !conflict(x, y)
                        && judge::normalized(&x.name) == judge::normalized(&y.name)
                        && account_code(&x.code) == code
                        && judge::normalized(&x.memo) == memo.as_str()
                });
                let (j, _) = found.next().context("无对应原行")?;
                ensure!(
                    found.next().is_none() && map.insert(j, *i).is_none(),
                    "对应不唯一"
                );
            }
            ensure!(
                items.iter().map(|(i, _)| r[*i].net() as i128).sum::<i128>() == 0,
                "冲销不平"
            );
            for e in split(&source, left()) {
                if !map.contains_key(&e.i) && !map.contains_key(&e.j) {
                    continue;
                }
                ensure!(
                    !e.why.contains("待核") && map.contains_key(&e.i) && map.contains_key(&e.j),
                    "原分配无法还原"
                );
                out.push(Edge {
                    i: map[&e.i],
                    j: map[&e.j],
                    a: -e.a,
                    b: -e.b,
                    why: "原凭证冲销",
                });
            }
        }
        Ok(out)
    };
    let mut out = match verify() {
        Ok(edges) => edges,
        Err(err) if err.is::<rusqlite::Error>() => return Err(err),
        Err(_) => refs
            .iter()
            .map(|&i| Edge {
                i,
                j: i,
                a: r[i].net(),
                b: 0,
                why: if left() == 0 {
                    "搜索超时待核"
                } else {
                    "原凭证引用待核"
                },
            })
            .collect(),
    };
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
        r.iter().zip(check).all(|(x, n)| x.net() as i128 == n),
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
    for (key, field) in [("accountScope", "e.code"), ("peerScope", "f.code")] {
        if let Some(code) = a[key].as_str() {
            if key == "peerScope" {
                if code.is_empty() {
                    sql.push_str(" AND i=j");
                    continue;
                }
                sql.push_str(" AND i!=j");
            }
            let code = quote(code);
            sql.push_str(&format!(
                " AND ({field}={code} OR ({field}>{code} AND {field}<{code}||char(1114111)
                 AND is_child_code({code},{field})))"
            ));
        }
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

const PAIR_TYPE: &str = "CASE
            WHEN i=j OR why LIKE '%待核%' OR why LIKE '%未决%' THEN '尚未确定'
            WHEN why LIKE '%人工%' THEN '人工确认'
            WHEN why LIKE '%直接%' OR why LIKE '%一借一贷%' OR why LIKE '%一对一%' OR why LIKE '%两行%' THEN '直接对应'
            ELSE '按规则分配' END";

#[derive(Default)]
struct PeerTotal {
    name: String,
    debit: i64,
    credit: i64,
    count: usize,
    vouchers: usize,
    last_voucher: Option<String>,
    types: BTreeSet<String>,
}

fn root_label(name: &str) -> &str {
    clean(name)
        .split(['/', '—', '-', '_', '\\'])
        .next()
        .map(str::trim)
        .unwrap_or("")
}

fn account_direction(c: &Connection, account: &str, account_name: &str) -> Result<&'static str> {
    use db::balance::ancestors;
    use rusqlite::OptionalExtension;

    let root_code = ancestors(account).next().unwrap_or(account);
    let root_name_db: Option<String> = c
        .prepare_cached(
            "SELECT name FROM entries WHERE k IN ('B','J') AND code=? AND name<>''
             AND (k='J' OR cover IS NOT -1) ORDER BY p DESC,k LIMIT 1",
        )?
        .query_row([root_code], |r| r.get(0))
        .optional()?;
    let top_name_db: Option<String> = c
        .prepare_cached(
            "SELECT top_name FROM entries WHERE code=? AND coalesce(top_name,'')<>''
             ORDER BY p DESC LIMIT 1",
        )?
        .query_row([account], |r| r.get(0))
        .optional()?;
    let full = if !account_name.is_empty() {
        account_name
    } else {
        root_name_db.as_deref().unwrap_or("")
    };
    let rname = root_name_db
        .as_deref()
        .or(top_name_db.as_deref())
        .map(root_label)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| root_label(full));

    if matches!(
        rname,
        "本年利润"
            | "本年收益"
            | "以前年度损益调整"
            | "以前年度净资产调整"
            | "待处理财产损溢"
            | "固定资产清理"
            | "材料成本差异"
            | "公允价值变动损益"
            | "资产处置损益"
            | "汇兑损益"
            | "清算资金往来"
            | "货币兑换"
            | "衍生工具"
            | "套期工具"
            | "被套期项目"
    ) || root_code.starts_with('3')
    {
        return Ok("");
    }
    if matches!(rname, "库存股" | "未确认融资费用") {
        return Ok("借");
    }
    if crate::reports::allowance(full)
        || crate::reports::allowance(rname)
        || [
            "累计折旧",
            "累计摊销",
            "跌价准备",
            "减值准备",
            "坏账准备",
            "坏帐准备",
            "贷款损失准备",
            "商品进销差价",
            "未实现融资收益",
        ]
        .iter()
        .any(|k| rname.contains(k) || full.contains(k))
    {
        return Ok("贷");
    }
    if ["收入", "收益"].iter().any(|k| rname.ends_with(k)) {
        return Ok("贷");
    }
    if ["成本", "费用", "支出", "税金及附加", "损失"]
        .iter()
        .any(|k| rname.ends_with(k))
    {
        return Ok("借");
    }
    if [
        "应付",
        "应交",
        "预收",
        "短期借款",
        "长期借款",
        "合同负债",
        "预计负债",
        "租赁负债",
        "实收资本",
        "股本",
        "资本公积",
        "盈余公积",
        "未分配利润",
        "利润分配",
        "专项储备",
        "一般风险准备",
    ]
    .iter()
    .any(|k| rname.starts_with(k))
        || ["负债", "权益", "净资产", "基金"]
            .iter()
            .any(|k| rname.ends_with(k))
    {
        return Ok("贷");
    }
    if [
        "库存现金",
        "现金",
        "银行存款",
        "其他货币资金",
        "应收",
        "预付",
        "存货",
        "原材料",
        "库存商品",
        "发出商品",
        "周转材料",
        "固定资产",
        "在建工程",
        "无形资产",
        "使用权资产",
        "长期待摊费用",
        "合同资产",
        "投资性房地产",
        "长期股权投资",
        "交易性金融资产",
        "债权投资",
        "其他权益工具投资",
        "商誉",
        "工程物资",
        "生产性生物资产",
    ]
    .iter()
    .any(|k| rname.starts_with(k))
        || rname.ends_with("资产")
    {
        return Ok("借");
    }
    match root_code.as_bytes().first() {
        Some(b'1' | b'5') => return Ok("借"),
        Some(b'2' | b'4') => return Ok("贷"),
        _ => {}
    }
    let bal: Option<i64> = c
        .prepare_cached(
            "SELECT coalesce(closing,opening) FROM entries
             WHERE k='B' AND code=? AND cover IS NOT -1 AND coalesce(closing,opening,0)<>0
             ORDER BY p DESC LIMIT 1",
        )?
        .query_row([account], |r| r.get(0))
        .optional()?;
    Ok(match bal {
        Some(v) if v > 0 => "借",
        Some(v) if v < 0 => "贷",
        _ => "",
    })
}

fn peer_tree(c: &Connection, account: &str, sql: &str, dr: &str, cr: &str) -> Result<Value> {
    use db::balance::{ancestors, parents};
    use rusqlite::OptionalExtension;

    let mut names = c.prepare(
        "SELECT name FROM entries WHERE k IN ('B','J') AND code=? AND name<>''
         AND (k='J' OR cover IS NOT -1) ORDER BY p DESC,k LIMIT 1",
    )?;
    let mut name = |code: &str| names.query_row([code], |r| r.get::<_, String>(0)).optional();
    let mut stmt = c.prepare(&format!(
        "SELECT e.v,CASE WHEN i=j THEN '' ELSE f.code END,{dr},{cr},{PAIR_TYPE},
         coalesce(f.name,''),coalesce(f.top_code,''),coalesce(f.top_name,'') {sql} ORDER BY e.v"
    ))?;
    let mut rows = stmt.query([])?;
    let mut totals = BTreeMap::<String, PeerTotal>::new();
    let mut paths = BTreeMap::<String, Vec<String>>::new();
    while let Some(r) = rows.next()? {
        let peer = r.get_ref(1)?.as_str()?;
        let top = r.get_ref(6)?.as_str()?;
        if !paths.contains_key(peer) {
            let label = r.get_ref(5)?.as_str()?;
            let mut path = Vec::new();
            let mut parts = clean(label).split(['/', '—', '-', '_', '\\']);
            for parent in ancestors(peer) {
                let part = parts.next().unwrap_or("");
                if !totals.contains_key(parent) {
                    let known = name(parent)?;
                    // 奇数位数字编码只采信已有上级，避免把相似编码误作下级。
                    if known.is_none()
                        && parent != top
                        && peer.len() % 2 == 1
                        && !peer.contains(['.', '-'])
                    {
                        continue;
                    }
                    totals.entry(parent.into()).or_default().name = known.unwrap_or_default();
                }
                let group = totals.get_mut(parent).context("缺少对方上级科目")?;
                if group.name.is_empty() && part != label {
                    group.name = part.into();
                }
                path.push(parent.into());
            }
            totals.entry(peer.into()).or_default().name =
                if peer.is_empty() { String::new() } else { label.into() };
            path.push(peer.into());
            paths.insert(peer.into(), path);
        }
        let voucher = r.get_ref(0)?.as_str_or_null()?;
        let debit = r.get(2)?;
        let credit = r.get(3)?;
        let kind = r.get_ref(4)?.as_str()?;
        for code in &paths[peer] {
            let total = totals.get_mut(code).context("缺少对方科目")?;
            if total.name.is_empty() && !code.is_empty() && code == top {
                total.name = r.get(7)?;
            }
            total.count += 1;
            total.debit = total.debit.checked_add(debit).context("借方合计超限")?;
            total.credit = total.credit.checked_add(credit).context("贷方合计超限")?;
            // 按凭证排序后，每个节点只需保留上一张凭证，跨子户也只计一次。
            if voucher.is_some() && total.last_voucher.as_deref() != voucher {
                total.vouchers += 1;
                total.last_voucher = voucher.map(str::to_owned);
            }
            if !total.types.contains(kind) {
                total.types.insert(kind.into());
            }
        }
    }
    let branches = parents(totals.keys().map(String::as_str));
    let account_name = name(account)?.unwrap_or_default();
    let mut groups = Vec::new();
    for (peer, t) in &totals {
        let chain: Vec<_> = ancestors(peer).filter(|p| totals.contains_key(*p)).collect();
        let label = if t.name.is_empty() { peer } else { &t.name };
        groups.push(json!({"code":account,"name":account_name,"peerCode":peer,"peer":label,
            "parents":chain,"level":chain.len()+1,"hasChildren":branches.contains(peer.as_str()),
            "count":t.count,"debit":money(t.debit),"credit":money(t.credit),
            "voucherCount":t.vouchers,"types":t.types}));
    }
    let direction = account_direction(c, account, &account_name)?;
    Ok(json!({"groups":groups,"accountDirection":direction}))
}

pub fn groups(c: &Connection, a: &Value) -> Result<Value> {
    let (sql, dr, cr) = pair_sql(a);
    if let Some(account) = a["accountScope"].as_str() {
        return peer_tree(c, account, &sql, &dr, &cr);
    }
    let mut groups = Vec::new();
    let query=format!("SELECT e.code,max(e.name),CASE WHEN i=j THEN '' ELSE f.code END peerCode,
        max(CASE WHEN i=j THEN '' ELSE f.name END),count(*),sum({dr}),sum({cr}),
        count(DISTINCT e.v),group_concat(DISTINCT {PAIR_TYPE})
        {sql} GROUP BY e.code,peerCode ORDER BY e.code,peerCode");
    for r in sets(c, &query)? {
        groups.push(json!({"code":r[0],"name":r[1],"peerCode":r[2],"peer":r[3],
            "count":r[4].parse::<u64>()?,"debit":money(r[5].parse()?),"credit":money(r[6].parse()?),
            "voucherCount":r[7].parse::<u64>()?,"types":r[8].split(',').collect::<Vec<_>>() }));
    }
    Ok(json!({"groups":groups}))
}
