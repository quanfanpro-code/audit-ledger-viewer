use crate::{
    counterpart::{lines, Line, RULES},
    db::audit::sets,
    importer::parse::amount,
};
use anyhow::{ensure, Context, Result};
use regex::Regex;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::LazyLock,
    time::{Duration, Instant},
};

pub fn clean(name: &str) -> &str {
    static PREFIX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\d+(?:[.-]\d+)*[\s.、:：_／/\\—－-]*").unwrap());
    let n = PREFIX.replace(name.trim(), "");
    let s = &name.trim()[name.trim().len() - n.len()..];
    if let Some(rest) = s.strip_prefix("利润分配") {
        if rest.trim_matches([
            ' ', '/', '—', '-', '_', '（', '）', '(', ')', '.', '：', ':', '－', '\\', '、',
        ]) == "未分配利润"
        {
            return "未分配利润";
        }
    }
    s
}
pub fn root(s: &str) -> &str {
    clean(s)
        .split(['—', '/', '-', '_', '\\', '（', '('])
        .next()
        .unwrap_or("")
        .trim()
}
pub fn equity(s: &str) -> bool {
    // 企业利润分配仍排除应付股利等其他明细。
    matches!(clean(s), "利润分配" | "未分配利润")
        || matches!(
            root(s),
            "本年利润" | "本年收益" | "收益分配" | "未分配收益" | "限定性净资产" | "非限定性净资产"
        )
}
fn enterprise_income(n: &str) -> bool {
    static EXTRA: LazyLock<BTreeSet<&'static str>> = LazyLock::new(|| {
        crate::reports::VERSIONS
            .as_object()
            .unwrap()
            .values()
            .filter(|t| !matches!(t[2].as_str(), Some("农集" | "民非")))
            .flat_map(|t| t[6].as_str().unwrap().split_whitespace())
            .collect()
    });
    n != "以前年度损益调整"
        && (RULES.income.contains(n)
            || EXTRA.contains(n)
            || crate::reports::profit_rule(n).is_some())
}
pub fn income(s: &str) -> bool {
    let n = root(s);
    enterprise_income(n)||"经营收入 发包及上交收入 补助收入 其他收入 经营支出 公益支出 其他支出 捐赠收入 会费收入 提供服务收入 政府补助收入 商品销售收入 业务活动成本 筹资费用 其他费用".split_whitespace().any(|x|x==n)
}
fn compatible(a: &str, b: &str) -> bool {
    let n = root(b);
    match root(a) {
        "本年收益" | "收益分配" | "未分配收益" => crate::reports::VERSIONS
            ["农村集体经济组织"][6]
            .as_str()
            .unwrap()
            .split_whitespace()
            .any(|x| x == n),
        "限定性净资产" | "非限定性净资产" => {
            crate::reports::VERSIONS["民非·2026新制度"][6]
                .as_str()
                .unwrap()
                .split_whitespace()
                .any(|x| x == n)
                && (!b.contains("限定性")
                    || (root(a) == "非限定性净资产") == b.contains("非限定性"))
        }
        _ => enterprise_income(n),
    }
}
// 同一组必须两侧各自配平。先试原栏，再试损益性质和经济方向。
pub(crate) fn sides(
    r: &[Line],
    es: &[usize],
    ps: &[usize],
) -> Option<Vec<(Vec<usize>, Vec<usize>)>> {
    if es.len() < 2 || ps.is_empty() {
        return None;
    }
    let modes = if es.iter().all(|&i| root(&r[i].name) == "本年利润") {
        3
    } else {
        1
    };
    for mode in 0..modes {
        let mut groups = vec![(vec![], vec![]), (vec![], vec![])];
        for &i in es {
            let debit = if mode == 2 {
                r[i].net() > 0
            } else {
                r[i].dr != 0
            };
            groups[debit as usize].0.push(i);
        }
        for &i in ps {
            let x = &r[i];
            let debit = match mode {
                0 => x.dr != 0,
                1 => crate::reports::profit_rule(&x.name).map_or_else(
                    || {
                        ["收入", "收益", "损益"]
                            .iter()
                            .any(|s| root(&x.name).ends_with(s))
                    },
                    |rule| rule.side < 0,
                ),
                _ => x.net() > 0,
            };
            groups[(!debit) as usize].1.push(i);
        }
        groups.retain(|(e, d)| !e.is_empty() || !d.is_empty());
        if groups.iter().all(|(e, d)| {
            !e.is_empty()
                && !d.is_empty()
                && e.iter().all(|&i| clean(&r[i].name) == clean(&r[e[0]].name))
                && d.iter().all(|&i| compatible(&r[e[0]].name, &r[i].name))
                && e.iter()
                    .chain(d)
                    .map(|&i| i128::from(r[i].net()))
                    .sum::<i128>()
                    == 0
        }) {
            return Some(groups);
        }
    }
    None
}

