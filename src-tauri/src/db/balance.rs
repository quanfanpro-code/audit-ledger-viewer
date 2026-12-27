use super::query::{money, quote, Query, Table};
use crate::reports::{signed, val};
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const OPTION: &str = "无余额表按零推算";
pub const SOURCE: &str = "假设期初为0由序时账推算";
pub const NOTICE: &str =
    "当前启用了无余额表按期初为0推算，未提供余额表的科目由序时账跨年滚算，请结合建账时点核实期初";

// 月报和结转都可以查同年度的科目层级。只借用名称，不借用别的月份的金额。
#[derive(Default)]
pub(crate) struct AccountNames(BTreeMap<String, Option<String>>);
impl AccountNames {
    pub fn load(c: &Connection, year: i64) -> Result<Self> {
        let mut stmt=c.prepare_cached("SELECT code,min(name),max(name) FROM entries WHERE k='B' AND p BETWEEN ? AND ? GROUP BY code")?;
        let mut names = BTreeMap::new();
        let mut batch = stmt.query([year * 100, year * 100 + 99])?;
        while let Some(row) = batch.next()? {
            let name: String = row.get(1)?;
            let last: String = row.get(2)?;
            names.insert(
                row.get::<_, String>(0)?,
                (name == last && !name.is_empty()).then_some(name),
            );
        }
        Ok(Self(names))
    }
    pub fn full(&self, code: &str, label: &str) -> Option<String> {
        // 只接受同码同名、上级名称唯一的路径。不能仅凭编码前缀或摘要认定。
        if label.is_empty()
            || crate::closing::clean(self.0.get(code)?.as_ref()?) != crate::closing::clean(label)
        {
            return None;
        }
        let mut parts = Vec::new();
        for (i, _) in code.char_indices().skip(1) {
            if let Some(parent) = self.0.get(&code[..i]) {
                let n = parent.as_deref()?;
                if !label.starts_with(n) {
                    parts.push(n);
                }
            }
        }
        if parts.is_empty() {
            return None;
        }
        parts.push(label);
        Some(parts.join("/"))
    }
}
pub fn enabled(c: &Connection) -> Result<bool> {
    Ok(super::setting(c, OPTION)? == "1")
}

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
    conflict: bool,
    first: i64,
    cover: i64,
    included: BTreeSet<String>,
    d: i64,
    t: i64,
    b: bool,
    has_flow: bool,
    assigned: bool,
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
    carry: BTreeMap<i64, (Option<i64>, String)>,
    children: Vec<(String, String)>,
    flow_only: bool,
}
type Accounts = BTreeMap<(String, String), Account>;
fn month(p: i64) -> i64 {
    p.min(p / 100 * 100 + 12)
}
// 同一原表行可同时写入本月与累计数，导入选定的主口径先写入。
// 按来源与期间取首行，避免附带累计列扩大本月表查询范围。
pub(crate) const BALANCE_PERIODS: &str = "SELECT p,rawp,
    CASE WHEN firstp BETWEEN p/100*100+1 AND p THEN firstp ELSE p END AS start
    FROM entries WHERE id IN (SELECT min(id) FROM entries WHERE k IN ('B','H') GROUP BY k,src,p,rawp)";
pub fn bounds(c: &Connection, q: &Query) -> Result<(i64, i64)> {
    if q.from != 0 && q.to != 0 {
        return Ok((q.from, q.to));
    }
    let (a, b) = c.query_row(
        &format!(
            "SELECT min(start),max(p) FROM (
        SELECT p AS start,p FROM flows UNION ALL SELECT p,p FROM entries WHERE k='A'
        UNION ALL SELECT start,p FROM ({BALANCE_PERIODS}))"
        ),
        [],
        |r| {
            Ok((
                r.get::<_, Option<i64>>(0)?.unwrap_or(0),
                r.get::<_, Option<i64>>(1)?.unwrap_or(0),
            ))
        },
    )?;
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

