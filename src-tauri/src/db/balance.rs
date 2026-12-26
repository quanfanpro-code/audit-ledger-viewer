use super::query::{money, quote, Query, Table};
use anyhow::{Context, Result};
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

pub fn dir(v: Option<i64>) -> String {
    match v {
        Some(0) => "平",
        Some(n) if n > 0 => "借",
        Some(_) => "贷",
        None => "",
    }
    .into()
}
pub fn abs(v: Option<i64>) -> String {
    v.map(|n| money(n).trim_start_matches('-').to_owned())
        .unwrap_or_default()
}
#[derive(Default, Clone)]
struct Point {
    open: Option<i64>,
    close: Option<i64>,
    first: i64,
    cover: i64,
    included: BTreeSet<String>,
    d: i64,
    t: i64,
    b: bool,
    has_flow: bool,
    j: bool,
    dr: i64,
    cr: i64,
    src: i64,
    line: i64,
    qty: f64,
    unit: String,
    price: String,
}
#[derive(Default)]
struct Account {
    name: String,
    points: BTreeMap<(i64, String), Point>,
}
fn month(p: i64) -> i64 {
    p.min(p / 100 * 100 + 12)
}
pub fn bounds(c: &Connection, q: &Query) -> Result<(i64, i64)> {
    if q.from != 0 && q.to != 0 {
        return Ok((q.from, q.to));
    }
    let (a,b)=c.query_row("SELECT min(p),max(p) FROM (SELECT p FROM flows UNION ALL SELECT p FROM entries WHERE k IN ('B','H','A'))",[],|r|Ok((r.get::<_,Option<i64>>(0)?.unwrap_or(0),r.get::<_,Option<i64>>(1)?.unwrap_or(0))))?;
    Ok((
        if q.from == 0 { month(a) } else { q.from },
        if q.to == 0 { month(b) } else { q.to },
    ))
}
impl Point {
    fn covers(&self, p: i64, key: &str) -> bool {
        self.included.contains(key) || (p <= self.cover && key == p.to_string())
    }
}
fn normal(p: i64) -> (i64, String) {
    (p, p.to_string())
}