pub fn detect(r: &[Line], ms: u64) -> Vec<(i64, &'static str)> {
    let until = Instant::now()
        .checked_add(Duration::from_millis(ms))
        .unwrap_or_else(Instant::now);
    let mut out = vec![(0, "普通业务"); r.len()];
    let mut eq = vec![];
    let mut pl = vec![];
    for (i, x) in r.iter().enumerate() {
        if equity(&x.name) {
            eq.push(i);
            out[i] = (0, "权益变动待核")
        } else if income(&x.name) {
            pl.push(i);
            out[i] = (0, "损益待核")
        }
    }
    if eq.is_empty() {
        return vec![(0, "普通业务"); r.len()];
    }
    let mut groups = vec![];
    let mut seen = BTreeSet::new();
    for &i in &eq {
        if Instant::now() >= until {
            break;
        }
        if !r[i].memo.is_empty() && seen.insert(&r[i].memo) {
            groups.push(Some(&r[i].memo))
        }
    }
    // 同张凭证可先结转损益，再将剩余两条权益行作年度转账。
    groups.extend([None, None]);
    for memo in groups {
        if Instant::now() >= until {
            break;
        }
        let free = |i: &&usize| {
            out[**i].1.contains("待核") && memo.is_none_or(|m| m == &r[**i].memo) && r[**i].valid()
        };
        let es: Vec<_> = eq.iter().filter(free).copied().collect();
        let mut ps: Vec<_> = pl.iter().filter(free).copied().collect();
        if es.is_empty() {
            continue;
        }
        let sum = |v: &[usize]| v.iter().map(|&i| r[i].net() as i128).sum::<i128>();
        if es.len() == 2 && sum(&es) == 0 && ps.is_empty() {
            let pair = es.iter().map(|&i| root(&r[i].name)).collect::<Vec<_>>();
            let why = if pair.contains(&"非限定性净资产") && pair.contains(&"限定性净资产")
            {
                "净资产转换"
            } else if pair.contains(&"本年利润")
                && pair.iter().any(|n| matches!(*n, "利润分配" | "未分配利润"))
                || pair.contains(&"本年收益")
                    && pair.iter().any(|n| matches!(*n, "收益分配" | "未分配收益"))
            {
                "年度权益转账"
            } else {
                continue;
            };
            for i in es {
                out[i] = (0, why)
            }
            continue;
        }
        // 先锁定能独立配平的权益与损益，不能用费用互抵推断整组结转。
        let mut unrelated = BTreeSet::new();
        for x in r
            .iter()
            .filter(|x| !equity(&x.name) && !income(&x.name) && x.valid())
        {
            if Instant::now() >= until {
                break;
            }
            let hits = ps
                .iter()
                .filter(|&&i| {
                    r[i].net() == -x.net()
                        && (r[i].memo == x.memo || r[i].memo.is_empty() || x.memo.is_empty())
                })
                .copied()
                .collect::<Vec<_>>();
            if hits.len() == 1 {
                unrelated.insert(hits[0]);
            } else if x.cr > 0 && matches!(root(&x.name), "银行存款" | "库存现金") {
                let expenses = hits
                    .into_iter()
                    .filter(|&i| r[i].dr > 0 && root(&r[i].name).ends_with("费用"))
                    .collect::<Vec<_>>();
                if expenses.len() == 1 {
                    unrelated.insert(expenses[0]);
                }
            }
        }
        ps.retain(|i| !unrelated.contains(i));
        if sides(r, &es, &ps).is_some() {
            for &i in es.iter().chain(&ps) {
                out[i] = (r[i].net(), "双向损益结转核对")
            }
            continue;
        }
        for &i in &es {
            if Instant::now() >= until {
                break;
            }
            let hits: Vec<_> = ps
                .iter()
                .copied()
                .filter(|&j| {
                    out[j].0 == 0
                        && compatible(&r[i].name, &r[j].name)
                        && r[j].net().checked_neg() == Some(r[i].net())
                })
                .take(2)
                .collect();
            if hits.len() == 1 {
                let j = hits[0];
                out[i] = (r[i].net(), "权益与损益独立配平");
                out[j] = (r[j].net(), "权益与损益独立配平")
            }
        }
        let es: Vec<_> = es.into_iter().filter(|&i| out[i].0 == 0).collect();
        if es.is_empty() {
            continue;
        }
        let ps: Vec<_> = ps
            .into_iter()
            .filter(|&i| out[i].0 == 0 && es.iter().any(|&j| compatible(&r[j].name, &r[i].name)))
            .collect();
        if ps.is_empty()
            || sum(&es) + sum(&ps) != 0
            || es
                .iter()
                .any(|&j| !ps.iter().any(|&i| compatible(&r[j].name, &r[i].name)))
        {
            continue;
        }
        let mut seen = BTreeSet::new();
        let mut running = 0i128;
        seen.insert(0);
        let amounts = ps
            .iter()
            .map(|&i| r[i].net() as i128)
            .collect::<BTreeSet<_>>();
        if ps.iter().any(|&i| {
            let v = r[i].net() as i128;
            running += v;
            amounts.contains(&-v) || !seen.insert(running)
        }) {
            continue;
        }
        // 非相邻多行也可能独立配平。仅对借贷混合组检查，组合太多则保留待核。
        if amounts.iter().any(|&n| n > 0) && amounts.iter().any(|&n| n < 0) {
            let mut sums = BTreeSet::from([0i128]);
            if ps.iter().any(|&i| {
                let value = r[i].net() as i128;
                if sums.len() > 4096 || Instant::now() >= until || sums.contains(&-value) {
                    return true;
                }
                let next = sums.iter().map(|n| n + value).collect::<Vec<_>>();
                sums.extend(next);
                false
            }) {
                continue;
            }
        }
        if Instant::now() >= until {
            break;
        }
        for i in es.into_iter().chain(ps) {
            out[i] = (r[i].net(), "权益与损益组配平")
        }
    }
    if Instant::now() >= until {
        for v in &mut out {
            if v.1.contains("待核") {
                v.1 = "轻量识别超时待核"
            }
        }
    }
    out
}
pub const SCHEMA:&str="
CREATE TABLE IF NOT EXISTS closing(id INTEGER PRIMARY KEY,amt INTEGER,why TEXT,manual INTEGER DEFAULT 0);
CREATE TABLE IF NOT EXISTS allocation(v TEXT,i INTEGER,j INTEGER,a INTEGER,b INTEGER,why TEXT,manual INTEGER DEFAULT 0);
CREATE INDEX IF NOT EXISTS alloc_v ON allocation(v);
CREATE TABLE IF NOT EXISTS adjustments(yr INTEGER,version TEXT,point INTEGER,code TEXT,object TEXT,data TEXT,PRIMARY KEY(yr,version,point,code,object));
";
// 仅给计算副本补上科目层级。原凭证、人工记录的来源签名仍用原名。
fn qualify(
    c: &Connection,
    rows: &mut [Line],
    names: &crate::db::balance::AccountNames,
) -> Result<()> {
    for x in rows {
        if !equity(&x.name) {
            if let Some(full) = names
                .full(c, &x.code, &x.name)?
                .filter(|s| income(s) || equity(s))
            {
                x.name = full;
            }
        }
    }
    Ok(())
}
pub fn voucher(c: &Connection, v: &str) -> Result<Vec<Line>> {
    let mut rows = lines(c, v)?;
    if let Some(first) = rows
        .first()
        .filter(|_| !rows.iter().any(|x| equity(&x.name)))
    {
        // 后台拆分会遍历所有凭证，只给结转扫描选中的凭证查年度层级。
        if !c
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM closing WHERE id=?)")?
            .query_row([first.id], |r| r.get::<_, bool>(0))?
        {
            return Ok(rows);
        }
    }
    if !rows.is_empty() {
        let year: i64 = c.query_row("SELECT p/100 FROM entries WHERE id=?", [rows[0].id], |r| {
            r.get(0)
        })?;
        qualify(
            c,
            &mut rows,
            &crate::db::balance::AccountNames::load(c, year)?,
        )?;
    }
    Ok(rows)
}