fn closing(
    a: &Account,
    periods: &BTreeSet<(i64, String)>,
    end: i64,
    estimate: bool,
) -> (Option<i64>, String) {
    let y = end / 100 * 100;
    let mut base = estimate.then_some(0i64);
    let mut at = y;
    let mut label = if estimate {
        SOURCE
    } else {
        "缺少已核实余额或中间分录"
    }
    .to_owned();
    if let Some(carry) = a.carry.get(&y) {
        (base, label) = carry.clone();
    }
    let mut anchored = false;
    // 同一时点若有两份相互矛盾的原表，月末取本月期末，月初另取本月期初。
    for ((p, _), x) in a.points.range(normal(y + 1)..normal(y + 13)) {
        let p = *p;
        if x.first > 0
            && x.first - 1 <= end
            && x.first - 1 >= at
            && !(estimate && anchored && at == end && p > end)
            && x.cover >= 0
            && x.open.is_some()
        {
            base = x.open;
            anchored = true;
            at = x.first - 1;
            label = format!("{p} 期初")
        }
        if p > end {
            continue;
        }
        if x.conflict {
            base = None;
            anchored = true;
            at = p;
            label = "同口径期末来源冲突".into();
        } else if x.close.is_some() && x.cover >= 0 {
            base = x.close;
            anchored = true;
            at = p;
            label = format!("{p} 余额表")
        } else if x.cover < 0 && !estimate {
            label = "旧表覆盖期已被替换".into()
        }
    }
    // 只给了年内较晚的余额表时，用最近的有效期初或期末倒推，不能从零起算。
    if estimate && !anchored {
        for ((p, _), x) in a.points.range(normal(end + 1)..normal(y + 13)) {
            if x.conflict {
                return (None, "同口径期末来源冲突，无法倒推".into());
            }
            if !x.b || x.cover < 0 {
                continue;
            }
            let (until, mut value) = if let Some(n) = x.open.filter(|_| x.first > end + 1) {
                (x.first - 1, Some(n))
            } else if let Some(n) = x.close {
                (*p, Some(n))
            } else {
                continue;
            };
            let mut why = format!("由 {p} 余额表倒推");
            for ((m, key), flow) in a.points.range(normal(end + 1)..normal(y + 100)) {
                if *m > until {
                    if until != y + 12 {
                        break;
                    }
                    if x.cover == 0 {
                        return (None, "调整期覆盖待核 · 含调整期数据".into());
                    }
                    if !x.covers(*m, key) {
                        continue;
                    }
                    why.push_str(" · 扣除原表已含调整期");
                }
                let (dr, cr) = if flow.j {
                    (flow.dr, flow.cr)
                } else if flow.has_flow && flow.first == *m && flow.cover >= 0 {
                    (flow.d, flow.t)
                } else {
                    continue;
                };
                value = value.and_then(|n| n.checked_sub(dr)?.checked_add(cr));
            }
            return (value, why);
        }
    }
    let mut added = Vec::new();
    for p in at + 1..=end {
        let key = normal(p);
        if !estimate && !periods.contains(&key) {
            return (None, format!("缺少 {p} 分录或有效余额"));
        }
        if let Some(x) = a.points.get(&key) {
            let (dr, cr) = if estimate && !x.j && x.has_flow && x.first == p && x.cover >= 0 {
                (x.d, x.t)
            } else {
                (x.dr, x.cr)
            };
            base = base.and_then(|v: i64| v.checked_add(dr)?.checked_sub(cr))
        }
        if !estimate || a.points.get(&key).is_some_and(|x| x.j) {
            added.push(key.1);
        }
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
    if !added.is_empty() && base.is_some() && (!estimate || anchored) {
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
// 上级无原表基准时逐层汇总直接下级的余额，保留下级各自的真实基准。
fn amount_at(
    accounts: &Accounts,
    a: &Account,
    periods: &BTreeSet<(i64, String)>,
    end: i64,
    estimate: bool,
    opening: bool,
) -> Result<(Option<i64>, String)> {
    if opening {
        if let Some(x) = a
            .points
            .values()
            .find(|x| x.first == end + 1 && x.open.is_some() && x.cover >= 0)
        {
            return Ok((x.open, format!("{} 期初", end + 1)));
        }
    }
    if a.children.is_empty()
        || a.points.iter().any(|((p, _), x)| {
            p / 100 <= end / 100 && x.cover >= 0 && (x.open.is_some() || x.close.is_some())
        })
    {
        return Ok(closing(a, periods, end, estimate));
    }
    let mut total = 0i64;
    let mut source = "下级余额汇总".to_owned();
    for child in &a.children {
        let (value, label) = amount_at(accounts, &accounts[child], periods, end, true, opening)?;
        let Some(n) = value else {
            return Ok((None, label));
        };
        total = total.checked_add(n).context("下级余额汇总超限")?;
        if label.contains(SOURCE) && !source.contains(SOURCE) {
            source = format!("{SOURCE} · {source}");
        }
        for note in [
            "跨年滚算",
            "含调整期数据",
            "损益跨年清零",
            "跨年并入未结转损益",
        ] {
            if label.contains(note) && !source.contains(note) {
                source.push_str(&format!(" · {note}"));
            }
        }
    }
    Ok((Some(total), source))
}

fn add_parents(accounts: &mut Accounts) {
    let mut missing = BTreeMap::new();
    for ((code, _), a) in accounts.iter() {
        let mut names = crate::closing::clean(&a.name).split(['/', '—', '-', '_', '\\']);
        let mut prefixes = code
            .match_indices(['.', '-'])
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        // 无分隔符、无上级行时按常用的四位一级、此后每两位一级补齐。
        if prefixes.is_empty() && code.len() > 4 && code.bytes().all(|b| b.is_ascii_digit()) {
            prefixes.extend((4..code.len()).step_by(2));
        }
        for i in prefixes {
            let key = (code[..i].to_owned(), String::new());
            let name = names.next().unwrap_or("");
            if i > 0 && !accounts.contains_key(&key) {
                let title = if key.0 == "4104" && name == "未分配利润" {
                    "利润分配"
                } else if name.is_empty() || name == a.name {
                    &key.0
                } else {
                    name
                };
                missing.entry(key.clone()).or_insert_with(|| Account {
                    name: title.into(),
                    ..Default::default()
                });
            }
        }
    }
    accounts.extend(missing);
}

fn retained(name: &str) -> bool {
    matches!(
        crate::closing::root(name),
        "未分配利润" | "未分配收益" | "非限定性净资产"
    ) || crate::closing::clean(name).ends_with("未分配收益")
}

fn roll(
    accounts: &mut Accounts,
    periods: &BTreeSet<(i64, String)>,
    from: i64,
    to: i64,
    aux: bool,
) -> Result<()> {
    let Some(first) = accounts
        .values()
        .filter_map(|a| a.points.keys().next().map(|k| k.0))
        .min()
    else {
        return Ok(());
    };
    if first / 100 >= to / 100 {
        return Ok(());
    }
    let parents = accounts
        .keys()
        .zip(accounts.keys().skip(1))
        .filter(|(k, next)| !aux && next.0.starts_with(&k.0))
        .map(|(k, _)| k.0.clone())
        .collect::<BTreeSet<_>>();
    let existing = accounts
        .iter()
        .filter(|((code, _), a)| !parents.contains(code) && retained(&a.name))
        .max_by_key(|((code, _), _)| code.len())
        .map(|(k, _)| k.clone());
    let parent = accounts
        .iter()
        .find(|((code, _), a)| {
            parents.contains(code)
                && matches!(crate::closing::clean(&a.name), "利润分配" | "收益分配")
        })
        .map(|(k, _)| k.clone());
    let target = existing.unwrap_or_else(|| {
        (
            format!("{}推算滚存", parent.as_ref().map_or("", |k| k.0.as_str())),
            String::new(),
        )
    });
    for year in first / 100..to / 100 {
        let next = (year + 1) * 100;
        let mut net = 0i64;
        let mut adjusted = false;
        let mut estimated_net = false;
        for ((code, _), a) in accounts.iter_mut() {
            let (mut value, source) = closing(a, periods, year * 100 + 12, true);
            let profit = crate::reports::profit_account(code, &a.name);
            let mut label = if source.contains(SOURCE) {
                format!("{SOURCE} · 跨年滚算")
            } else {
                format!("{year}年末跨年滚算（余额表基准）")
            };
            if source.contains("调整期") {
                label.push_str(" · 含调整期数据");
            }
            if profit {
                if !aux && !parents.contains(code) {
                    net = net
                        .checked_add(value.context("上年损益余额待核")?)
                        .context("未结转损益超限")?;
                    adjusted |= source.contains("调整期");
                    estimated_net |= value != Some(0) && source.contains(SOURCE);
                }
                value = Some(0);
                label.push_str(" · 损益跨年清零");
            }
            if year != from / 100 {
                a.carry.remove(&(year * 100));
            }
            a.carry.insert(next, (value, label));
        }
        if net != 0 {
            if !accounts.contains_key(&target) {
                if let Some(key) = &parent {
                    accounts.get_mut(key).unwrap().children.push(target.clone());
                }
            }
            let a = accounts.entry(target.clone()).or_insert_with(|| Account {
                name: "未分配利润（推算滚存）".into(),
                ..Default::default()
            });
            let (n, label) = a
                .carry
                .entry(next)
                .or_insert_with(|| (Some(0), SOURCE.into()));
            *n = Some(
                n.context("未分配利润余额待核")?
                    .checked_add(net)
                    .context("未分配利润超限")?,
            );
            label.push_str(" · 跨年并入未结转损益");
            if estimated_net && !label.contains(SOURCE) {
                label.push_str(&format!("（{SOURCE}）"));
            }
            if adjusted && !label.contains("调整期") {
                label.push_str(" · 含调整期数据");
            }
        }
    }
    Ok(())
}

// 已逐行关联的分录由独立辅助明细替代。其余行按同凭证、同日、同科目核对。
// 两边借贷分别相等时取独立辅助明细，覆盖不全时保留主账已有的辅助，未关联原行仍在体检中。
pub(crate) fn aux_flows(c: &Connection) -> Result<String> {
    let main = "k='J' AND dims!='' AND NOT EXISTS(SELECT 1 FROM entries a WHERE a.link=entries.id)";
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM entries WHERE k='A' AND link IS NULL)",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(format!("(k='A' OR {main})"));
    }
    let group = "SELECT sum(ifnull(j.dr,0)),sum(ifnull(j.cr,0)) FROM entries j
        WHERE j.k='J' AND j.v=entries.v AND j.code=entries.code AND j.day=entries.day
        AND NOT EXISTS(SELECT 1 FROM entries b WHERE b.link=j.id)";
    let covered = format!(
        "EXISTS(
        SELECT 1 FROM entries a WHERE a.k='A' AND a.link IS NULL
        AND a.v=entries.v AND a.code=entries.code AND a.day=entries.day
        GROUP BY a.v,a.code,a.day
        HAVING (sum(ifnull(a.dr,0)),sum(ifnull(a.cr,0)))=({group}))"
    );
    Ok(format!("((k='A' AND (link IS NOT NULL OR NOT EXISTS(
        SELECT 1 FROM entries j WHERE j.k='J' AND j.v=entries.v AND j.code=entries.code
        AND j.day=entries.day AND j.dims!='' AND NOT EXISTS(SELECT 1 FROM entries b WHERE b.link=j.id))
        OR {covered})) OR ({main} AND NOT {covered}))"))
}