fn closing(a: &Account, periods: &BTreeSet<(i64, String)>, end: i64) -> (Option<i64>, String) {
    let y = end / 100 * 100;
    let mut base = None;
    let mut at = y;
    let mut label = "缺少已核实余额或中间分录".to_owned();
    // 正常月份必须连续。调整期只遍历实际导入的原始期间，不推定存在中间编号。
    for ((p, _), x) in &a.points {
        let p = *p;
        if p < y + 1 || p > y + 12 {
            continue;
        }
        if x.first > 0
            && x.first - 1 <= end
            && x.first - 1 >= at
            && x.cover >= 0
            && x.open.is_some()
        {
            base = x.open;
            at = x.first - 1;
            label = format!("{p} 期初")
        }
        if p > end {
            continue;
        }
        if x.close.is_some() && x.cover >= 0 {
            base = x.close;
            at = p;
            label = format!("{p} 余额表")
        } else if x.cover < 0 {
            label = "旧表覆盖期已被替换".into()
        }
    }
    let mut added = Vec::new();
    for p in at + 1..=end {
        let key = normal(p);
        if !periods.contains(&key) {
            return (None, format!("缺少 {p} 分录或有效余额"));
        }
        if let Some(x) = a.points.get(&key) {
            base = base.and_then(|v: i64| v.checked_add(x.dr)?.checked_sub(x.cr))
        }
        added.push(key.1);
    }
    let mut adjusted = false;
    if end % 100 == 12 {
        let dec = a.points.get(&normal(end)).filter(|x| x.b);
        adjusted = dec.is_some_and(|x| x.cover > end || !x.included.is_empty());
        for key in periods.range(normal(end + 1)..normal(y + 100)) {
            adjusted = true;
            if dec.is_some_and(|x| x.cover == 0) {
                return (None, "调整期覆盖待核 · 含调整期数据".into());
            }
            if dec.is_some_and(|x| at == end && x.covers(key.0, &key.1)) {
                continue;
            }
            if let Some(x) = a.points.get(key) {
                base = base.and_then(|v| v.checked_add(x.dr)?.checked_sub(x.cr));
            }
            added.push(key.1.clone());
        }
    }
    if !added.is_empty() && base.is_some() {
        label = format!("由序时账推算，基准 {at}，追加 {}", added.join("、"));
    }
    if adjusted {
        label.push_str(" · 含调整期数据");
        if let Some(dec) = a
            .points
            .get(&normal(end))
            .filter(|x| x.cover >= end && at == end)
        {
            if !dec.included.is_empty() {
                label.push_str(&format!(
                    "（原表已含 {}）",
                    dec.included.iter().cloned().collect::<Vec<_>>().join("、")
                ));
            } else if dec.cover > end {
                label.push_str(&format!("（原表含至 {}）", dec.cover));
            }
        }
    }
    (base, label)
}
pub fn build(c: &Connection, q: &Query, aux: bool) -> Result<Table> {
    let mut table=Table::small("科目编码|科目名称|级次|辅助项目|期初方向|期初余额|借方发生|贷方发生|方向|期末余额|数量|单位|单价|余额来源|源表号|行号");
    let (from, to) = bounds(c, q)?;
    let mut accounts: BTreeMap<(String, String), Account> = BTreeMap::new();
    let mut periods = BTreeSet::new();
    let dim = if aux { "dims" } else { "''" };
    let types = if aux {
        "(k='A' OR k='J' AND dims!='' AND NOT EXISTS(SELECT 1 FROM entries a WHERE a.link=entries.id))"
    } else {
        "k='J'"
    };
    let kind = if aux { "H" } else { "B" };
    let end = if to % 100 == 12 { to + 87 } else { to };
    let cond = format!(
        "p BETWEEN {1} AND {end} AND substr(code,1,length({0}))={0}",
        quote(&q.code),
        from / 100 * 100 + 1
    );
    let mut stmt=c.prepare(&format!("SELECT code,{dim},p,name,opening,closing,dr,cr,firstp,cover,src,line,qty,unit,price,rawp,included FROM entries WHERE k='{kind}' AND {cond} ORDER BY id"))?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let key = (r.get(0)?, r.get(1)?);
        let p: i64 = r.get(2)?;
        let rawp: String = r.get(15)?;
        let a = accounts.entry(key).or_default();
        a.name = r.get(3)?;
        let x = a.points.entry((p, rawp.clone())).or_default();
        anyhow::ensure!(
            !x.b,
            "{rawp} 期科目 {} 存在重复余额，请核实原表后重新导入",
            r.get::<_, String>(0)?
        );
        x.open = r.get(4)?;
        x.close = r.get(5)?;
        let (d, t) = (r.get::<_, Option<i64>>(6)?, r.get::<_, Option<i64>>(7)?);
        x.has_flow = d.is_some() || t.is_some();
        x.d = d.unwrap_or(0);
        x.t = t.unwrap_or(0);
        x.first = r.get(8)?;
        x.cover = r.get(9)?;
        x.included = serde_json::from_str(&r.get::<_, String>(16)?)?;
        x.src = r.get(10)?;
        x.line = r.get(11)?;
        x.b = true;
        x.qty = r.get::<_, String>(12)?.parse().unwrap_or(0.);
        x.unit = r.get(13)?;
        x.price = r.get(14)?;
    }
    let sql = if aux {
        format!("SELECT code,{dim},p,name,sum(dr),sum(cr),min(src),min(line),sum(CAST(qty AS REAL)),min(unit),max(unit),rawp FROM entries WHERE {types} AND {cond} GROUP BY code,{dim},rawp")
    } else {
        format!(
            "SELECT code,'',p,name,dr,cr,src,line,qty,min_unit,max_unit,rawp FROM flows WHERE {cond}"
        )
    };
    let mut stmt = c.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let key = (r.get(0)?, r.get(1)?);
        let p: i64 = r.get(2)?;
        let period = (p, r.get::<_, String>(11)?);
        periods.insert(period.clone());
        let a = accounts.entry(key).or_default();
        if a.name.is_empty() {
            a.name = r.get(3)?
        }
        let x = a.points.entry(period).or_default();
        x.dr = r.get::<_, Option<_>>(4)?.unwrap_or(0);
        x.cr = r.get::<_, Option<_>>(5)?.unwrap_or(0);
        x.j = true;
        if !x.b {
            x.src = r.get(6)?;
            x.line = r.get(7)?;
            x.qty = r.get(8)?;
            x.unit = r.get(9)?;
            if x.unit != r.get::<_, String>(10)? {
                x.unit = "混合".into()
            }
        }
    }
    for r in super::audit::sets(
        c,
        &format!(
            "SELECT DISTINCT p,rawp FROM flows WHERE p BETWEEN {} AND {end}",
            from / 100 * 100 + 1
        ),
    )? {
        periods.insert((r[0].parse()?, r[1].clone()));
    }
    // 上级已有原表数时仅补充分录汇总，不能再加下级余额。
    if !aux {
        let mut stack: Vec<String> = vec![];
        let mut sums: BTreeMap<(String, (i64, String)), (i64, i64)> = BTreeMap::new();
        for ((code, _), a) in &accounts {
            while stack.last().is_some_and(|s| !code.starts_with(s)) {
                stack.pop();
            }
            for parent in &stack {
                for (p, x) in &a.points {
                    if x.j {
                        let total = sums.entry((parent.clone(), p.clone())).or_default();
                        total.0 = total.0.checked_add(x.dr).context("科目汇总金额超限")?;
                        total.1 = total.1.checked_add(x.cr).context("科目汇总金额超限")?;
                    }
                }
            }
            stack.push(code.clone());
        }
        for ((code, p), (d, t)) in sums {
            let x = accounts
                .entry((code, String::new()))
                .or_default()
                .points
                .entry(p)
                .or_default();
            x.j = true;
            x.dr = x.dr.checked_add(d).context("科目汇总金额超限")?;
            x.cr = x.cr.checked_add(t).context("科目汇总金额超限")?;
        }
    }
    let mut parents: Vec<(String, String)> = vec![];
    let mut result = vec![];
    for ((code, ds), a) in &accounts {
        while parents
            .last()
            .is_some_and(|(s, _)| !code.starts_with(s) || code == s)
        {
            parents.pop();
        }
        let level = parents.len() + 1;
        let full = parents
            .iter()
            .map(|(_, n)| n.as_str())
            .chain([a.name.as_str()])
            .collect::<Vec<_>>()
            .join("/");
        let visible = parents.iter().all(|(s, _)| q.expand.contains(s))
            || level <= q.level.max(1)
            || !q.search.is_empty()
            || !q.code.is_empty()
            || aux;
        parents.push((code.clone(), a.name.clone()));
        if !visible
            || !(code.contains(&q.search) || full.contains(&q.search))
            || !q.aux.split_whitespace().all(|s| ds.contains(s))
        {
            continue;
        }
        let (mut open, _) = closing(a, &periods, from - 1);
        if let Some(v) = a
            .points
            .values()
            .find(|x| x.first == from && x.open.is_some() && x.cover >= 0)
        {
            open = v.open
        }
        let (close, mut label) = closing(a, &periods, to);
        let adjusted = end > to
            && periods
                .range(normal(to + 1)..normal(end + 1))
                .next()
                .is_some();
        if adjusted && !label.contains("含调整期数据") {
            label.push_str(" · 含调整期数据")
        }
        let (mut dr, mut cr) = (0i64, 0i64);
        let mut available = false;
        let mut qty = 0.;
        let mut units = BTreeSet::new();
        let mut price = String::new();
        let (mut src, mut line) = (0, 0);
        for ((p, key), x) in &a.points {
            let p = *p;
            if month(p) < from || month(p) > to {
                continue;
            }
            if p % 100 > 12
                && a.points.get(&normal(p / 100 * 100 + 12)).is_some_and(|b| {
                    b.has_flow && !b.j && b.first == p / 100 * 100 + 12 && b.covers(p, key)
                })
            {
                continue;
            }
            if x.j {
                dr = dr.checked_add(x.dr).context("科目汇总金额超限")?;
                cr = cr.checked_add(x.cr).context("科目汇总金额超限")?;
                available = true
            } else if x.has_flow && x.first == p && x.cover >= 0 {
                dr = dr.checked_add(x.d).context("科目汇总金额超限")?;
                cr = cr.checked_add(x.t).context("科目汇总金额超限")?;
                available = true
            }
            if !x.unit.is_empty() {
                units.insert(x.unit.clone());
                qty += x.qty
            }
            if a.points.len() == 1 {
                price = x.price.clone()
            }
            src = x.src;
            line = x.line;
        }
        if let Some(x) = a.points.get(&normal(to)).filter(|x| {
            x.has_flow && x.first == from && x.cover >= 0 && !(adjusted && x.cover == 0)
        }) {
            dr = x.d;
            cr = x.t;
            available = true;
            for ((p, key), v) in a.points.range(normal(to + 1)..normal(end + 1)) {
                if x.covers(*p, key) {
                    continue;
                }
                let (d, t) = if v.j {
                    (v.dr, v.cr)
                } else if v.has_flow && v.first == *p && v.cover >= 0 {
                    (v.d, v.t)
                } else {
                    continue;
                };
                dr = dr.checked_add(d).context("科目汇总金额超限")?;
                cr = cr.checked_add(t).context("科目汇总金额超限")?
            }
        } else if a
            .points
            .values()
            .any(|x| x.first < from && x.b && x.first > 0 && x.first / 100 == to / 100)
            && !a.points.values().any(|x| x.j)
        {
            label.push_str(" · 累计表无法拆月")
        }
        // 未核实覆盖范围时只能使用完整的序时账，不能把调整额叠加到未知口径的余额表。
        if adjusted
            && a.points
                .get(&normal(to))
                .is_some_and(|x| x.b && x.cover <= 0 && !x.j)
        {
            available = false;
        }
        if q.zero && close == Some(0) || q.idle && dr == 0 && cr == 0 {
            continue;
        }
        result.push(vec![
            code.clone(),
            if q.full { full } else { a.name.clone() },
            level.to_string(),
            ds.clone(),
            dir(open),
            abs(open),
            if available { money(dr) } else { String::new() },
            if available { money(cr) } else { String::new() },
            dir(close),
            abs(close),
            if units.len() == 1 && !units.contains("混合") {
                qty.to_string()
            } else {
                String::new()
            },
            units.into_iter().collect::<Vec<_>>().join("/"),
            price,
            label,
            src.to_string(),
            line.to_string(),
        ]);
    }
    table.rows = result;
    table.sort(q);
    Ok(table)
}