const VERIFIED: &str = "期间损益结转核平";

// 只给整张由本年利润和损益构成的凭证走快速核验，混合业务仍由逐组识别隔离。
fn candidate(r: &[Line]) -> bool {
    if !r.iter().all(Line::valid) || r.iter().map(|x| i128::from(x.net())).sum::<i128>() != 0 {
        return false;
    }
    let (es, ps): (Vec<_>, Vec<_>) = (0..r.len()).partition(|&i| root(&r[i].name) == "本年利润");
    !ps.is_empty()
        && match es.len() {
            1 => ps.iter().all(|&i| compatible(&r[es[0]].name, &r[i].name)),
            2 => sides(r, &es, &ps).is_some(),
            _ => false,
        }
}

fn aux_key(ds: &str) -> String {
    crate::importer::dims::parts(ds)
        // 现金流附加信息不参与损益分户结清判断，原始分录仍完整保留。
        .filter(|v| {
            !matches!(
                v.split_once(':').map(|x| x.0),
                Some("主表项目" | "补充资料")
            )
        })
        .map(|v| {
            if let Some((key, _)) = v.split_once(' ') {
                if key
                    .split_once(':')
                    .is_some_and(|(_, id)| id.bytes().any(|c| c.is_ascii_digit()))
                {
                    return key;
                }
            }
            v
        })
        .collect::<Vec<_>>()
        .join("；")
}