// 单独的辅助余额表也可能自带科目合计。空维度本身不能证明是合计，
// 需同一来源、期间和科目的明细逐项核平，原始行仍留在账套中。
pub(crate) fn aux_subtotal(table: &str) -> String {
    format!(
        "(h.k='H' AND h.dims='' AND EXISTS(
        SELECT count(*) FROM {table} d WHERE d.k='H' AND d.p=h.p AND d.rawp=h.rawp AND d.firstp=h.firstp
        AND d.code=h.code AND d.src=h.src AND d.dims!=''
        HAVING count(*)>0 AND coalesce(h.opening,h.closing,h.dr,h.cr) IS NOT NULL
        AND sum(d.opening) IS h.opening AND sum(d.closing) IS h.closing
        AND coalesce(sum(d.dr),0)=coalesce(h.dr,0) AND coalesce(sum(d.cr),0)=coalesce(h.cr,0)))"
    )
}

// 按余额表实际列出的维度核对分录。保留完整标签和值，不用名称模糊匹配。
// 例如客户余额只有一条，序时账中同一客户的多个项目应汇入这一条。
pub(crate) fn dimensions(dims: &str) -> impl Iterator<Item = &str> {
    dims.split('；')
        .filter(|s| !s.is_empty() && !s.starts_with("未拆分:") && !s.starts_with("原文未拆分:"))
}

#[derive(Default)]
pub(super) struct AuxIndex(BTreeMap<(i64, String, String), BTreeSet<String>>);
impl AuxIndex {
    pub(super) fn insert(&mut self, year: i64, code: &str, dims: &str) {
        for first in dimensions(dims) {
            self.0
                .entry((year, code.into(), first.into()))
                .or_default()
                .insert(dims.into());
        }
    }

    // 非空维度也可能是上层小计。只在同一来源、期间、覆盖范围及各金额均一致时剔除。
    fn remove_subtotals(&mut self, accounts: &mut Accounts) {
        let mut skip = Vec::new();
        for ((code, ds), a) in accounts.iter() {
            let size = dimensions(ds).count();
            if size == 0 {
                continue;
            }
            for (period, x) in &a.points {
                if x.cover < 0 || (x.open.is_none() && x.close.is_none() && !x.has_flow) {
                    continue;
                }
                let year = period.0 / 100;
                let Some(group) = dimensions(ds)
                    .filter_map(|k| self.0.get(&(year, code.clone(), k.to_owned())))
                    .min_by_key(|s| s.len())
                else {
                    continue;
                };
                let mut sums = [Some(0i128); 4];
                let mut count = 0;
                for child in group {
                    if child == ds
                        || dimensions(child).count() != size + 1
                        || !dimensions(ds).all(|p| dimensions(child).any(|s| s == p))
                    {
                        continue;
                    }
                    let Some(y) = accounts[&(code.clone(), child.clone())].points.get(period)
                    else {
                        continue;
                    };
                    if y.src != x.src
                        || y.first != x.first
                        || y.cover != x.cover
                        || y.included != x.included
                        || y.has_flow != x.has_flow
                    {
                        continue;
                    }
                    for (sum, n) in sums.iter_mut().zip([y.open, Some(y.d), Some(y.t), y.close]) {
                        *sum = sum.zip(n).map(|(s, n)| s + i128::from(n));
                    }
                    count += 1;
                }
                if count > 0
                    && sums == [x.open, Some(x.d), Some(x.t), x.close].map(|v| v.map(i128::from))
                {
                    skip.push(((code.clone(), ds.clone()), period.clone()));
                }
            }
        }
        if skip.is_empty() {
            return;
        }
        for (key, p) in skip {
            accounts.get_mut(&key).unwrap().points.remove(&p);
        }
        accounts.retain(|_, a| !a.points.is_empty());
        self.0.clear();
        for ((code, ds), a) in accounts.iter() {
            for ((p, _), x) in &a.points {
                if x.cover >= 0 {
                    self.insert(p / 100, code, ds)
                }
            }
        }
    }

    // 反过来，若凭证只有客户、原表按客户及项目拆分，核平整个覆盖区间后
    // 只保留原表的分项余额。明细账中的凭证不动，也不按比例拆给项目。
    fn covered(
        &self,
        accounts: &Accounts,
        code: &str,
        dims: &str,
        a: &Account,
        range: (i64, i64),
    ) -> BTreeMap<(i64, String), bool> {
        let mut skip = BTreeMap::new();
        let Some(first) = dimensions(dims).next() else {
            return skip;
        };
        let years = a.points.keys().map(|k| k.0 / 100).collect::<BTreeSet<_>>();
        for year in years {
            let Some(group) = self.0.get(&(year, code.into(), first.into())) else {
                continue;
            };
            let mut totals = BTreeMap::<(i64, i64), (i128, i128)>::new();
            for child in group {
                if child == dims || !dimensions(dims).all(|v| child.split('；').any(|s| s == v)) {
                    continue;
                }
                for ((p, _), x) in &accounts[&(code.into(), child.clone())].points {
                    if p / 100 == year && x.b && x.has_flow && x.cover >= 0 && p % 100 <= 12 {
                        let total = totals.entry((x.first, *p)).or_default();
                        total.0 += i128::from(x.d);
                        total.1 += i128::from(x.t);
                    }
                }
            }
            for ((lo, hi), total) in totals {
                if lo > hi {
                    continue;
                }
                let group = a.points.range(normal(lo)..=normal(hi));
                let mut sum = (0i128, 0i128);
                for (_, x) in group.clone() {
                    sum.0 += i128::from(x.dr);
                    sum.1 += i128::from(x.cr);
                }
                if total == sum && sum != (0, 0) {
                    // 累计表无法提供单月发生额。此时保留凭证发生额，余额仍只取分项。
                    let included_across_years =
                        range.0 / 100 != range.1 / 100 && lo >= range.0 && hi <= range.1;
                    let hide_flow = lo == hi
                        || (lo, hi) == range
                        || included_across_years
                        || hi < range.0
                        || lo > range.1;
                    for (k, _) in group {
                        *skip.entry(k.clone()).or_default() |= hide_flow;
                    }
                }
            }
        }
        skip
    }

    pub(super) fn resolve(&self, year: i64, code: &str, dims: &str) -> Option<&str> {
        let mut found = None;
        for part in dimensions(dims) {
            let Some(group) = self.0.get(&(year, code.into(), part.into())) else {
                continue;
            };
            for key in group {
                if dimensions(key).next() == Some(part)
                    && dimensions(key).all(|v| dims.split('；').any(|s| s == v))
                {
                    if found.is_some() {
                        return None;
                    }
                    found = Some(key.as_str());
                }
            }
        }
        found
    }
}

