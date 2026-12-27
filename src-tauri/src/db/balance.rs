use super::query::{money, quote, Query, Table};
use anyhow::{Context, Result};
use rusqlite::Connection;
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
    carry: BTreeMap<i64, (Option<i64>, String)>,
    children: Vec<(String, String)>,
    flow_only: bool,
}
type Accounts = BTreeMap<(String, String), Account>;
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
        if x.close.is_some() && x.cover >= 0 {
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
pub(super) fn aux_flows(c: &Connection) -> Result<String> {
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
        SELECT count(*) FROM {table} d WHERE d.k='H' AND d.p=h.p AND d.rawp=h.rawp
        AND d.code=h.code AND d.src=h.src AND d.dims!=''
        HAVING count(*)>0 AND coalesce(h.opening,h.closing,h.dr,h.cr) IS NOT NULL
        AND sum(d.opening) IS h.opening AND sum(d.closing) IS h.closing
        AND coalesce(sum(d.dr),0)=coalesce(h.dr,0) AND coalesce(sum(d.cr),0)=coalesce(h.cr,0)))"
    )
}

// 按余额表实际列出的维度核对分录。保留完整标签和值，不用名称模糊匹配。
// 例如客户余额只有一条，序时账中同一客户的多个项目应汇入这一条。
fn dimensions(dims: &str) -> impl Iterator<Item = &str> {
    dims.split('；')
        .filter(|s| !s.is_empty() && !s.starts_with("未拆分:") && !s.starts_with("原文未拆分:"))
}

#[derive(Default)]
struct AuxIndex(BTreeMap<(i64, String, String), BTreeSet<String>>);
impl AuxIndex {
    fn insert(&mut self, year: i64, code: &str, dims: &str) {
        for first in dimensions(dims) {
            self.0
                .entry((year, code.into(), first.into()))
                .or_default()
                .insert(dims.into());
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
                if !dimensions(dims).all(|v| child.split('；').any(|s| s == v)) {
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
                    let hide_flow = lo == hi || (lo, hi) == range || hi < range.0 || lo > range.1;
                    for (k, _) in group {
                        *skip.entry(k.clone()).or_default() |= hide_flow;
                    }
                }
            }
        }
        skip
    }

    fn resolve(&self, year: i64, code: &str, dims: &str) -> Option<&str> {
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
    let selected = |ds: &str| {
        if q.page == "月间" {
            q.aux.split([',', '，']).any(|s| ds.contains(s))
        } else {
            q.aux.split_whitespace().all(|s| ds.contains(s))
        }
    };
    let mut index = AuxIndex::default();
    let skip = if aux {
        format!(" AND NOT {}", aux_subtotal("entries"))
    } else {
        String::new()
    };
    let mut stmt=c.prepare(&format!("SELECT code,{dim},p,name,opening,closing,dr,cr,firstp,cover,src,line,qty,unit,price,rawp,included FROM entries h WHERE k='{kind}' AND {cond}{skip} ORDER BY id"))?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let key: (String, String) = (r.get(0)?, r.get(1)?);
        let p: i64 = r.get(2)?;
        if aux && selected(&key.1) {
            index.insert(p / 100, &key.0, &key.1);
        }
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
        let mut key: (String, String) = (r.get(0)?, r.get(1)?);
        let p: i64 = r.get(2)?;
        if aux
            && !accounts
                .get(&key)
                .is_some_and(|a| a.points.iter().any(|((m, _), x)| x.b && m / 100 == p / 100))
        {
            if let Some(parent) = index.resolve(p / 100, &key.0, &key.1) {
                key.1 = parent.to_owned();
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
    if aux && !index.0.is_empty() {
        let mut covered = Vec::new();
        for ((code, dims), a) in &accounts {
            if a.points.values().any(|x| x.b) {
                continue;
            }
            let keys = index.covered(&accounts, code, dims, a, (from, to));
            if !keys.is_empty() {
                covered.push(((code.clone(), dims.clone()), keys));
            }
        }
        for (key, keys) in covered {
            if let Some(a) = accounts.get_mut(&key) {
                a.points.retain(|p, _| keys.get(p) != Some(&true));
                a.flow_only = keys.values().any(|hide| !hide);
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
        if !visible
            || estimate && !code.starts_with(&q.code)
            || !(code.contains(&q.search) || full.contains(&q.search))
            || !selected(ds)
        {
            continue;
        }
        let (open, close, mut label) = if a.flow_only {
            (None, None, String::from("余额见辅助分项，发生额按凭证列示"))
        } else {
            let (open, open_label) = amount_at(&accounts, a, &periods, from - 1, estimate, true)?;
            let (close, mut label) = amount_at(&accounts, a, &periods, to, estimate, false)?;
            if estimate && open_label.contains(SOURCE) && !label.contains(SOURCE) {
                label.push_str(&format!(" · 期初{open_label}"));
            }
            (open, close, label)
        };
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
            && !a
                .points
                .iter()
                .any(|((p, _), x)| x.b && x.first <= to && month(*p) >= from);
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