// 按月一次归集。只有外围业务或独立期初能够证明结清，候选内部互抵不算证据。
fn settled(
    c: &Connection,
    candidates: &HashSet<i64>,
    codes: &HashSet<(i64, String)>,
) -> Result<HashSet<(i64, String)>> {
    let mut result = HashSet::new();
    if candidates.is_empty() {
        return Ok(result);
    }
    #[derive(Default)]
    struct Balance {
        net: i128,
        business: bool,
        summary: bool,
        invalid: bool,
        aux: HashMap<String, (i128, bool)>,
        closing_keys: HashSet<String>,
    }
    let mut totals = HashMap::<String, Balance>::new();
    let mut touched = HashSet::new();
    let mut period = 0;
    let mut stmt =
        c.prepare("SELECT p,code,id,dr,cr,dims FROM entries WHERE k='J' ORDER BY p,code")?;
    let mut rows = stmt.query([])?;
    let mut opening=c.prepare_cached("SELECT min(opening),max(opening) FROM entries WHERE k='B' AND code=?1 AND firstp=?2 AND cover>=0")?;
    loop {
        let row = rows.next()?;
        let p = match row {
            Some(x) => x.get::<_, i64>(0)?,
            None => 0,
        };
        if period != p {
            for code in touched.drain() {
                let b = totals.get_mut(&code).unwrap();
                // 明细结转只核本批涉及的分户，汇总结转才要求整科结清。
                let cleared = if b.summary {
                    b.net == 0
                } else {
                    b.closing_keys.iter().all(|k| b.aux[k] == (0, true))
                };
                if !b.invalid && b.business && cleared {
                    result.insert((period, code));
                }
                if b.summary && b.net == 0 {
                    *b = Balance::default();
                } else {
                    for k in b.closing_keys.drain() {
                        if b.aux[&k].0 == 0 {
                            b.aux.remove(&k);
                        }
                    }
                    b.business &= b.net != 0 || !b.aux.is_empty();
                }
            }
            if period / 100 != p / 100 {
                totals.clear();
            }
            period = p;
        }
        let Some(row) = row else { break };
        let key = (p / 100, row.get::<_, String>(1)?);
        if !codes.contains(&key) {
            continue;
        }
        let code = key.1;
        let b = totals.entry(code.clone()).or_default();
        if !b.business && b.net == 0 && b.aux.is_empty() {
            let (lo, hi): (Option<i64>, Option<i64>) =
                opening.query_row(params![code, p], |r| Ok((r.get(0)?, r.get(1)?)))?;
            b.invalid |= lo != hi;
            b.net = i128::from(lo.unwrap_or_default());
            b.summary = b.net != 0;
            b.business = b.summary;
        }
        let (d, t): (Option<i64>, Option<i64>) = (row.get(3)?, row.get(4)?);
        let n = i128::from(d.unwrap_or(0)) - i128::from(t.unwrap_or(0));
        b.invalid |= d.is_none() && t.is_none();
        let ds = row.get_ref(5)?.as_str().unwrap_or("");
        let key = aux_key(ds);
        let detail = b.aux.entry(key.clone()).or_default();
        detail.0 += n;
        if candidates.contains(&row.get::<_, i64>(2)?) {
            touched.insert(code);
            b.summary |= key.is_empty();
            b.closing_keys.insert(key);
        } else {
            b.business |= n != 0;
            detail.1 |= n != 0;
        }
        b.net += n;
    }
    Ok(result)
}