pub fn build(c: &Connection, q: &Query, aux: bool) -> Result<Table> {
    build_inner(c, q, aux, false)
}
pub fn for_reclass(c: &Connection, q: &Query) -> Result<Table> {
    build_inner(c, q, true, true)
}
fn build_inner(c: &Connection, q: &Query, aux: bool, for_moves: bool) -> Result<Table> {
    let mut table=Table::small("科目编码|科目名称|级次|辅助项目|期初方向|期初余额|借方发生|贷方发生|方向|期末余额|数量|单位|单价|余额来源|源表号|行号");
    table.kind = if aux {
        super::query::TableKind::AuxBalance
    } else {
        super::query::TableKind::Balance
    };
    table.col_keys =
        "code|name|level|dims|openDir|opening|dr|cr|dir|closing|qty|unit|price|source|src|line"
            .split('|')
            .map(String::from)
            .collect();
    let (from, to) = bounds(c, q)?;
    let estimate = enabled(c)? && c.query_row(
        "SELECT EXISTS(SELECT 1 FROM flows) OR (? AND EXISTS(SELECT 1 FROM entries WHERE k='A'))",
        [aux], |r| r.get::<_,bool>(0))?;
    let mut accounts = Accounts::new();
    let mut periods = BTreeSet::new();
    let dim = if aux { "dims" } else { "''" };
    let types = if aux { &aux_flows(c)? } else { "k='J'" };
    let kind = if aux { "H" } else { "B" };
    let end = if to % 100 == 12 { to + 87 } else { to };
    let start = if estimate { 0 } else { from / 100 * 100 + 1 };
    let until = if estimate { to / 100 * 100 + 99 } else { end };
    let mut cond = format!("p BETWEEN {start} AND {until}");
    if !estimate || aux {
        cond.push_str(&format!(
            " AND substr(code,1,length({0}))={0}",
            quote(&q.code)
        ));
    }
    if aux {
        if !q.raw_period.is_empty() {
            cond.push_str(&format!(" AND rawp={}", quote(&q.raw_period)))
        }
        if let Some(keys) = &q.adjustments_raw {
            cond.push_str(&format!(
                " AND (p%100<=12 OR rawp IN ({}))",
                keys.iter().map(|k| quote(k)).collect::<Vec<_>>().join(",")
            ))
        }
    }
    let selected = |ds: &str| q.matches_aux(ds) && (!aux || q.matches_dims(ds));
    let mut anchored = BTreeSet::new();
    if aux && estimate && !q.dim_filters.is_empty() {
        for row in super::audit::sets(c,&format!("SELECT DISTINCT code,p/100 FROM entries WHERE k='B' AND {cond} AND cover>=0 AND coalesce(opening,closing) IS NOT NULL"))? {
            anchored.insert((row[0].clone(),row[1].parse::<i64>()?));
        }
    }
    let mut index = AuxIndex::default();
    let skip = if aux {
        format!(" AND NOT {}", aux_subtotal("entries"))
    } else {
        String::new()
    };
    let mut stmt=c.prepare(&format!("SELECT code,{dim},p,name,opening,closing,dr,cr,firstp,cover,src,line,qty,unit,price,rawp,included FROM entries h WHERE k='{kind}' AND {cond}{skip} ORDER BY (cover>=0) DESC,(firstp={from}) DESC,(firstp=p) DESC,id"))?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let key: (String, String) = (r.get(0)?, r.get(1)?);
        let p: i64 = r.get(2)?;
        if aux && r.get::<_, i64>(9)? >= 0 {
            anchored.insert((key.0.clone(), p / 100));
            index.insert(p / 100, &key.0, &key.1);
        }
        let rawp: String = r.get(15)?;
        let a = accounts.entry(key).or_default();
        a.name = r.get(3)?;
        let x = a.points.entry((p, rawp.clone())).or_default();
        if x.b {
            anyhow::ensure!(
                x.first != r.get::<_, i64>(8)?,
                "{rawp} 期科目 {} 存在重复余额，请核实原表后重新导入",
                r.get::<_, String>(0)?
            );
            continue;
        }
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
    if aux {
        index.remove_subtotals(&mut accounts);
    }
    let sql = if aux {
        let dim = super::audit::effective("entries");
        format!("SELECT code,{dim},p,name,sum(dr),sum(cr),min(src),min(line),sum(CAST(qty AS REAL)),min(unit),max(unit),rawp FROM entries WHERE {types} AND {cond} GROUP BY code,{dim},rawp")
    } else {
        format!(
            "SELECT code,'',p,name,dr,cr,src,line,qty,min_unit,max_unit,rawp FROM flows WHERE {cond}"
        )
    };
    let mut stmt = c.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let mut key: (String, String) = (r.get(0)?, r.get(1)?);
        let p: i64 = r.get(2)?;
        if aux
            && !accounts
                .get(&key)
                .is_some_and(|a| a.points.iter().any(|((m, _), x)| x.b && m / 100 == p / 100))
        {
            if let Some(parent) = index.resolve(p / 100, &key.0, &key.1) {
                if selected(parent) || !selected(&key.1) {
                    key.1 = parent.to_owned();
                } else if q.page == "辅助展开" {
                    let a = accounts
                        .get_mut(&(key.0.clone(), parent.to_owned()))
                        .unwrap();
                    for ((m, _), x) in &mut a.points {
                        if x.first <= p && p <= *m {
                            x.assigned = true;
                        }
                    }
                }
            }
        }
        let period = (p, r.get::<_, String>(11)?);
        periods.insert(period.clone());
        let a = accounts.entry(key).or_default();
        if a.name.is_empty() {
            a.name = r.get(3)?
        }
        let x = a.points.entry(period).or_default();
        x.dr =
            x.dr.checked_add(r.get::<_, Option<i64>>(4)?.unwrap_or(0))
                .context("科目汇总金额超限")?;
        x.cr =
            x.cr.checked_add(r.get::<_, Option<i64>>(5)?.unwrap_or(0))
                .context("科目汇总金额超限")?;
        if !x.b {
            x.src = r.get(6)?;
            x.line = r.get(7)?;
            x.qty += r.get::<_, f64>(8)?;
            let unit: String = r.get(9)?;
            if x.j && x.unit != unit || unit != r.get::<_, String>(10)? {
                x.unit = "混合".into()
            } else {
                x.unit = unit;
            }
        }
        x.j = true;
    }
    if q.page == "辅助展开" {
        // 已逐笔分到目标维度的部分只在分项列示，未挂部分仍按凭证单列。
        for a in accounts.values_mut() {
            for x in a.points.values_mut().filter(|x| x.assigned) {
                x.has_flow = false;
                x.j = true;
            }
        }
    }
    if aux && !index.0.is_empty() {
        let mut covered = Vec::new();
        for ((code, dims), a) in &accounts {
            if !a.points.values().any(|x| x.j && !x.b) {
                continue;
            }
            let keys = index.covered(&accounts, code, dims, a, (from, to));
            if !keys.is_empty() {
                covered.push(((code.clone(), dims.clone()), keys));
            }
        }
        for (key, keys) in covered {
            if let Some(a) = accounts.get_mut(&key) {
                a.points.retain(|p, x| x.b || keys.get(p) != Some(&true));
                a.flow_only = !a.points.values().any(|x| x.b) && keys.values().any(|hide| !hide);
            }
        }
        accounts.retain(|_, a| !a.points.is_empty());
    }
    for r in super::audit::sets(
        c,
        &format!(
            "SELECT DISTINCT p,rawp FROM flows WHERE p BETWEEN {} AND {end}",
            start
        ),
    )? {
        periods.insert((r[0].parse()?, r[1].clone()));
    }
    if estimate {
        accounts.retain(|_, a| {
            a.points
                .iter()
                .any(|((p, _), x)| *p <= end || x.b && x.cover >= 0)
                || !aux && retained(&a.name)
        });
        if !aux {
            // 只借用以后年度已有的未分配利润编码，不引入未来发生额。
            if periods.first().is_some_and(|k| k.0 / 100 < to / 100)
                && !accounts.values().any(|a| retained(&a.name))
            {
                let mut later=c.prepare("SELECT code,name FROM flows WHERE p>? AND (name LIKE '%未分配利润%' OR name LIKE '%未分配收益%' OR name LIKE '%非限定性净资产%') ORDER BY length(code) DESC,p")?;
                let mut rows = later.query([until])?;
                while let Some(r) = rows.next()? {
                    let name: String = r.get(1)?;
                    if retained(&name) {
                        accounts
                            .entry((r.get(0)?, String::new()))
                            .or_insert_with(|| Account {
                                name,
                                ..Default::default()
                            });
                        break;
                    }
                }
            }
            add_parents(&mut accounts);
        }
    }
    // 上级已有原表数时仅补充分录汇总，不能再加下级余额。
    if !aux {
        let mut stack: Vec<String> = vec![];
        let mut sums: BTreeMap<(String, (i64, String)), (i64, i64)> = BTreeMap::new();
        let mut children: BTreeMap<String, Vec<_>> = BTreeMap::new();
        for ((code, _), a) in &accounts {
            while stack.last().is_some_and(|s| !code.starts_with(s)) {
                stack.pop();
            }
            if estimate {
                if let Some(parent) = stack.last() {
                    children
                        .entry(parent.clone())
                        .or_default()
                        .push((code.clone(), String::new()));
                }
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
        for (code, keys) in children {
            let a = accounts.get_mut(&(code, String::new())).unwrap();
            if !a.points.values().any(|x| x.j) {
                a.children = keys;
            }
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
    let mut controls = BTreeMap::<(String, String), Vec<(String, i64, i64, Option<i64>)>>::new();
    for r in super::audit::sets(c,&format!("SELECT code,coalesce(json_extract(evidence,'$.dims'),''),item,p,json_extract(evidence,'$.from'),json_extract(evidence,'$.verifiedOpening'),json_extract(evidence,'$.cover'),json_extract(evidence,'$.included') FROM issues WHERE p BETWEEN {start} AND {until} AND item IN ('年初冲突','年初依据','期末冲突','红冲归零') AND json_extract(evidence,'$.kind')='{kind}'"))?{
        let key=(r[0].clone(),r[1].clone());
        let p=r[3].parse()?;
        let first=r[4].parse()?;
        let Some(a)=accounts.get_mut(&key) else {continue};
        let mut value=r[5].parse().ok();
        if r[2]=="期末冲突" {
            let x=a.points.entry(normal(p)).or_default();
            x.conflict=true;
            x.close=None;
            continue;
        }
        if r[2]=="红冲归零" && from==first && to==p {
            let cover:i64=r[6].parse()?;
            let included:BTreeSet<String>=serde_json::from_str(&r[7])?;
            let mut net=0i128;
            for ((m,raw),x) in a.points.range(normal(p+1)..normal(end+1)) {
                if !included.contains(raw) && !(*m<=cover && *raw==m.to_string()) {
                    net+=i128::from(x.dr)-i128::from(x.cr);
                }
            }
            value=Some(net.try_into().context("调整期余额超限")?);
        }
        controls.entry(key).or_default().push((r[2].clone(),p,first,value));
    }
    if estimate {
        roll(&mut accounts, &periods, from, to, aux)?;
    }
    let mut parents: Vec<(String, String)> = vec![];
    let mut result = vec![];
    let names = if q.full && !aux && from / 100 == to / 100 && until % 100 < 12 {
        AccountNames::load(c, to / 100)?
    } else {
        AccountNames::default()
    };
    let mut itemized = BTreeSet::new();
    if for_moves {
        for ((code, _), a) in &accounts {
            if a.points
                .values()
                .any(|x| x.b && x.cover >= 0 && (x.open.is_some() || x.close.is_some()))
            {
                itemized.insert(code);
            }
        }
    }
    for ((code, ds), a) in &accounts {
        while parents
            .last()
            .is_some_and(|(s, _)| !code.starts_with(s) || code == s)
        {
            parents.pop();
        }
        let level = parents.len() + 1;
        let full = names.full(code, &a.name).unwrap_or_else(|| {
            parents
                .iter()
                .take_while(|(_, n)| !estimate || n.is_empty() || !a.name.starts_with(n))
                .map(|(_, n)| n.as_str())
                .chain([a.name.as_str()])
                .collect::<Vec<_>>()
                .join("/")
        });
        let visible = parents.iter().all(|(s, _)| q.expand.contains(s))
            || level <= q.level.max(1)
            || !q.search.is_empty()
            || !q.code.is_empty()
            || aux;
        parents.push((code.clone(), a.name.clone()));
        if q.exact_code && !q.code.is_empty() && code != &q.code
            || !visible
            || estimate && !code.starts_with(&q.code)
            || !(code.contains(&q.search) || full.contains(&q.search))
            || !selected(ds) && q.page != "辅助展开"
        {
            continue;
        }
        // 分户以覆盖年度内的有效原表为准。较粗分户、其他对象及科目期初均不能分给新增标签。
        if aux
            && !q.dim_filters.is_empty()
            && !a.points.iter().any(|((p, _), x)| {
                month(*p) <= to
                    && (month(*p) >= from
                        || x.b && x.cover >= 0 && *p / 100 == from / 100 && x.close.is_some())
            })
        {
            continue;
        }
        let unsupported = |year: i64| {
            aux && !q.dim_filters.is_empty()
                && (anchored.contains(&(code.clone(), year))
                    || !a.points.keys().any(|(p, _)| p / 100 == year))
                && !a.points.iter().any(|((p, _), x)| {
                    p / 100 == year
                        && x.b
                        && x.cover >= 0
                        && (x.open.is_some() || x.close.is_some())
                })
        };
        let (mut open, mut close, mut label) = if a.flow_only {
            (None, None, String::from("余额见辅助分项，发生额按凭证列示"))
        } else {
            let (open, open_label) = amount_at(&accounts, a, &periods, from - 1, estimate, true)?;
            let (close, mut label) = amount_at(&accounts, a, &periods, to, estimate, false)?;
            if estimate && open_label.contains(SOURCE) && !label.contains(SOURCE) {
                label.push_str(&format!(" · 期初{open_label}"));
            }
            (open, close, label)
        };
        if let Some(items) = controls.get(&(code.clone(), ds.clone())) {
            for (item, p, f, verified) in items {
                match item.as_str() {
                    "红冲归零" if from == *f && to == *p => {
                        open = Some(0);
                        close = *verified;
                        label = "独立上级原表四项核平，红冲归零".into();
                        if close != Some(0) {
                            label.push_str("后追加未覆盖调整期");
                        }
                    }
                    "年初冲突" | "年初依据" if from == *f => {
                        open = *verified;
                        if open.is_none() {
                            label.push_str(" · 年初依据待核");
                        }
                    }
                    _ => {}
                }
            }
        }
        if unsupported(from / 100)
            || aux
                && !q.dim_filters.is_empty()
                && a.points
                    .values()
                    .any(|x| x.b && x.first == from && x.open.is_none() && x.cover >= 0)
        {
            open = None;
        }
        if unsupported(to / 100)
            || aux
                && !q.dim_filters.is_empty()
                && a.points
                    .get(&normal(to))
                    .is_some_and(|x| x.b && x.close.is_none() && x.cover >= 0)
        {
            close = None;
        }
        if aux && (open.is_none() || close.is_none()) {
            label.push_str(" · 原账缺少对应分户余额依据");
        }
        let adjusted = end > to
            && periods
                .range(normal(to + 1)..normal(end + 1))
                .next()
                .is_some();
        if adjusted && !label.contains("含调整期数据") {
            label.push_str(" · 含调整期数据")
        }
        let (mut dr, mut cr) = (0i64, 0i64);
        let mut available = estimate
            && (!aux || q.dim_filters.is_empty())
            && !a
                .points
                .iter()
                .any(|((p, _), x)| x.b && x.first <= to && month(*p) >= from);
        let mut qty = 0.;
        let mut units = BTreeSet::new();
        // 跨年查询可直接采用完全落入范围的各年累计表，已覆盖月份不能再加凭证。
        let mut cumulative = BTreeMap::new();
        if aux && from / 100 != to / 100 {
            for ((p, _), x) in &a.points {
                if x.has_flow
                    && x.first >= from
                    && x.first < *p
                    && x.first / 100 == p / 100
                    && *p <= to
                    && p % 100 <= 12
                    && x.cover > 0
                {
                    cumulative.insert(p / 100, (*p, x));
                }
            }
        }
        let mut price = String::new();
        let (mut src, mut line) = (0, 0);
        for ((p, key), x) in &a.points {
            let p = *p;
            if month(p) < from || month(p) > to {
                continue;
            }
            if let Some(&(last, b)) = cumulative.get(&(p / 100)) {
                if p >= b.first && (p <= last || p % 100 > 12 && b.covers(p, key)) {
                    if p == last {
                        dr = dr.checked_add(b.d).context("科目汇总金额超限")?;
                        cr = cr.checked_add(b.t).context("科目汇总金额超限")?;
                        available = true;
                        src = b.src;
                        line = b.line;
                    }
                    continue;
                }
            }
            if p % 100 > 12
                && a.points.get(&normal(p / 100 * 100 + 12)).is_some_and(|b| {
                    b.has_flow && !b.j && b.first == p / 100 * 100 + 12 && b.covers(p, key)
                })
            {
                continue;
            }
            if x.j {
                if x.has_flow
                    && x.first == p
                    && x.cover >= 0
                    && !adjusted
                    && (x.d, x.t) != (x.dr, x.cr)
                {
                    label.push_str(&format!(" · {p} 账表发生额不符待核"));
                }
                // 同一个月不因查询起止改变而切换来源。调整期另按覆盖清单去重。
                let (d, t) = if x.has_flow && x.first == p && x.cover >= 0 && !(adjusted && p == to)
                {
                    (x.d, x.t)
                } else {
                    (x.dr, x.cr)
                };
                dr = dr.checked_add(d).context("科目汇总金额超限")?;
                cr = cr.checked_add(t).context("科目汇总金额超限")?;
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
            src = x.src;
            line = x.line;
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
        if aux && !q.dim_filters.is_empty() {
            if !available
                && open.is_none()
                && close.is_none()
                && !a
                    .points
                    .iter()
                    .any(|((p, _), _)| month(*p) >= from && month(*p) <= to)
            {
                continue;
            }
            // 只加有依据的发生额。跨期缺口不把其他期间的已知数抹掉。
            let mut covered = BTreeSet::new();
            for ((p, _), x) in &a.points {
                if x.j {
                    covered.insert(month(*p));
                }
                if x.has_flow
                    && x.cover >= 0
                    && x.first >= from
                    && *p <= to
                    && x.first / 100 == p / 100
                    && (x.first == *p
                        || (x.first == from && *p == to)
                        || cumulative
                            .get(&(p / 100))
                            .is_some_and(|(last, _)| last == p))
                {
                    covered.extend(x.first..=month(*p));
                }
            }
            let expected = (to / 100 - from / 100) * 12 + to % 100 - from % 100 + 1;
            if !available || from > to || (covered.range(from..=to).count() as i64) < expected {
                label.push_str(" · 发生额资料不全");
                table.incomplete_flows.insert((code.clone(), ds.clone()));
            }
        }
        // 余额只取决于时点。不能因单查当月看不到以前的红冲，就把其他客户全部挂起。
        // 只跳过有分户原表时的纯发生额行；原表缺值、科目差额仍由重分类核对。
        if for_moves && itemized.contains(code) && open.is_none() && close.is_none() {
            let movement = a.points.values().try_fold((0i128, 0i128), |(dr, cr), x| {
                (x.j && !x.b).then_some((dr + i128::from(x.dr), cr + i128::from(x.cr)))
            });
            if a.flow_only || movement == Some((0, 0)) {
                continue;
            }
        }
        if q.zero && close == Some(0)
            || q.idle && dr == 0 && cr == 0
            || q.hide_all_zero && available && (open, dr, cr, close) == (Some(0), 0, 0, Some(0))
        {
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

fn totals(rows: &[Vec<String>]) -> Result<Value> {
    let mut sums = [0i64; 6];
    let mut complete = !rows.is_empty();
    let mut parents = Vec::<usize>::new();
    let mut children = BTreeMap::<usize, Amounts>::new();
    let mut leaf = Amounts::default();
    for (i, r) in rows.iter().enumerate() {
        let amount = Amounts::read(r)?;
        complete &= amount.0.iter().all(Option::is_some);
        while parents
            .last()
            .is_some_and(|&j| !r[0].starts_with(&rows[j][0]))
        {
            parents.pop();
        }
        if !rows.get(i + 1).is_some_and(|x| x[0].starts_with(&r[0])) {
            leaf.add(amount, false)?;
        }
        let parent = parents.last().copied();
        parents.push(i);
        if let Some(j) = parent {
            children.entry(j).or_default().add(amount, false)?;
            continue;
        }
        let [a, dr, cr, b] = amount.0.map(Option::unwrap_or_default);
        for (s, x) in sums
            .iter_mut()
            .zip([a.max(0), -a.min(0), dr, cr, b.max(0), -b.min(0)])
        {
            *s = s.checked_add(x).context("全账合计超限")?;
        }
    }
    let mut diffs = Vec::new();
    for (i, total) in children {
        let mut delta = Amounts::read(&rows[i])?;
        delta.add(total, true)?;
        if delta.0 != [Some(0); 4] {
            let mut v = delta.data(&rows[i][1]);
            v["code"] = json!(rows[i][0]);
            diffs.push(v);
        }
    }
    let [open, dr, cr, end] = leaf.0;
    let reason = if !complete {
        "资料不完整"
    } else if !diffs.is_empty() {
        "上下级科目金额不一致"
    } else if open != Some(0) || end != Some(0) || dr != cr {
        "末级科目借贷不平"
    } else {
        ""
    };
    let balanced = reason.is_empty();
    let [a, b, d, h, e, f] = sums.map(money);
    Ok(
        json!({"openingDr":a,"openingCr":b,"dr":d,"cr":h,"closingDr":e,"closingCr":f,"complete":complete,"balanced":complete.then_some(balanced),"parentChildDiff":diffs,"balanceReason":reason}),
    )
}
fn catalog(c: &Connection, code: &str) -> Result<BTreeMap<String, Value>> {
    let mut map = BTreeMap::<String, (String, BTreeSet<String>)>::new();
    let mut unknown = BTreeSet::new();
    let mut st = c.prepare(&format!(
        "SELECT DISTINCT code,name,dims,main='待核' FROM entries WHERE dims!='' {}",
        if code.is_empty() {
            String::new()
        } else {
            format!("AND code={}", quote(code))
        }
    ))?;
    let mut rs = st.query([])?;
    while let Some(r) = rs.next()? {
        let code: String = r.get(0)?;
        let raw: String = r.get(2)?;
        if r.get::<_, Option<bool>>(3)?.unwrap_or(false)
            || raw
                .split('；')
                .any(|x| x.starts_with("未拆分:") || x.starts_with("原文未拆分:"))
        {
            unknown.insert(code.clone());
        }
        let item = map.entry(code).or_insert((r.get(1)?, BTreeSet::new()));
        item.1
            .extend(dimensions(&raw).filter_map(|x| x.split_once(':').map(|(k, _)| k.to_string())));
    }
    for row in super::audit::sets(
        c,
        "SELECT substr(key,6), (SELECT name FROM entries WHERE k='J' AND code=substr(config.key,6) LIMIT 1) FROM config WHERE key LIKE 'rule:%' AND value<>''",
    )? {
        map.entry(row[0].clone()).or_insert_with(||(row[1].clone(),BTreeSet::new()));
    }
    let mut out = BTreeMap::new();
    for (code, (name, dims)) in map {
        let rule = super::setting(c, &format!("rule:{code}"))?;
        let keys = dims
            .iter()
            .map(|x| format!("{x}:{x}"))
            .collect::<Vec<_>>()
            .join("；");
        let auto = crate::importer::parse::primary(&code, &name, &keys, "", dims.len()).0;
        let status = if !rule.is_empty() && dims.contains(&rule) {
            "已指定"
        } else if !rule.is_empty() || auto == "待核" || auto.is_empty() || unknown.contains(&code)
        {
            "待核"
        } else {
            "自动"
        };
        out.insert(
            code.clone(),
            json!({"code":code,"name":name,"dims":dims,"auto":auto,"rule":rule,"status":status,"hasAux":!dims.is_empty()||unknown.contains(&code)}),
        );
    }
    Ok(out)
}
pub fn multi_dim_accounts(c: &Connection) -> Result<Value> {
    Ok(Value::Array(
        catalog(c, "")?
            .into_values()
            .filter(|v| {
                v["dims"].as_array().unwrap().len() > 1 || v["status"] == "待核" || v["rule"] != ""
            })
            .collect(),
    ))
}

pub fn view(c: &Connection, q: &Query) -> Result<Table> {
    if q.page == "辅助余额" {
        let mut t = build(c, q, true)?;
        if t.rows.iter().any(|r| r[5].is_empty() || r[9].is_empty()) {
            t.note = "部分分户缺少原账余额依据，对应余额留空".into();
        }
        if !t.incomplete_flows.is_empty() {
            t.note.push_str(" 发生额资料不全，仅列已知数");
        }
        for r in &mut t.rows {
            t.row_ids.push(json!([r[0], r[3]]).to_string());
            r[3] = super::query::clean_dims_display(&r[3]);
        }
        return Ok(t);
    }
    let all = Query {
        from: q.from,
        to: q.to,
        level: usize::MAX,
        full: q.full,
        ..Default::default()
    };
    let mut t = build(c, &all, false)?;
    let full = totals(&t.rows)?;
    let catalog = catalog(c, "")?;
    let mut parents = Vec::<String>::new();
    let mut visible = BTreeSet::new();
    let mut names = Vec::new();
    let (from, to) = bounds(c, q)?;
    let mut diffs = BTreeMap::<String, Vec<Value>>::new();
    let source = |r: &[String]| json!({"label":r[13],"src":r[14],"line":r[15]});
    anyhow::ensure!(to / 100 - from / 100 <= 9999, "年度范围无效");
    for year in from / 100 + 1..=to / 100 {
        let prev = build(
            c,
            &Query {
                from: year * 100 - 88,
                to: year * 100 - 88,
                ..all.clone()
            },
            false,
        )?
        .rows;
        let mut ends = BTreeMap::new();
        for r in prev {
            ends.insert(r[0].clone(), (signed(&r, 8)?, source(&r)));
        }
        for r in build(
            c,
            &Query {
                from: year * 100 + 1,
                to: year * 100 + 1,
                ..all.clone()
            },
            false,
        )?
        .rows
        {
            if let (Some((Some(end), prev)), Some(start)) = (ends.get(&r[0]), signed(&r, 4)?) {
                if start != *end {
                    let diff = money(start.checked_sub(*end).context("衔接差额超限")?);
                    diffs.entry(r[0].clone()).or_default().push(json!({"year":year,"prevEnd":money(*end),"nextOpen":money(start),"diff":diff,"prevSource":prev,"nextSource":source(&r)}));
                }
            }
        }
    }
    for (i, r) in t.rows.iter().enumerate() {
        let code = &r[0];
        let level = r[2].parse::<usize>()?;
        parents.truncate(level - 1);
        names.truncate(level - 1);
        names.push(r[1].as_str());
        let children = t.rows.get(i + 1).is_some_and(|x| x[0].starts_with(code));
        let show = match q.level_mode.as_str() {
            "exact" => level == q.level.max(1),
            "leaf" => !children,
            _ => {
                level <= q.level.max(1)
                    || parents.iter().all(|x| q.expand.contains(x))
                    || !q.search.is_empty()
                    || !q.code.is_empty()
            }
        };
        parents.push(code.clone());
        if !(q.search.is_empty() || code.contains(&q.search) || names.join("/").contains(&q.search))
            || !code.starts_with(&q.code)
            || q.exact_code && !q.code.is_empty() && code != &q.code
            || q.zero && signed(r, 8)? == Some(0)
            || q.idle && val(&r[6])? == 0 && val(&r[7])? == 0
            || q.hide_all_zero && Amounts::read(r)?.0 == [Some(0); 4]
        {
            continue;
        }
        if show {
            visible.insert(code.clone());
            let dims = catalog
                .get(code)
                .map(|x| x["dims"].clone())
                .unwrap_or(json!([]));
            t.row_meta.insert(json!([code,""]).to_string(),json!({"hasChildren":children,"hasAux":catalog.get(code).is_some_and(|x|x["hasAux"]==true),"auxDims":dims,"carryDiff":diffs.get(code).and_then(|v|v.last()).map(|v|&v["diff"]),"carryDiffs":diffs.remove(code).unwrap_or_default()}));
        }
    }
    t.rows.retain(|r| visible.contains(&r[0]));
    t.meta = json!({"fullTotals":full,"filteredTotals":totals(&t.rows)?});
    t.sort(q);
    Ok(t)
}
#[derive(Clone, Copy)]
pub(super) struct Amounts(pub [Option<i64>; 4]);
impl Default for Amounts {
    fn default() -> Self {
        Self([Some(0); 4])
    }
}
impl Amounts {
    fn read(r: &[String]) -> Result<Self> {
        Ok(Self([
            signed(r, 4)?,
            crate::importer::parse::amount(&r[6])?,
            crate::importer::parse::amount(&r[7])?,
            signed(r, 8)?,
        ]))
    }
    pub(super) fn add(&mut self, other: Self, subtract: bool) -> Result<()> {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a = match (*a, b) {
                (Some(x), Some(y)) => Some(
                    if subtract {
                        x.checked_sub(y)
                    } else {
                        x.checked_add(y)
                    }
                    .context("辅助合计超限")?,
                ),
                _ => None,
            };
        }
        Ok(())
    }
    fn data(self, name: &str) -> Value {
        let [opening, dr, cr, closing] = self.0.map(|x| x.map(money));
        json!({"name":name,"opening":opening,"dr":dr,"cr":cr,"closing":closing})
    }
}
fn dim_value<'a>(ds: &'a str, key: &str) -> Option<&'a str> {
    if key == "原始组合" {
        return (!ds.is_empty()).then_some(ds);
    }
    dimensions(ds)
        .filter_map(|x| x.split_once(':'))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

pub fn aux_children(c: &Connection, code: &str, from: i64, to: i64, dim_by: &str) -> Result<Value> {
    anyhow::ensure!(!code.is_empty(), "请选择科目");
    let q = Query {
        code: code.into(),
        exact_code: true,
        from,
        to,
        level: usize::MAX,
        ..Default::default()
    };
    let cat = catalog(c, code)?.remove(code).unwrap_or(json!({"dims":[]}));
    let key = if !dim_by.is_empty() {
        dim_by
    } else {
        cat["rule"]
            .as_str()
            .filter(|x| !x.is_empty())
            .or_else(|| {
                cat["auto"]
                    .as_str()
                    .filter(|x| !x.is_empty() && *x != "待核")
            })
            .unwrap_or("原始组合")
    };
    let parent = build(c, &q, false)?.rows;
    let mut detail = q.clone();
    if key != "原始组合" {
        detail.page = "辅助展开".into();
        detail.dim_filters.push((key.to_owned(), String::new()));
    }
    let mut groups = BTreeMap::<String, Amounts>::new();
    let mut unassigned = Amounts::default();
    let mut missing = false;
    for r in build(c, &detail, true)?.rows {
        let x = Amounts::read(&r)?;
        if let Some(obj) = dim_value(&r[3], key) {
            missing |= x.0[0].is_none() || x.0[3].is_none();
            groups.entry(obj.into()).or_default().add(x, false)?;
        } else {
            unassigned.add(x, false)?;
        }
    }
    let (lo, hi) = bounds(c, &q)?;
    let end = if hi % 100 == 12 { hi + 87 } else { hi };
    let mut diff = parent
        .first()
        .map(|r| Amounts::read(r))
        .transpose()?
        .unwrap_or(Amounts([None; 4]));
    let mut rows = vec![];
    let empty_account:bool=c.query_row(&format!("SELECT EXISTS(SELECT 1 FROM entries h WHERE k='H' AND code=? AND p BETWEEN ? AND ? AND dims='' AND NOT {})",aux_subtotal("entries")),rusqlite::params![code,lo/100*100,end],|r|r.get(0))?;
    for (name, x) in groups {
        diff.add(x, true)?;
        rows.push(x.data(&name));
    }
    // 只扣有分录依据的未挂金额，不能因存在未挂分录就把全部差额核销。
    let (dr,cr):(i64,i64)=c.query_row("SELECT coalesce(sum(dr),0),coalesce(sum(cr),0) FROM entries j
        WHERE k='J' AND code=? AND p BETWEEN ? AND ? AND dims=''
        AND NOT EXISTS(SELECT 1 FROM entries a WHERE a.link=j.id)
        AND NOT EXISTS(SELECT 1 FROM entries a WHERE a.v=j.v AND a.k='A' AND a.code=j.code AND a.link IS NULL)",
        rusqlite::params![code,lo,end],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if !empty_account {
        let net = dr.checked_sub(cr).context("未指定金额超限")?;
        unassigned.add(Amounts([Some(0), Some(dr), Some(cr), Some(net)]), false)?;
    }
    if missing {
        unassigned.0[0] = None;
        unassigned.0[3] = None;
    }
    diff.add(unassigned, true)?;
    let pending = diff.0.iter().flatten().any(|&n| n != 0);
    // 无未挂分录可佐证时，列出缺口但不把它当成已核平的客户明细。
    if pending && !missing && dr == 0 && cr == 0 {
        unassigned.add(diff, false)?;
    }
    let mut unspecified = unassigned.data(&format!("未指定{key}"));
    unspecified["pending"] = json!(pending);
    Ok(
        json!({"rows":rows,"dimBy":key,"unassigned":unspecified,"diff":diff.data("待核差额"),"missingBalanceReason":if missing{"无余额依据"}else{""},"dims":cat["dims"]}),
    )
}

#[derive(Default)]
struct CrossAmounts {
    sums: [Option<i64>; 6],
    missing: [bool; 3],
}
impl CrossAmounts {
    fn add(&mut self, Amounts([open, dr, cr, close]): Amounts) -> Result<()> {
        for (i, known) in [
            open.is_some(),
            dr.is_some() && cr.is_some(),
            close.is_some(),
        ]
        .into_iter()
        .enumerate()
        {
            self.missing[i] |= !known;
        }
        let debit = |n: i64| n.max(0);
        let credit = |n: i64| n.min(0);
        for (i, v) in [
            open.map(debit),
            open.map(credit),
            dr,
            cr,
            close.map(debit),
            close.map(credit),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(n) = v {
                let sum = self.sums[i].unwrap_or(0);
                self.sums[i] = Some(
                    if i == 1 || i == 5 {
                        sum.checked_sub(n)
                    } else {
                        sum.checked_add(n)
                    }
                    .context("跨科目金额超限")?,
                );
            }
        }
        Ok(())
    }
    fn data(&self) -> Value {
        let [od, oc, d, c, ed, ec] = self.sums.map(|v| v.map(money));
        let [o, f, e] = self.missing;
        json!({"openingDr":od,"openingCr":oc,"dr":d,"cr":c,"closingDr":ed,"closingCr":ec,"openingComplete":!o,"flowComplete":!f,"closingComplete":!e})
    }
}
pub fn party_cross_summary(c: &Connection, a: &Value) -> Result<Value> {
    let mut q: Query = serde_json::from_value(a.get("q").unwrap_or(a).clone())?;
    q.page = "跨科目汇总".into();
    q.code.clear();
    q.exact_code = false;
    q.level = usize::MAX;
    let key = if q.cross_dim.is_empty() {
        "@party"
    } else {
        q.cross_dim.as_str()
    };
    let party = a["party"].as_str().unwrap_or_default();
    if !q.dim_filters.iter().any(|(k, _)| k == key) {
        q.dim_filters.push((key.to_owned(), party.to_owned()));
    }
    let label = q
        .dim_filters
        .iter()
        .map(|(k, v)| {
            let name = if k == "@party" { "客商" } else { k };
            if v.is_empty() {
                name.to_owned()
            } else {
                format!("{name}:{v}")
            }
        })
        .collect::<Vec<_>>()
        .join("；");
    anyhow::ensure!(
        q.from == 0 || q.to == 0 || q.from <= q.to,
        "起始月份不能晚于截止月份"
    );
    let table = build(c, &q, true)?;
    let codes = table
        .rows
        .iter()
        .map(|r| r[0].as_str())
        .collect::<BTreeSet<_>>();
    let mut groups = BTreeMap::<&str, (&str, CrossAmounts)>::new();
    let mut total = CrossAmounts::default();
    for r in &table.rows {
        let code = r[0].as_str();
        if codes
            .range(code..)
            .nth(1)
            .is_some_and(|child| child.starts_with(code))
        {
            continue;
        }
        let amounts = Amounts::read(r)?;
        let group = &mut groups
            .entry(code)
            .or_insert_with(|| (&r[1], Default::default()))
            .1;
        group.add(amounts)?;
        if table
            .incomplete_flows
            .contains(&(r[0].clone(), r[3].clone()))
        {
            group.missing[1] = true;
            total.missing[1] = true;
        }
        total.add(amounts)?;
    }
    let rows = groups
        .into_iter()
        .map(|(code, (name, x))| {
            let mut row = x.data();
            row["name"] = json!(name);
            row["code"] = json!(code);
            row["dims"] = json!(label);
            row
        })
        .collect::<Vec<_>>();
    let mut v = total.data();
    v["totals"] = v.clone();
    v["rows"] = json!(rows);
    v["totalDr"] = v["closingDr"].clone();
    v["totalCr"] = v["closingCr"].clone();
    v["net"] = json!(total.sums[4]
        .zip(total.sums[5])
        .map(|(dr, cr)| money(dr - cr)));
    v["complete"] = json!(!total.missing[0] && !total.missing[2]);
    Ok(v)
}