pub fn scan(c: &Connection, where_p: &str) -> Result<()> {
    // 余额表只列权益上级时也要找到账内明细。旧自动结果无论是否仍命中，都交给 detect 重判。
    let child = crate::db::balance::CHILD_SQL;
    let sql=format!("SELECT DISTINCT v,p FROM entries WHERE k='J' AND ({where_p}) AND (
        name LIKE '%本年利润%' OR name LIKE '%利润分配%' OR name LIKE '%未分配利润%'
        OR name LIKE '%限定性净资产%' OR name LIKE '%本年收益%' OR name LIKE '%收益分配%' OR name LIKE '%未分配收益%'
        OR id IN (SELECT id FROM closing WHERE manual=0)
        OR (p/100,code) IN (
            SELECT DISTINCT j.p/100,j.code FROM entries b JOIN entries j
            ON j.k='J' AND j.p/100=b.p/100 AND {child}
            WHERE b.k='B' AND b.name IN ('本年利润','本年收益','收益分配','未分配收益','限定性净资产','非限定性净资产')
        )) ORDER BY 2,1");

    let mut ins = c.prepare(
        "INSERT INTO closing(id,amt,why) VALUES(?,?,?)
        ON CONFLICT(id) DO UPDATE SET amt=excluded.amt,why=excluded.why
        WHERE closing.manual=0 AND (closing.amt<>excluded.amt OR closing.why<>excluded.why)",
    )?;
    let mut loaded = None;
    let mut names = crate::db::balance::AccountNames::default();
    let mut vouchers = vec![];
    let mut candidates = HashSet::new();
    let mut codes = HashSet::new();
    for row in sets(c, &sql)? {
        let v = &row[0];
        let p = row[1].parse::<i64>()?;
        let year = p / 100;
        if loaded != Some(year) {
            names = crate::db::balance::AccountNames::load(c, year)?;
            loaded = Some(year);
        }
        let mut r = lines(c, v)?;
        qualify(c, &mut r, &names)?;
        let pure = candidate(&r);
        if pure {
            for x in &r {
                candidates.insert(x.id);
                if !equity(&x.name) {
                    codes.insert((year, x.code.clone()));
                }
            }
        }
        vouchers.push((v.clone(), p, r, pure));
    }
    let verified = settled(c, &candidates, &codes)?;
    let refresh = crate::db::setting(c, crate::db::RULE_REFRESH)? != "1";
    for (v, p, mut r, pure) in vouchers {
        let v = &v;
        let checked = pure
            && r.iter()
                .all(|x| equity(&x.name) || verified.contains(&(p, x.code.clone())));
        let tags = if checked {
            let why = if r.iter().filter(|x| equity(&x.name)).count() == 2 {
                "双向损益结转核对"
            } else {
                VERIFIED
            };
            r.iter().map(|x| (x.net(), why)).collect()
        } else {
            detect(&r, 20)
        };
        let mut changed = false;
        for (x, (n, why)) in r.iter_mut().zip(tags) {
            x.verified = checked;
            changed |= ins.execute(params![x.id, n, why])? != 0;
        }
        // 已有自动拆分才同步重算，人工拆分和未启用拆分的账套保持不变。
        if (changed || refresh)
            && c.query_row(
                "SELECT EXISTS(SELECT 1 FROM allocation WHERE v=? AND manual=0)",
                [v],
                |q| q.get::<_, bool>(0),
            )?
        {
            let pairs = crate::counterpart::jobs::reverse(c, &r, crate::counterpart::SPLIT_MS)?;
            crate::counterpart::jobs::store(c, v, &r, &pairs, false)?;
        }
    }
    Ok(())
}
pub fn before(c: &Connection) -> Result<()> {
    let ident = crate::db::audit::IDENTITY;
    c.execute_batch(&format!("
 CREATE TEMP TABLE IF NOT EXISTS previous_close(v TEXT,sig TEXT,amt INTEGER,unique_old INTEGER);
 DELETE FROM previous_close;
 INSERT INTO previous_close SELECT v,{ident},amt,0 FROM closing z JOIN entries e ON e.id=z.id WHERE e.k='J' AND e.rawp IN(SELECT rawp FROM scope WHERE k IN ('J','A')) AND z.manual=1;
 UPDATE previous_close AS t SET unique_old=(SELECT count(*)=1 FROM entries WHERE k='J' AND v=t.v AND {ident}=t.sig);
 DELETE FROM closing WHERE id IN (SELECT e.id FROM entries e JOIN scope s ON s.k IN ('J','A') AND s.rawp=e.rawp WHERE e.k='J');
 CREATE TEMP TABLE IF NOT EXISTS previous_pair(v TEXT,l TEXT,r TEXT,a INTEGER,b INTEGER,unique_old INTEGER);
 DELETE FROM previous_pair;
 INSERT INTO previous_pair SELECT x.v,(SELECT {ident} FROM entries WHERE id=x.i),(SELECT {ident} FROM entries WHERE id=x.j),a,b,0 FROM allocation x WHERE manual=1 AND EXISTS(SELECT 1 FROM entries e JOIN scope s ON s.rawp=e.rawp AND s.k IN ('J','A') WHERE e.id=x.i);
 UPDATE previous_pair AS t SET unique_old=(SELECT count(*)=1 FROM entries WHERE k='J' AND v=t.v AND {ident}=t.l) AND (SELECT count(*)=1 FROM entries WHERE k='J' AND v=t.v AND {ident}=t.r);
 DELETE FROM allocation WHERE v IN (SELECT v FROM entries WHERE k='J' AND rawp IN (SELECT rawp FROM scope WHERE k='J'));
DELETE FROM allocation WHERE v IN (SELECT v FROM previous_pair);"))?;
    if c.query_row("SELECT EXISTS(SELECT 1 FROM adjustments)", [], |r| {
        r.get::<_, bool>(0)
    })? {
        // 仅核对本次覆盖的同科目、同往来对象。各原始调整期影响12月末。
        let dims = crate::importer::dims::sql_text("d.dims");
        c.execute_batch(&format!("CREATE TEMP TABLE IF NOT EXISTS stale_move(id INTEGER PRIMARY KEY);DELETE FROM stale_move;
 WITH versions AS (
 SELECT k,p,code,dims,firstp,json_array({ident},opening,closing,cover,firstp,included,rawp) sig,1 n FROM entries WHERE (k,rawp,firstp) IN(SELECT k,rawp,firstp FROM revised) AND code IN(SELECT code FROM adjustments)
 UNION ALL SELECT k,p,code,dims,firstp,json_array({ident},opening,closing,cover,firstp,included,rawp),-1 FROM stage WHERE (k,rawp,firstp) IN(SELECT k,rawp,firstp FROM revised) AND code IN(SELECT code FROM adjustments)
 ),delta AS(SELECT k,p,code,dims,firstp,sig FROM versions GROUP BY k,p,code,sig HAVING sum(n)<>0)
 INSERT OR IGNORE INTO stale_move SELECT z.rowid FROM adjustments z JOIN delta d ON d.code=z.code AND d.p/100=z.yr
 WHERE (min(d.p,z.yr*100+12)<=z.point OR d.k IN ('B','H') AND d.firstp=z.point+1)
 AND (z.object='' OR d.dims='' OR instr({dims},CASE WHEN instr(z.object,' / ')>0 THEN substr(z.object,instr(z.object,' / ')+3) ELSE z.object END)>0);
 INSERT INTO pending(kind,summary,reason) SELECT '重分类',json_array(point,code,object,data),'原记录变动，重新核对' FROM adjustments WHERE rowid IN(SELECT id FROM stale_move);
 DELETE FROM adjustments WHERE rowid IN(SELECT id FROM stale_move);"))?;
    }
    Ok(())
}
pub fn after(c: &Connection) -> Result<()> {
    // 全年余额层级和序时账同码名称都可能改变其他月份的结转判断。
    scan(c, "(rawp IN (SELECT rawp FROM scope WHERE k='A') OR p/100 IN (SELECT p/100 FROM scope WHERE k IN ('B','J')))")?;
    let ident = crate::db::audit::IDENTITY;
    c.execute_batch(&format!("
 INSERT OR REPLACE INTO closing SELECT min(e.id),t.amt,'人工确认',1 FROM previous_close t JOIN entries e USING(v) WHERE e.k='J' AND t.unique_old=1 AND {ident}=t.sig GROUP BY t.rowid HAVING count(*)=1;
 INSERT INTO pending(kind,summary,reason) SELECT '人工结转',json_array(sig,amt),'来源已变或不唯一，待核实' FROM previous_close t WHERE NOT unique_old OR (SELECT count(*) FROM entries WHERE k='J' AND v=t.v AND {ident}=t.sig)!=1;
 DELETE FROM previous_close;
 CREATE TEMP TABLE IF NOT EXISTS restored_pair(v TEXT,i INTEGER,j INTEGER,a INTEGER,b INTEGER);
 DELETE FROM restored_pair;
 INSERT INTO restored_pair SELECT t.v,(SELECT min(id) FROM entries WHERE v=t.v AND k='J' AND {ident}=t.l HAVING count(*)=1),(SELECT min(id) FROM entries WHERE v=t.v AND k='J' AND {ident}=t.r HAVING count(*)=1),a,b FROM previous_pair t WHERE unique_old=1;
 INSERT INTO allocation SELECT v,i,j,a,b,'人工拆分',1 FROM restored_pair WHERE v IN(SELECT v FROM restored_pair GROUP BY v HAVING count(i)=count(*) AND count(j)=count(*) AND count(*)=(SELECT count(*) FROM previous_pair p WHERE p.v=restored_pair.v)
AND NOT EXISTS(SELECT 1 FROM entries e WHERE e.k='J' AND e.v=restored_pair.v
AND NOT EXISTS(SELECT 1 FROM restored_pair p WHERE p.v=e.v AND e.id IN (p.i,p.j))));
 INSERT INTO pending(kind,summary,reason) SELECT '人工拆分',json_array(v,l,r,a,b),'原行变化或不唯一，待核实' FROM previous_pair p WHERE NOT EXISTS(SELECT 1 FROM allocation x WHERE x.v=p.v);
 DELETE FROM previous_pair;DELETE FROM restored_pair;"))?;
    Ok(())
}
pub fn edit(c: &Connection, a: &Value) -> Result<Value> {
    let id = a["id"].as_i64().context("请选择原行")?;
    let v: String = c.query_row("SELECT v FROM entries WHERE k='J' AND id=?", [id], |r| {
        r.get(0)
    })?;
    let row = voucher(c, &v)?
        .into_iter()
        .find(|x| x.id == id)
        .context("原行不存在")?;
    let (net, name) = (row.net(), row.name);
    let n = amount(a["amount"].as_str().unwrap_or(""))?.context("确认金额不能为空")?;
    ensure!(
        (income(&name) || equity(&name)) && n >= 0 && n <= net.abs(),
        "只允许确认原行范围内的损益或权益金额"
    );
    c.execute(
        "INSERT OR REPLACE INTO closing VALUES(?,?,'人工确认',1)",
        params![id, n * net.signum()],
    )?;
    Ok(json!(true))
}
