use super::query::{money, quote, Query, Table};
use crate::importer::dims;
use crate::reports::{signed, val};
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const OPTION: &str = "无余额表按零推算";
pub(crate) const NAME_CONFLICT: &str = "科目名称冲突待核";
pub(crate) const UNLISTED_ZERO: &str = "原表未列·红冲归零（余额推算）";
pub const SOURCE: &str = "假设期初为0由序时账推算";
pub const NOTICE: &str =
    "当前启用了无余额表按期初为0推算，未提供余额表的科目由序时账跨年滚算，请结合建账时点核实期初";

// 月报和结转都可以查同年度的科目层级。只借用名称，不借用别的月份的金额。
#[derive(Default)]
pub(crate) struct AccountNames {
    balance: BTreeMap<String, Option<String>>,
    year: i64,
}
impl AccountNames {
    // 逐月还原映射使用的路径。上级异名时不能借用其他月份的名称。
    pub(crate) fn changed_paths(
        c: &Connection,
        from: i64,
        end: i64,
    ) -> Result<BTreeMap<String, BTreeMap<i64, String>>> {
        let mut stmt = c.prepare_cached(
            "SELECT code,min(p,p/100*100+12) m,min(name),max(name)
            FROM entries WHERE k IN ('B','J') AND (k='J' OR cover>=0)
            AND p BETWEEN ? AND ? AND name<>'' GROUP BY code,m",
        )?;
        let mut rows = stmt.query([from, end])?;
        let mut by_month = BTreeMap::<i64, BTreeMap<String, Option<String>>>::new();
        let mut stable = BTreeMap::<String, Option<String>>::new();
        while let Some(row) = rows.next()? {
            let code: String = row.get(0)?;
            let name: String = row.get(2)?;
            let value = (name == row.get::<_, String>(3)?).then_some(name);
            stable
                .entry(code.clone())
                .and_modify(|n| {
                    if *n != value {
                        *n = None;
                    }
                })
                .or_insert_with(|| value.clone());
            by_month.entry(row.get(1)?).or_default().insert(code, value);
        }
        let mut paths = BTreeMap::<String, BTreeMap<i64, String>>::new();
        for (p, month) in by_month {
            for (code, label) in &month {
                if stable[code].is_none() || ancestors(code).any(|k| stable.get(k) == Some(&None)) {
                    let label = label.as_deref().unwrap_or(NAME_CONFLICT);
                    let path = Self::path(code, label, false, |k| {
                        month.get(k).or_else(|| stable.get(k))
                    })
                    .unwrap_or_else(|| NAME_CONFLICT.to_owned());
                    paths.entry(code.clone()).or_default().insert(p, path);
                }
            }
        }
        Ok(paths)
    }

    pub fn load(c: &Connection, year: i64) -> Result<Self> {
        let mut stmt = c.prepare_cached(
            "SELECT code,min(name),max(name) FROM entries WHERE k='B' AND p BETWEEN ? AND ? GROUP BY code",
        )?;
        let mut balance = BTreeMap::new();
        let mut batch = stmt.query([year * 100, year * 100 + 99])?;
        while let Some(row) = batch.next()? {
            let name: String = row.get(1)?;
            let last: String = row.get(2)?;
            balance.insert(
                row.get::<_, String>(0)?,
                (name == last && !name.is_empty()).then_some(name),
            );
        }
        Ok(Self { balance, year })
    }

    pub fn full(&self, c: &Connection, code: &str, label: &str) -> Result<Option<String>> {
        let known = self.balance.get(code);
        if label.is_empty() || self.balance.is_empty() {
            return Ok(None);
        }
        if let Some(name) = known {
            // 冲突的余额表记录也占位，不能用序时账替换。
            if name.as_deref().map(crate::closing::clean) != Some(crate::closing::clean(label)) {
                return Ok(None);
            }
        } else {
            if label.trim().is_empty() {
                return Ok(None);
            }
            // 拆分会逐张调用，只按编码索引核对当年明细，避免反复汇总全年分录。
            let unique = c
                .prepare_cached(
                    "SELECT count(*)>0 AND count(name)=count(*) AND min(name)=?1 AND max(name)=?1
                 FROM entries WHERE k='J' AND code=?2 AND p BETWEEN ?3 AND ?4",
                )?
                .query_row(
                    rusqlite::params![label, code, self.year * 100, self.year * 100 + 99],
                    |row| row.get::<_, bool>(0),
                )?;
            if !unique {
                return Ok(None);
            }
        }
        Ok(
            Self::path(code, label, known.is_none(), |k| self.balance.get(k))
                .filter(|s| s != label),
        )
    }

    fn path<'a>(
        code: &str,
        label: &str,
        missing: bool,
        lookup: impl Fn(&str) -> Option<&'a Option<String>>,
    ) -> Option<String> {
        let mut parts = Vec::new();
        for prefix in ancestors(code) {
            if let Some(parent) = lookup(prefix) {
                let n = parent.as_deref()?;
                if missing && n.trim().is_empty() {
                    return None;
                }
                if !label.starts_with(n) {
                    parts.push(n);
                }
            }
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
    sides: Option<[i64; 6]>,
    multiple: bool,
    net_only: bool,
    annual: bool,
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
    members: Vec<String>,
    j: bool,
    dr: i64,
    cr: i64,
    src: i64,
    line: i64,
    qty: f64,
    missing_qty: bool,
    unit: String,
    price: String,
}
#[derive(Default)]
struct Account {
    roll_entries: bool,
    // 余额表覆盖期内的分录，含所查区间之后的月份，只用于核对边界。
    activity: BTreeMap<i64,(i128,i128)>,
    name: String,
    name_rank: Option<(bool, i64, bool)>,
    points: BTreeMap<(i64, String), Point>,
    carry: BTreeMap<i64, (Option<i64>, String)>,
    children: Vec<(String, String)>,
    flow_only: bool,
    inactive: BTreeSet<i64>,
    child_adjustments: BTreeSet<i64>,
}
impl Account {
    // 同一对象只取起止时点。完整的原始双方余额不能被净额覆盖，
    // 若原表合并了多笔相抵项目，期间有变动时不能倒猜借贷各是多少。
    fn sides(&self, period: i64, opening: bool, net: Option<i64>,
        periods: &BTreeSet<(i64,String)>) -> Option<[i64; 2]> {
        let n=net?;
        let cut=period-i64::from(opening);
        let mut uncertain=false;
        for ((p,_),x) in &self.points {
            if !x.b || x.cover<0 || x.first>period || *p<period {continue;}
            let Some([od,oc,dr,cr,ed,ec])=x.sides else {
                uncertain |= x.net_only;
                continue;
            };
            let start=od.checked_sub(oc);
            let end=ed.checked_sub(ec);
            if opening && x.first==period && net.is_some() && start==net { return Some([od,oc]); }
            if !opening && *p==period && net.is_some() && end==net { return Some([ed,ec]); }
            // 借贷分开核平。只沿没有发生且逐月有资料的一侧承接，不用相等的净额猜方向。
            let flows=self.activity.range(x.first..=*p).fold((0,0),|(d,c),(_,v)|(d+v.0,c+v.1));
            if flows==(i128::from(dr),i128::from(cr)) && !x.conflict && !x.assigned
                && x.first/100==*p/100 && *p%100<=12 && x.included.is_empty() && x.cover<=*p
                && self.inactive.range(x.first..=*p).next().is_none() {
                let quiet=|lo,hi| (lo..=hi).all(|m| periods.contains(&normal(m)) && !self.activity.contains_key(&m));
                let left=start==net && quiet(x.first,cut);
                let right=end==net && quiet(cut+1,*p);
                if left && right && [od,oc]!=[ed,ec] {return None;}
                if left {return Some([od,oc]);}
                if right {return Some([ed,ec]);}
            }
            uncertain |= x.multiple || od!=0 && oc!=0 || ed!=0 && ec!=0 ||
                [od,oc,ed,ec].iter().any(|v| *v<0);
        }
        if uncertain {None} else {Some([n.max(0),n.min(0).checked_neg()?])}
    }

    fn next_activity(&self, p: i64) -> i64 {
        let end = p / 100 * 100 + 13;
        self.points
            .range(normal(p + 1)..normal(end))
            .find(|(_, x)| x.b && x.cover >= 0 || x.j)
            .map_or(end, |(period, _)| period.0)
    }

    fn has_adjustments(&self, year: i64) -> bool {
        self.child_adjustments.contains(&year)
            || self
                .points
                .range((year * 100 + 13, String::new())..(year * 100 + 100, String::new()))
                .any(|((p, _), x)| x.adjustment(*p).is_some())
    }
    fn record_name(&mut self, name: String, p: i64, end: i64, valid: bool, balance: bool) {
        if name.trim().is_empty() {
            return;
        }
        // 优先截止时点前最近的有效名称，同期以原表为准。倒推用的未来记录只作兜底。
        let rank = Some((valid, if p <= end { p } else { -p }, balance));
        if rank > self.name_rank {
            self.name_rank = rank;
            self.name = name;
        } else if rank == self.name_rank && self.name != name {
            self.name = NAME_CONFLICT.into();
        }
    }
}
type Accounts = BTreeMap<(String, String), Account>;

#[derive(Default)]
struct AuxCoverage {
    inactive: BTreeSet<i64>,
    month_end: BTreeSet<i64>,
    remove: BTreeMap<(i64, String), Option<(String, String)>>,
    members: BTreeSet<(i64, String)>,
    transferred: BTreeSet<(i64, String)>,
    flow_only: bool,
    covered_open: bool,
    covered_close: bool,
    conflict: bool,
    missing_detail: bool,
}

impl AuxCoverage {
    // 新分户不得用承接期初倒推已有原分户依据的月份。
    fn begin(&mut self, account: &Account, start: i64) {
        let jan = start / 100 * 100 + 1;
        let first = account
            .points
            .range(normal(jan)..normal(start))
            .find(|(p, _)| !self.remove.contains_key(p))
            .map_or(start, |(p, _)| p.0);
        self.inactive.extend(jan..first);
    }
}
// 部分旧表在三位一级科目前列两位分类小计。只有明确标为上级、至少两行且借贷均核平才作表头。
pub(crate) fn summary_label(code: &str, name: &str) -> bool {
    code.len() == 2 && code.bytes().all(|b| b.is_ascii_digit()) && name == "上级"
}
pub(crate) fn summary_member(label: &str, code: &str) -> bool {
    code.len() == 3 && code.starts_with(label) && code.bytes().all(|b| b.is_ascii_digit())
}

// 调整取证和下级汇总仅接受完整分隔段或两位一级的数字编码。
pub(crate) fn is_child_code(parent: &str, code: &str) -> bool {
    let Some(suffix) = code.strip_prefix(parent) else {
        return false;
    };
    if code.contains(['.', '-']) {
        let mut parts = code.split(['.', '-']);
        let first = parts.next().unwrap_or_default();
        !first.is_empty() && !parts.any(str::is_empty)
            && (suffix.starts_with(['.', '-']) || is_child_code(parent, first))
    } else {
        parent.len() >= 3
            && !suffix.is_empty()
            && suffix.len() % 2 == 0
            && code.bytes().all(|b| b.is_ascii_digit())
    }
}
pub(crate) const CHILD_SQL: &str =
    "j.code>b.code AND j.code<b.code||char(1114111) AND is_child_code(b.code,j.code)";
// 10020 可能排在 1002 和 100201 中间，不能只看相邻行。
pub(crate) fn ancestors(code: &str) -> impl DoubleEndedIterator<Item = &str> + Clone {
    code.char_indices()
        .map(|(i, _)| &code[..i])
        .filter(move |s| is_child_code(s, code))
}

pub(crate) fn parents<'a>(codes: impl Iterator<Item = &'a str>) -> BTreeSet<&'a str> {
    codes.flat_map(ancestors).collect()
}

// 键为不能再次计入末级合计的科目，值为直接下级合计，供上下级核对使用。
pub(super) fn non_leaves<'a>(
    balances: &BTreeMap<String, Amounts>,
    summaries: impl IntoIterator<Item = &'a String>,
) -> Result<BTreeMap<String, Amounts>> {
    let mut result = BTreeMap::<String, Amounts>::new();
    for (code, &amount) in balances {
        if let Some(parent) = ancestors(code).rev().find(|s| balances.contains_key(*s)) {
            result
                .entry(parent.to_owned())
                .or_default()
                .add(amount, false)?;
        }
    }
    for code in summaries {
        if !balances.contains_key(code) {
            continue;
        }
        let mut sum = Amounts::default();
        let mut n = 0;
        for (_, &amount) in balances.iter().filter(|(k, _)| summary_member(code, k)) {
            sum.add(amount, false)?;
            n += 1;
        }
        if n >= 2 && balances[code].0 == sum.0 {
            result.insert(code.clone(), sum);
        }
    }
    Ok(result)
}

pub(crate) fn code_filter(q: &Query) -> String {
    let code = quote(&q.code);
    if q.code.is_empty() {
        "1".into()
    } else if q.exact_code {
        format!("code={code}")
    } else {
        format!("(code={code} OR (code>{code} AND code<{code}||char(1114111) AND is_child_code({code},code)))")
    }
}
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
        UNION ALL SELECT start,p FROM ({BALANCE_PERIODS})) WHERE p>0"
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
    fn matches_flow(&self, d: i128, t: i128) -> bool {
        if self.has_flow {
            (d, t) == (i128::from(self.d), i128::from(self.t))
        } else {
            self.open
                .zip(self.close)
                .is_some_and(|(open, close)| i128::from(open) + d - t == i128::from(close))
        }
    }

    fn adjustment(&self, p: i64) -> Option<(i64, i64)> {
        if self.j {
            Some((self.dr, self.cr))
        } else if !self.b || self.cover < 0 || self.first != p {
            None
        } else if self.has_flow {
            Some((self.d, self.t))
        } else {
            // 只有期初期末时可算净变动，不能据此填列借贷发生额。
            self.close.zip(self.open)
        }
    }

    fn covers(&self, p: i64, key: &str) -> bool {
        self.included.contains(key) || (p <= self.cover && key == p.to_string())
    }
}
fn normal(p: i64) -> (i64, String) {
    (p, p.to_string())
}

fn closing(
    a: &Account,
    inactive: &BTreeSet<i64>,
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
    if let Some((&start, carry)) = a.carry.range(y..=end).next_back() {
        at = start;
        (base, label) = carry.clone();
    }
    let mut anchored = false;
    // 承接只清掉截至交接时的余额。之后的普通分录、年末调整仍从零滚入。
    if let Some(&reset) = inactive.range(y..=end).next_back() {
        base = Some(0);
        at = reset;
        anchored = true;
        label = "余额已由其他分户承接".into();
    }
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
            label = if x.annual {
                format!("{}年度期初", p / 100)
            } else {
                format!("{p} 期初")
            }
        }
        if p > end || p < at || inactive.contains(&p) {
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
            label = if x.annual {
                format!("{}年度余额表", p / 100)
            } else {
                format!("{p} 余额表")
            }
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
        if !estimate && !a.roll_entries && !periods.contains(&key) {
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
        if (!estimate && !a.roll_entries) || a.points.get(&key).is_some_and(|x| x.j) {
            added.push(key.1);
        }
    }
    let mut adjusted = false;
    if end % 100 == 12 {
        let dec = a.points.get(&normal(end)).filter(|x| x.b);
        adjusted = dec.is_some_and(|x| x.cover > end || !x.included.is_empty());
        if a.has_adjustments(end / 100)
            && dec.is_some_and(|x| x.cover == 0 && x.included.is_empty())
        {
            return (None, "调整期覆盖待核 · 含调整期数据".into());
        }
        for (key, x) in a.points.range(normal(end + 1)..normal(y + 100)) {
            let Some((dr, cr)) = x.adjustment(key.0) else {
                continue;
            };
            adjusted = true;
            if dec.is_some_and(|x| at == end && x.covers(key.0, &key.1)) {
                continue;
            }
            base = base.and_then(|v| {
                (i128::from(v) + i128::from(dr) - i128::from(cr))
                    .try_into()
                    .ok()
            });
            added.push(key.1.clone());
        }
    }
    if !added.is_empty() && base.is_some() && (!estimate || anchored) {
        label.push_str(&format!(
            " · 由序时账推算，基准 {at}，追加 {}",
            added.join("、")
        ));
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
        return Ok(closing(a, &a.inactive, periods, end, estimate));
    }
    let mut total = 0i64;
    let mut source = "下级余额汇总".to_owned();
    for child in &a.children {
        let (value, label) =
            amount_at(accounts, &accounts[child], periods, end, estimate, opening)?;
        let Some(n) = value else {
            return Ok((None, label));
        };
        total = total.checked_add(n).context("下级余额汇总超限")?;
        if label.contains(SOURCE) && !source.contains(SOURCE) {
            source = format!("{SOURCE} · {source}");
        }
        for note in [
            UNLISTED_ZERO,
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

fn original_parent<'a>(
    code: &'a str,
    top: &'a str,
    level: Option<usize>,
    levels: &BTreeMap<String, usize>,
) -> Option<&'a str> {
    if level == Some(1) {
        return None;
    }
    code.char_indices()
        .rev()
        .map(|(i, _)| &code[..i])
        .find(|s| {
            levels.get(*s).is_some_and(|n| match level {
                Some(m) => *n < m,
                None => is_child_code(s, code),
            })
        })
        .or_else(|| levels.contains_key(top).then_some(top))
}

// 班福只使用实际目录。原表级次优先，空父码表示原表明确列为一级。
pub(crate) fn journal_names(
    c: &Connection,
) -> Result<(BTreeMap<String, String>, BTreeMap<String, String>)> {
    let mut names = BTreeMap::new();
    let mut stmt = c.prepare("SELECT code,name,max(p) FROM flows GROUP BY code")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        names.insert(row.get::<_, String>(0)?, row.get(1)?);
    }
    let mut levels = BTreeMap::new();
    let mut parents = BTreeMap::new();
    let mut stmt = c.prepare("SELECT code,name,extra,top_code,max(p),parent_code,parent_state FROM entries WHERE k='B' GROUP BY code ORDER BY code")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let code: String = row.get(0)?;
        let name: String = row.get(1)?;
        if !name.is_empty() || !names.contains_key(&code) {
            names.insert(code.clone(), name);
        }
        let level = row
            .get::<_, Option<String>>(2)?
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| *n > 0);
        let top = row.get::<_, Option<String>>(3)?.unwrap_or_default();
        if let Some(p)=row.get::<_,Option<String>>(5)?{
            if row.get::<_,String>(6)?!="未知"{parents.insert(code.clone(),p);}
            levels.insert(code,level.unwrap_or(0));
            continue;
        }
        let parent = original_parent(&code, &top, level, &levels);
        if level == Some(1) || parent.is_some() {
            parents.insert(code.clone(), parent.unwrap_or("").to_owned());
        }
        let depth = level.unwrap_or_else(|| parent.map_or(1, |p| levels[p] + 1));
        levels.insert(code, depth);
    }
    Ok((names, parents))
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
        if prefixes.is_empty()
            && code.len() > 4
            && code.len() % 2 == 0
            && code.bytes().all(|b| b.is_ascii_digit())
        {
            prefixes.extend((4..code.len()).step_by(2));
        }
        for i in prefixes {
            let key = (code[..i].to_owned(), String::new());
            let name = names.next().unwrap_or("");
            if is_child_code(&key.0, code) && !accounts.contains_key(&key) {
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

// 快速保存只查当年科目和名称，按余额查询相同的时点与上级路径校验。
pub(crate) fn mapping_names<'a>(
    c: &Connection,
    to: i64,
    codes: impl Iterator<Item = &'a str>,
) -> Result<BTreeMap<String, String>> {
    let end = if to % 100 == 12 { to + 87 } else { to };
    let year = to / 100;
    let mut accounts = Accounts::new();
    let mut stmt = c.prepare(
        "SELECT code,name,p,1,0 FROM flows WHERE p BETWEEN ?1 AND ?2
         UNION ALL SELECT code,name,p,cover>=0,1 FROM entries WHERE k='B' AND p BETWEEN ?1 AND ?2",
    )?;
    let mut rows = stmt.query([year * 100 + 1, year * 100 + 99])?;
    while let Some(r) = rows.next()? {
        accounts
            .entry((r.get(0)?, String::new()))
            .or_default()
            .record_name(r.get(1)?, r.get(2)?, end, r.get(3)?, r.get(4)?);
    }
    add_parents(&mut accounts);
    let branches = parents(accounts.keys().map(|k| k.0.as_str()));
    let hierarchy = if to % 100 < 12 {
        AccountNames::load(c, year)?
    } else {
        AccountNames::default()
    };
    let mut result = BTreeMap::new();
    let mut conflict = c.prepare_cached("SELECT EXISTS(SELECT 1 FROM entries WHERE k='J' AND code=? AND p=? AND name<>'' AND name<>?)")?;
    for code in codes {
        let a = accounts
            .get(&(code.to_owned(), String::new()))
            .filter(|a| {
                a.name_rank.is_some() && !branches.contains(code) && !summary_label(code, &a.name)
            })
            .context("当前年度无此末级科目")?;
        let mut path = Vec::new();
        for k in ancestors(code).chain([code]) {
            let Some(part) = accounts.get(&(k.to_owned(), String::new())) else {
                continue;
            };
            if let Some((_, p, false)) = part.name_rank {
                anyhow::ensure!(
                    !conflict.query_row(rusqlite::params![k, p.abs(), part.name], |r| r
                        .get::<_, bool>(0))?,
                    "{NAME_CONFLICT}"
                );
            }
            anyhow::ensure!(part.name != NAME_CONFLICT, "{NAME_CONFLICT}");
            path.push(part.name.as_str());
        }
        let name = hierarchy.full(c, code, &a.name)?.unwrap_or_else(|| {
            path.into_iter()
                .take_while(|n| !a.name.starts_with(n))
                .chain([a.name.as_str()])
                .collect::<Vec<_>>()
                .join("/")
        });
        result.insert(code.to_owned(), name);
    }
    Ok(result)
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
    let parents = parents(accounts.keys().filter(|_| !aux).map(|k| k.0.as_str()))
        .into_iter()
        .map(str::to_owned)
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
            let (mut value, source) = closing(a, &a.inactive, periods, year * 100 + 12, true);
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

// 经营细分和取数联查均排除整笔已确认结转，拆分行按所关联的主账判断。
pub(crate) const BUSINESS_ONLY: &str = "NOT EXISTS(
    SELECT 1 FROM closing z JOIN entries j ON j.id=z.id
    WHERE z.id=coalesce(entries.link,entries.id) AND z.amt<>0 AND z.amt=ifnull(j.dr,0)-ifnull(j.cr,0))";

// 已逐行关联的分录由独立辅助明细替代。其余行按同凭证、同日、同科目核对。
// 两边借贷分别相等时取独立辅助明细，覆盖不全时保留主账已有的辅助，未关联原行仍在体检中。
pub(crate) fn aux_flows(c: &Connection) -> Result<String> {
    let main = "k='J' AND (dims!='' OR (p/100,code) IN
        (SELECT p/100,code FROM entries WHERE k='H' AND (row_role='未列明辅助明细' OR (row_role IS NULL AND dims='' AND by_level=1)) AND cover>=0))
        AND NOT EXISTS(SELECT 1 FROM entries a WHERE a.link=entries.id)";
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM entries WHERE k='A' AND link IS NULL)",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(format!("(k='A' OR {main})"));
    }
    let covered = aux_covered();
    Ok(format!("((k='A' AND (link IS NOT NULL OR NOT EXISTS(
        SELECT 1 FROM entries j WHERE j.k='J' AND j.v=entries.v AND j.code=entries.code
        AND j.day=entries.day AND j.dims!='' AND NOT EXISTS(SELECT 1 FROM entries b WHERE b.link=j.id))
        OR {covered})) OR ({main} AND NOT {covered}))"))
}

// 只在辅助账中替换联查键。凭证展示和原始维度仍读取原值。
pub(super) fn aux_entries(c: &Connection) -> Result<(String, String)> {
    let flows = aux_flows(c)?;
    let dims = super::audit::effective("entries");
    let mut links = vec![];
    let mut stmt=c.prepare("SELECT code,firstp,p,dims FROM entries WHERE k='H' AND row_role IS NULL AND cover BETWEEN 0 AND p
        AND included='[]' AND p%100<=12 AND instr(dims,'；')=0
        AND substr(dims,instr(dims,':')+1) IN ('未列明辅助项目','未指定','未指定辅助项目','未列明')")?;
    let mut rows = stmt.query([])?;
    // 其他未列分户借贷分别归零时，不影响空辅助联查，也不据此推算其余额。
    let mut matched=c.prepare_cached("WITH h AS (
        SELECT CASE WHEN dims=?4 THEN '' ELSE dims END ds, sum(ifnull(dr,0)) d,sum(ifnull(cr,0)) t,
        count(*) n,count(coalesce(dr,cr)) valid FROM entries WHERE k='H' AND code=?1 AND firstp=?2 AND p=?3 GROUP BY dims
    ), j AS (
        SELECT dims ds,sum(ifnull(dr,0)) d,sum(ifnull(cr,0)) t,count(*) n,count(coalesce(dr,cr)) valid
        FROM entries WHERE k='J' AND code=?1 AND p BETWEEN ?2 AND ?3 GROUP BY dims
    )
    SELECT EXISTS(SELECT 1 FROM j WHERE ds='')
        AND NOT EXISTS(SELECT 1 FROM entries WHERE k='A' AND code=?1 AND p BETWEEN ?2 AND ?3)
        AND NOT EXISTS(SELECT 1 FROM h FULL JOIN j USING(ds) WHERE
          (h.ds IS NULL AND (j.ds='' OR j.d<>0 OR j.t<>0)) OR h.n!=h.valid
          OR h.n!=1 OR j.n!=j.valid OR ifnull(h.d,0)!=ifnull(j.d,0) OR ifnull(h.t,0)!=ifnull(j.t,0))")?;
    while let Some(row) = rows.next()? {
        let (code, first, last, ds): (String, i64, i64, String) =
            (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
        if matched.query_row(rusqlite::params![code, first, last, ds], |r| {
            r.get::<_, bool>(0)
        })? {
            links.push(format!(
                "({},{first},{last},{})",
                super::query::quote(&code),
                super::query::quote(&ds)
            ));
        }
    }
    if links.is_empty() {
        return Ok((flows, dims));
    }
    let link=format!("(SELECT min(column4) FROM (VALUES {}) WHERE column1=entries.code AND entries.p BETWEEN column2 AND column3 HAVING count(DISTINCT column4)=1)",links.join(","));
    Ok((
        format!("({flows} OR (k='J' AND dims='' AND {link} IS NOT NULL))"),
        format!("CASE WHEN k='J' AND dims='' THEN coalesce({link},'') ELSE {dims} END"),
    ))
}

pub(crate) fn aux_covered() -> String {
    let group = "SELECT sum(ifnull(j.dr,0)),sum(ifnull(j.cr,0)) FROM entries j
        WHERE j.k='J' AND j.v=entries.v AND j.code=entries.code AND j.day=entries.day
        AND NOT EXISTS(SELECT 1 FROM entries b WHERE b.link=j.id)";
    format!(
        "EXISTS(
        SELECT 1 FROM entries a WHERE a.k='A' AND a.link IS NULL
        AND a.v=entries.v AND a.code=entries.code AND a.day=entries.day
        GROUP BY a.v,a.code,a.day
        HAVING (sum(ifnull(a.dr,0)),sum(ifnull(a.cr,0)))=({group}))"
    )
}

// 按余额表实际列出的维度核对分录。保留完整标签和值，不用名称模糊匹配。
// 例如客户余额只有一条，序时账中同一客户的多个项目应汇入这一条。
pub(crate) fn dimensions(dims: &str) -> impl Iterator<Item = &str> {
    crate::importer::dims::parts(dims).filter(move |s| !s.is_empty() && !dims::unparsed(dims, s))
}

#[derive(Default)]
pub(crate) struct AuxIndex(BTreeMap<(i64, String, String), BTreeSet<String>>);
impl AuxIndex {
    pub(crate) fn insert(&mut self, year: i64, code: &str, dims: &str) {
        for first in dimensions(dims) {
            self.0
                .entry((year, code.into(), first.into()))
                .or_default()
                .insert(dims.into());
        }
    }

    // 各层先在同一份原表和凭证上核对，全部归属确定后再剔除重复项。
    fn coverage(
        &self,
        accounts: &Accounts,
        from: i64,
        to: i64,
        selected: impl Fn(&str) -> bool,
        detail_view: bool,
        previous_close: impl Fn(&Account, &BTreeSet<i64>, i64) -> Option<i64>,
    ) -> BTreeMap<(String, String), AuxCoverage> {
        let mut plans = BTreeMap::<_, AuxCoverage>::new();
        let mut handovers = BTreeMap::<i64, Vec<_>>::new();
        for (key, a) in accounts {
            let (code, ds) = key;
            let size = dimensions(ds).count();
            if size == 0 {
                continue;
            }
            let years = a.points.keys().map(|k| k.0 / 100).collect::<BTreeSet<_>>();
            for year in years {
                let Some(group) = dimensions(ds)
                    .filter_map(|k| self.0.get(&(year, code.clone(), k.into())))
                    .min_by_key(|s| s.len())
                else {
                    continue;
                };
                let mut ranges = BTreeMap::<_, Vec<_>>::new();
                for child in group {
                    if child == ds
                        || !dims::same_marks(ds,child)
                        || !dimensions(ds).all(|v| dimensions(child).any(|s| s == v))
                        || dimensions(child).count() <= size
                    {
                        continue;
                    }
                    let (child_key, detail) = accounts
                        .get_key_value(&(code.clone(), child.clone()))
                        .unwrap();
                    for ((hi, _), x) in detail
                        .points
                        .range(normal(year * 100 + 1)..normal(year * 100 + 13))
                    {
                        if x.b && x.cover >= 0 && x.first / 100 == year && x.first <= *hi {
                            ranges
                                .entry((x.first, *hi))
                                .or_default()
                                .push((child_key, detail, x));
                        }
                    }
                }
                // 客户月表接替项目时保留上月项目发生额，只停止旧余额滚存。
                for ((p, _), x) in a
                    .points
                    .range(normal(year * 100 + 2)..normal(year * 100 + 13))
                {
                    if !selected(ds) || !x.b || x.cover < 0 || x.first != *p {
                        continue;
                    }
                    let (Some(open), Some(close)) = (x.open, x.close) else {
                        continue;
                    };
                    if x.has_flow
                        && i128::from(open) + i128::from(x.d) - i128::from(x.t) != i128::from(close)
                    {
                        continue;
                    }
                    let mut prior = BTreeMap::new();
                    for (_, items) in ranges.iter().filter(|((_, hi), _)| hi < p) {
                        for (child, detail, _) in items {
                            if !detail
                                .points
                                .get(&normal(*p))
                                .is_some_and(|v| v.j || v.b && v.cover >= 0)
                            {
                                prior.insert(*child, *detail);
                            }
                        }
                    }
                    if !prior.is_empty() {
                        handovers.entry(*p).or_default().push((
                            prior,
                            vec![(key, a)],
                            i128::from(open),
                            *p,
                        ));
                    }
                }
                // 项目月表归入客户累计表。先逐月核实各项目，再核对整个区间。
                for ((hi, _), total) in a.points.iter().rev().filter(|((p, _), x)| {
                    p / 100 == year
                        && p % 100 <= 12
                        && x.cover >= 0
                        && x.first / 100 == year
                        && x.first < *p
                        && x.has_flow
                        && selected(ds)
                }) {
                    let mut sum = (0i128, 0i128);
                    let mut conflict = false;
                    let mut covered = Vec::new();
                    for p in total.first..=*hi {
                        let period = normal(p);
                        let prior = sum;
                        let journal = a.points.get(&period).filter(|x| x.j);
                        if let Some(j) = journal {
                            sum.0 += i128::from(j.dr);
                            sum.1 += i128::from(j.cr);
                        }
                        let Some(items) = ranges.remove(&(p, p)) else {
                            continue;
                        };
                        let complete = items.iter().all(|(_, _, x)| x.has_flow);
                        let mut flow = (0i128, 0i128);
                        let mut balances = Some((0i128, 0i128));
                        for (child, detail, x) in items {
                            flow.0 += i128::from(x.d);
                            flow.1 += i128::from(x.t);
                            balances = balances.and_then(|(o, c)| {
                                Some((o + i128::from(x.open?), c + i128::from(x.close?)))
                            });
                            if x.j {
                                conflict |= !x.matches_flow(i128::from(x.dr), i128::from(x.cr));
                            } else {
                                conflict |= journal.is_none();
                            }
                            sum.0 += i128::from(x.dr);
                            sum.1 += i128::from(x.cr);
                            covered.push((p, child, detail, x, complete));
                        }
                        if complete {
                            conflict |= flow != (sum.0 - prior.0, sum.1 - prior.1);
                        }
                        // 双空发生额只能用本月真实凭证核平净变动，不能靠累计合计补缺月。
                        if !complete || *hi > to && p <= to {
                            let opening = total.open.map(|n| i128::from(n) + prior.0 - prior.1);
                            let closing = total.open.map(|n| i128::from(n) + sum.0 - sum.1);
                            conflict |= balances.is_none() || opening.zip(closing) != balances;
                        }
                    }
                    if covered.is_empty() {
                        continue;
                    }
                    conflict |= sum != (i128::from(total.d), i128::from(total.t));
                    // 未来累计不能还原历史原表时，保留整组项目，避免只承接其中一部分。
                    if *hi > to && conflict && covered.iter().any(|(p, ..)| *p <= to) {
                        for (p, child, _, _, complete) in covered {
                            plans.entry(child.clone()).or_default().conflict = true;
                            // 项目原表缺借贷时保留客户凭证，只停用已由原表证明的当月余额。
                            let period = normal(p);
                            if p <= to && a.points.get(&period).is_some_and(|x| x.j && !x.b) {
                                let plan = plans.entry(key.clone()).or_default();
                                if complete {
                                    plan.remove.insert(period, None);
                                } else {
                                    plan.inactive.insert(p);
                                    plan.conflict = true;
                                }
                            }
                        }
                        plans.entry(key.clone()).or_default().begin(a, to + 1);
                        continue;
                    }
                    plans.entry(key.clone()).or_default().conflict |= conflict;
                    for (p, child, detail, x, _) in covered {
                        let plan = plans.entry(child.clone()).or_default();
                        // 无法核平且没有项目发生额时，保留原表待核，不把旧余额加到累计余额上。
                        if conflict && !x.has_flow && !x.j {
                            plan.conflict = true;
                            plan.covered_open |= from >= total.first && from <= *hi;
                            plan.covered_close |= *hi <= to && to < detail.next_activity(p);
                            continue;
                        }
                        plan.remove.insert(normal(p), Some(key.clone()));
                        // 被累计表覆盖的月份不得再借后续项目期初倒推余额。
                        plan.inactive.extend(p..detail.next_activity(p).min(hi + 1));
                    }
                }
                for ((lo, hi), children) in ranges {
                    let points = a.points.range(normal(lo)..=normal(hi));
                    // 只有分项期初合计确实承接上期余额，才停止旧分户滚算。
                    if a.points
                        .range(normal(year * 100 + 1)..normal(lo))
                        .any(|(_, x)| x.b && x.cover >= 0 && x.close.is_some())
                        && !points.clone().any(|(_, x)| x.b && x.cover >= 0)
                    {
                        let opening = children.iter().try_fold(0i128, |sum, (_, _, x)| {
                            x.close?;
                            Some(sum + i128::from(x.open?))
                        });
                        if let Some(open) = opening {
                            handovers.entry(lo).or_default().push((
                                BTreeMap::from([(key, a)]),
                                children.iter().map(|&(k, a, _)| (k, a)).collect(),
                                open,
                                hi,
                            ));
                        }
                    }
                    if !children.iter().all(|(_, _, x)| x.has_flow) {
                        continue;
                    }
                    // 按整段原表及凭证识别承接，查询窗口只裁剪展示的发生额。
                    let monthly = |p, x: &Point| lo < hi && x.b && x.cover >= 0 && x.first == p;
                    let overlap = points.clone().any(|((p, _), x)| monthly(*p, x));
                    if !overlap && !points.clone().any(|(_, x)| x.j && !x.b) {
                        continue;
                    }
                    let mut by_month = BTreeMap::<i64, (i128, i128)>::new();
                    let mut total = (0i128, 0i128);
                    for (_, detail, x) in &children {
                        total.0 += i128::from(x.d);
                        total.1 += i128::from(x.t);
                        for ((p, _), v) in detail.points.range(normal(lo)..=normal(hi)) {
                            if v.j {
                                let n = by_month.entry(*p).or_default();
                                n.0 += i128::from(v.dr);
                                n.1 += i128::from(v.cr);
                            }
                        }
                    }
                    for ((p, _), x) in points.clone().filter(|(_, x)| x.j) {
                        let n = by_month.entry(*p).or_default();
                        n.0 += i128::from(x.dr);
                        n.1 += i128::from(x.cr);
                    }
                    let sum = by_month
                        .values()
                        .fold((0, 0), |(d, t), n| (d + n.0, t + n.1));
                    // 凭证补足月表发生额时，逐月净变动也须与原表相符。
                    let verified = total == sum
                        && !by_month.is_empty()
                        && points.clone().all(|((p, _), x)| {
                            if !monthly(*p, x) {
                                return true;
                            }
                            let Some(&(d, t)) = by_month.get(p) else {
                                return false;
                            };
                            x.matches_flow(d, t)
                        });
                    if !overlap && (!verified || sum == (0, 0)) {
                        continue;
                    }
                    // 未到承接月，原账凭证也可借次月真实期初确认余额，不能提前改为仅列发生额。
                    let next_open = children.len() > 1
                        && a.points
                            .get(&normal(to + 1))
                            .is_some_and(|x| monthly(to + 1, x) && x.open.is_some());
                    if hi > to
                        && lo <= to
                        && points
                            .clone()
                            .any(|((p, _), x)| *p <= to && (monthly(*p, x) || x.j && next_open))
                        && children.iter().all(|(_, detail, _)| {
                            detail
                                .points
                                .range(normal(lo)..=normal(to))
                                .all(|(_, x)| !x.b)
                        })
                    {
                        // 筛选项目要保留原标签，明细核平后按各项目自己的期初滚算。
                        if !selected(ds) || detail_view && verified {
                            continue;
                        }
                        plans.entry(key.clone()).or_default().conflict |= !verified;
                        for (child, detail, _) in &children {
                            let plan = plans.entry((*child).clone()).or_default();
                            // 只转回客户原表能覆盖的月份。其后的项目凭证从停用点继续滚算。
                            for (p, _) in detail.points.range(normal(lo)..=normal(to)) {
                                if next_open || a.points.get(p).is_some_and(|v| monthly(p.0, v)) {
                                    plan.remove.insert(p.clone(), Some(key.clone()));
                                }
                            }
                            plan.begin(detail, to + 1);
                        }
                        continue;
                    }
                    // 只查累计区间的一部分且不能唯一分摊时，保留客户凭证列示当月发生额。
                    let partial = lo < from && from <= hi || lo <= to && hi > to;
                    let transfer = lo < hi && children.len() == 1 && verified;
                    // 发生额相符还不足以共用逐笔起点，原客户月表也须与唯一项目的余额衔接。
                    if detail_view && transfer {
                        let total = children[0].2;
                        let mut value = total.open.map(i128::from);
                        let aligned = by_month.iter().all(|(p, (d, t))| {
                            let before = value;
                            value = value.map(|n| n + d - t);
                            a.points.get(&normal(*p)).is_none_or(|x| {
                                !monthly(*p, x)
                                    || x.open.is_none_or(|n| Some(i128::from(n)) == before)
                                        && x.close.is_none_or(|n| Some(i128::from(n)) == value)
                            })
                        });
                        if !aligned || value.is_none() || value != total.close.map(i128::from) {
                            continue;
                        }
                    }
                    // 累计表在自身截止月承接余额。查询起点只决定原凭证是否仍须列示。
                    if lo < hi && verified {
                        let plan = plans.entry(key.clone()).or_default();
                        let opening = children
                            .iter()
                            .try_fold(0i128, |n, (_, _, x)| Some(n + i128::from(x.open?)));
                        let closing = children
                            .iter()
                            .try_fold(0i128, |n, (_, _, x)| Some(n + i128::from(x.close?)));
                        if let Some(x) = a.points.get(&normal(from)).filter(|x| {
                            !detail_view
                                && partial
                                && !transfer
                                && x.b
                                && x.first == from
                                && x.cover >= 0
                        }) {
                            let prior = by_month
                                .range(..from)
                                .fold(0i128, |n, (_, (d, t))| n + d - t);
                            plan.covered_open |=
                                opening.is_some_and(|n| Some(n + prior) == x.open.map(i128::from));
                        }
                        if let Some(x) = a.points.get(&normal(hi)).filter(|x| x.b && x.cover >= 0) {
                            if closing.is_some() && closing == x.close.map(i128::from) {
                                let until = a.next_activity(hi);
                                plan.month_end.insert(hi);
                                plan.inactive.extend(hi..until);
                                plan.covered_close |= hi <= to && to < until;
                            }
                        }
                    }
                    for (period, x) in points {
                        if x.b && !monthly(period.0, x) {
                            continue;
                        }
                        // 多项目无法逐笔分摊，原账仍按客户自己的月表和凭证滚到交接月末。
                        if detail_view && verified && lo < hi && children.len() > 1 && x.j {
                            continue;
                        }
                        if partial && !transfer && period.0 >= from && period.0 <= to && x.j {
                            plans.entry(key.clone()).or_default().flow_only = true;
                            continue;
                        }
                        plans
                            .entry(key.clone())
                            .or_default()
                            .remove
                            .insert(period.clone(), transfer.then(|| children[0].0.clone()));
                        for (child, _, _) in &children {
                            let target = plans.entry((*child).clone()).or_default();
                            target.conflict |= !verified;
                            if detail_view && transfer && x.members.contains(ds) {
                                target.transferred.insert((period.0, ds.clone()));
                            }
                            if !transfer && !x.members.is_empty() {
                                if children.len() == 1 && verified {
                                    target
                                        .members
                                        .extend(x.members.iter().map(|ds| (period.0, ds.clone())));
                                } else {
                                    target.missing_detail = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        // 月末移交已记入停用期。按月核对双向交接，重新启用后从最近一次停用起滚算。
        for (start, events) in handovers {
            for (mut prior, next, opening, end) in events {
                prior.retain(|key, _| {
                    !plans
                        .get(*key)
                        .is_some_and(|p| p.inactive.contains(&(start - 1)))
                });
                let sum = prior.iter().try_fold(0i128, |sum, (&key, &a)| {
                    let inactive = plans.get(key).map_or(&a.inactive, |p| &p.inactive);
                    Some(sum + i128::from(previous_close(a, inactive, start - 1)?))
                });
                if prior.is_empty() || sum != Some(opening) {
                    continue;
                }
                for (key, a) in prior {
                    plans
                        .entry(key.clone())
                        .or_default()
                        .inactive
                        .extend(start..a.next_activity(end));
                }
                for (key, a) in next {
                    plans.entry(key.clone()).or_default().begin(a, start);
                }
            }
        }
        plans
    }

    fn matching<'a>(
        &'a self,
        year: i64,
        code: &'a str,
        dims: &'a str,
    ) -> impl Iterator<Item = &'a str> {
        dimensions(dims).flat_map(move |part| {
            self.0
                .get(&(year, code.into(), part.into()))
                .into_iter()
                .flatten()
                .filter(move |key| {
                    dimensions(key).next() == Some(part)
                        && dims::same_marks(key,dims)
                        && dimensions(key).all(|v| dimensions(dims).any(|s| s == v))
                })
                .map(String::as_str)
        })
    }

    pub(crate) fn resolve<'a>(
        &'a self,
        year: i64,
        code: &'a str,
        dims: &'a str,
        eligible: impl Fn(&str) -> bool,
    ) -> Option<&'a str> {
        let mut result = None;
        let mut size = 0;
        for key in self.matching(year, code, dims).filter(|k| eligible(k)) {
            let n = dimensions(key).count();
            if n > size {
                size = n;
                result = Some(key)
            } else if n == size {
                result = None
            }
        }
        result
    }
}

pub(crate) struct AuxSum {
    pub src: i64,
    pub group: crate::importer::mapping::AuxGroup,
    pub amounts: [Option<i64>; 4],
    pub members: Vec<[Option<i64>; 4]>,
    ids: Vec<i64>,
    qty: Option<f64>,
    unit: String,
    price: String,
}

// 试算从原行登记，查询时重新核对来源、完整分组键和行号，不信任传回的预览卡片。
fn aux_groups(c: &Connection, table: &str, scope: &str) -> Result<BTreeMap<i64, AuxSum>> {
    use crate::importer::mapping::AuxGroup;
    let mut stmt=c.prepare(&format!(
        "SELECT rawp,firstp,code,dims,min(src),cover,included,
          min(src)=max(src) AND count(src)=count(*) AND count(DISTINCT line)=count(*)
          AND count(DISTINCT json_array(p,cover,included))=1
          AND (dims!='' OR min(CASE WHEN row_role='未列明辅助明细' THEN 1 WHEN row_role IS NULL THEN coalesce(by_level,0) ELSE 0 END)=1),
          json_group_array(json_array(rowid,line,opening,dr,cr,closing,qty,unit,price) ORDER BY line)
         FROM {table} WHERE k='H' AND row_role IS NULL AND ({scope}) GROUP BY rawp,firstp,code,dims,scope_group HAVING count(*)>1"
    ))?;
    let mut rows = stmt.query([])?;
    let mut sums = BTreeMap::new();
    let mut cards = BTreeMap::new();
    while let Some(r) = rows.next()? {
        let rawp: String = r.get(0)?;
        let code: String = r.get(2)?;
        let dims: String = r.get(3)?;
        let valid = dims.is_empty()
            || dims::parts(&dims).all(|s| {
                !dims::unparsed(&dims, s)
                    && s.split_once(':')
                        .is_some_and(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty())
            });
        anyhow::ensure!(
            valid && r.get::<_, bool>(7)?,
            "{rawp} 期间科目 {code} 的辅助余额重复，请核对来源、覆盖范围及辅助列"
        );
        let src: i64 = r.get(4)?;
        type Member = (
            i64,
            i64,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<String>,
            String,
            String,
        );
        let data: Vec<Member> = serde_json::from_str(&r.get::<_, String>(8)?)?;
        let group = AuxGroup {
            rawp,
            firstp: r.get(1)?,
            code,
            dims,
            cover: r.get(5)?,
            included: r.get(6)?,
            lines: data.iter().map(|x| x.1).collect(),
        };
        if table == "entries" {
            let approved = match cards.entry(src) {
                std::collections::btree_map::Entry::Vacant(e) => {
                    let text:String=c.query_row("SELECT coalesce(json_extract(card,'$.aux_groups'),'[]') FROM sources WHERE id=?",[src],|r|r.get(0)).context("重复辅助余额缺少原表登记")?;
                    e.insert(serde_json::from_str::<BTreeSet<AuxGroup>>(&text)?)
                }
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            };
            // 更新凭证会把整组旧余额标为失效（-1），原表卡仍保留导入时的覆盖范围。
            let registered = approved.contains(&group)
                || group.cover == -1
                    && approved.iter().any(|old| {
                        old.rawp == group.rawp
                            && old.firstp == group.firstp
                            && old.code == group.code
                            && old.dims == group.dims
                            && old.included == group.included
                            && old.lines == group.lines
                    });
            anyhow::ensure!(
                registered,
                "{} 期科目 {} 存在未登记的重复辅助余额，请核实原表后重新导入",
                group.rawp,
                group.code
            );
        }
        let mut totals = [Some(0i128); 4];
        let mut members = Vec::new();
        let mut qty = Some(0.);
        let mut unit = data[0].7.clone();
        let mut price = data[0].8.clone();
        for (_, _, o, d, t, b, q, u, v) in &data {
            let amounts = [*o, d.or(t.map(|_| 0)), t.or(d.map(|_| 0)), *b];
            members.push([*o, *d, *t, *b]);
            for (sum, value) in totals.iter_mut().zip(amounts) {
                *sum = sum.zip(value).map(|(a, b)| a + i128::from(b));
            }
            if *u != unit {
                unit = "混合".into();
            }
            if *v != price {
                price.clear();
            }
            qty = qty
                .zip(q.as_deref().and_then(|s| s.parse::<f64>().ok()))
                .map(|(a, b)| a + b)
                .filter(|n| n.is_finite());
        }
        if unit.is_empty() || unit == "混合" {
            qty = None;
        }
        let mut amounts = [None; 4];
        for (value, sum) in amounts.iter_mut().zip(totals) {
            *value = sum
                .map(i64::try_from)
                .transpose()
                .context("辅助余额汇总金额超限")?;
        }
        let ids = data.iter().map(|x| x.0).collect();
        sums.insert(
            data[0].0,
            AuxSum {
                src,
                group,
                ids,
                amounts,
                members,
                qty,
                unit,
                price,
            },
        );
    }
    Ok(sums)
}

// 先在各原表内核平小计，再选月表或累计表，避免不同来源和覆盖范围相互抵消。
pub(super) fn aux_leaves(c: &Connection, scope: &str) -> Result<String> {
    let (skip, _) = aux_subtotals(c, "entries", scope)?;
    Ok(exclude_ids(&skip))
}
pub(super) fn exclude_ids(skip: &[i64]) -> String {
    if skip.is_empty() {
        String::new()
    } else {
        format!(
            " AND h.id NOT IN (SELECT value FROM json_each('{}'))",
            json!(skip)
        )
    }
}

// 临时导入表尚未分配正式 id，两种表均按各自的 rowid 排除小计。
pub(crate) fn aux_subtotals(
    c: &Connection,
    table: &str,
    scope: &str,
) -> Result<(Vec<i64>, BTreeMap<i64, AuxSum>)> {
    let combined = aux_groups(c, table, scope)?;
    let remaining = combined
        .values()
        .flat_map(|g| g.ids.iter().skip(1).copied())
        .collect::<BTreeSet<_>>();
    let mut stmt = c.prepare(&format!(
        "SELECT src,code,p,rawp,firstp,cover,included,rowid,dims,opening,dr,cr,closing,
            (row_role IS '未列明辅助明细' OR (row_role IS NULL AND dims='' AND coalesce(by_level,0)=1))
         FROM {table} WHERE k='H' AND row_role IS NULL AND cover>=0 AND src IS NOT NULL AND dims IS NOT NULL
         AND code IS NOT NULL AND firstp IS NOT NULL AND rawp IS NOT NULL AND ({scope})"
    ))?;
    let mut rows = stmt.query([])?;
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    while let Some(r) = rows.next()? {
        let key = (
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, i64>(5)?,
            serde_json::from_str::<BTreeSet<String>>(&r.get::<_, String>(6)?)?,
        );
        let id: i64 = r.get(7)?;
        if remaining.contains(&id) || r.get::<_, bool>(13)? {
            continue;
        }
        let ds: String = r.get(8)?;
        let parts = dimensions(&ds).map(str::to_owned).collect::<Vec<_>>();
        let mut amounts: [Option<i64>; 4] = [r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?];
        // 借贷共用发生额依据，双空才缺失。期初、期末各自保留空值。
        if amounts[1].is_some() || amounts[2].is_some() {
            amounts[1].get_or_insert(0);
            amounts[2].get_or_insert(0);
        }
        groups.entry(key).or_default().push((
            id,
            ds.is_empty(),
            parts,
            combined.get(&id).map_or(amounts, |g| g.amounts),
        ));
    }
    let mut skip = Vec::new();
    let mut independent = c.prepare(&format!(
        "SELECT EXISTS(
        SELECT 1 FROM {table} h JOIN {table} j ON j.k='J' AND j.code=h.code AND j.dims=h.dims
        AND j.p BETWEEN h.firstp AND h.p WHERE h.rowid=?1 AND h.k='H' AND h.cover BETWEEN 0 AND h.p
        AND h.included='[]' GROUP BY h.rowid HAVING sum(ifnull(j.dr,0))=ifnull(h.dr,0)
        AND sum(ifnull(j.cr,0))=ifnull(h.cr,0) AND (ifnull(h.dr,0)<>0 OR ifnull(h.cr,0)<>0))"
    ))?;
    for group in groups.values_mut().filter(|g| g.len() > 1) {
        group.sort_by_key(|(_, blank, parts, _)| (*blank, std::cmp::Reverse(parts.len())));
        // 只有已保留的更细行才参与下一层核对，最后用同一集合核空白总计。
        let mut children = BTreeMap::<&str, Vec<usize>>::new();
        let mut leaves = Vec::new();
        for (i, (id, blank, parts, amounts)) in group.iter().enumerate() {
            let candidates = if *blank {
                Some(&leaves)
            } else if parts.len() == group[0].2.len() {
                None
            } else {
                parts
                    .iter()
                    .map(|k| children.get(k.as_str()))
                    .min_by_key(|v| v.map_or(0, Vec::len))
                    .flatten()
            };
            let mut sums = [0i128; 4];
            let mut count = 0;
            for &j in candidates.into_iter().flatten() {
                let (_, _, detail, values) = &group[j];
                if !*blank
                    && (detail.len() <= parts.len() || !parts.iter().all(|k| detail.contains(k)))
                {
                    continue;
                }
                if values
                    .iter()
                    .zip(amounts)
                    .any(|(a, b)| a.is_some() != b.is_some())
                {
                    count = 0;
                    break;
                }
                for (sum, v) in sums.iter_mut().zip(values) {
                    *sum += i128::from(v.unwrap_or_default());
                }
                count += 1;
            }
            if count > 0
                && amounts.iter().any(Option::is_some)
                && sums == amounts.map(|v| i128::from(v.unwrap_or_default()))
                // 两种维度组合恰好同额时，序时账按原维度核平的独立发生不能当作小计。
                && (*blank || !independent.query_row([id], |row| row.get::<_,bool>(0))?)
            {
                if let Some(group) = combined.get(id) {
                    skip.extend_from_slice(&group.ids);
                } else {
                    skip.push(*id);
                }
            } else if !*blank {
                leaves.push(i);
                for k in parts {
                    children.entry(k).or_default().push(i);
                }
            }
        }
    }
    Ok((skip, combined))
}

// 未来累计表只提供本年已覆盖的起点和目录，不扩大分录区间。
pub(crate) fn cumulative_basis(end: i64) -> String {
    format!("(p>{end} AND p<={end}/100*100+12 AND firstp BETWEEN {end}/100*100+1 AND {end} AND cover>=0)")
}

// 只在同一会计年度取目录。跨期父级改变时不合并两个不同口径。
pub(crate) fn period_paths(c:&Connection,from:i64,to:i64)->Result<Paths>{
    let mut parents=BTreeMap::<String,(String,String)>::new();
    let mut stmt=c.prepare_cached("SELECT DISTINCT code,parent_code,parent_state FROM entries
        WHERE k='B' AND row_role IS NOT NULL AND p BETWEEN ? AND ? AND firstp<=?")?;
    let mut rows=stmt.query([from,to/100*100+99,to])?;
    while let Some(row)=rows.next()?{
        let code:String=row.get(0)?;
        let pair=(row.get(1)?,row.get(2)?);
        if let Some(old)=parents.get(&code) {
            anyhow::ensure!(old==&pair,"科目 {code} 跨期间上级变化，请按原表期间分别查询");
        }
        parents.insert(code,pair);
    }
    let mut paths=Paths::new();
    for code in parents.keys(){
        let mut path=Vec::new();
        let mut cursor=code;
        while let Some((p,state))=parents.get(cursor){
            if state=="未知"{path.push(String::from("未确认上级"));break}
            if p.is_empty(){break}
            anyhow::ensure!(!path.contains(p),"科目 {code} 上级成环");
            path.push(p.clone());
            cursor=p;
        }
        path.reverse();
        paths.insert(code.clone(),path);
    }
    Ok(paths)
}

pub(crate) fn path_for<'a>(paths:&'a Paths,code:&'a str)->Vec<&'a str>{
    match paths.get(code){
        Some(p)=>p.iter().map(String::as_str).collect(),
        None=>ancestors(code).collect(),
    }
}

pub fn build(c: &Connection, q: &Query, aux: bool) -> Result<Table> {
    build_inner(c, q, aux, false, false)
}
pub fn for_reclass(c: &Connection, q: &Query) -> Result<Table> {
    build_inner(c, q, true, true, false)
}
pub(crate) fn opening(c: &Connection, q: &Query) -> Result<Table> {
    build_inner(c, q, false, false, true)
}
fn balance_table(aux: bool) -> Table {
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
    table
}

fn build_inner(
    c: &Connection,
    q: &Query,
    aux: bool,
    for_moves: bool,
    opening_names: bool,
) -> Result<Table> {
    let mut table = balance_table(aux);
    let (from, to) = bounds(c, q)?;
    use rusqlite::OptionalExtension;
    let directory=period_paths(c,from,to)?;
    if aux {
        let conflicting:Option<String>=c.query_row("SELECT code FROM entries WHERE k='H' AND row_role IS NOT NULL AND p BETWEEN ? AND ? GROUP BY src,code,firstp,p,rawp HAVING count(distinct scope_group)>1 OR sum(coverage<>'完整')>0 LIMIT 1",
            [from/100*100+1,to/100*100+99],|r|r.get(0)).optional()?;
        if let Some(code)=conflicting{anyhow::bail!("科目 {code} 存在多组或未核平明细，请按原表单组核对后再推算或重分类");}
    }
    let roll_entries = q.running_balance == Some(true) || q.balance_mode == "推算";
    let journal_month = q.page == "月间" && from == to;
    let original_month = journal_month && q.running_balance == Some(false);
    let estimate = !original_month && enabled(c)? && c.query_row(
        "SELECT EXISTS(SELECT 1 FROM flows) OR (? AND EXISTS(SELECT 1 FROM entries WHERE k='A'))",
        [aux], |r| r.get::<_,bool>(0))?;
    let mut accounts = Accounts::new();
    let mut periods = BTreeSet::new();
    let dim = if aux { "dims" } else { "''" };
    let (types, flow_dims) = if aux && q.page == "辅助明细" && !q.aux_source.is_empty() {
        (
            if q.aux_source == "主账" {
                "k='J'"
            } else {
                "k='A'"
            }
            .into(),
            "dims".into(),
        )
    } else if aux {
        aux_entries(c)?
    } else {
        ("k='J'".into(), String::new())
    };
    let kind = if aux { "H" } else { "B" };
    let end = if to % 100 == 12 { to + 87 } else { to };
    // 保留累计表的查询范围，只切换名称取证时点。
    let name_at = if opening_names { from } else { end };
    let start = if estimate { 1 } else { from / 100 * 100 + 1 };
    let until = if estimate { to / 100 * 100 + 99 } else { end };
    let mut cond = String::new();
    if !estimate || aux {
        if q.exact_code && !q.code.is_empty() && until >= start / 100 * 100 + 13 {
            // 精确筛选限制展示，判断十二月覆盖仍需看到真实下级的调整期。
            let code = quote(&q.code);
            cond.push_str(&format!(
                " AND (code={code} OR (p%100>12 AND is_child_code({code},code)))"
            ));
        } else {
            cond.push_str(&format!(" AND {}", code_filter(q)));
        }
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
    let window = format!("p BETWEEN {start} AND {until}");
    let cross_year = from / 100 != to / 100;
    let jan = to / 100 * 100 + 1;
    let count_year = aux && !estimate && !cross_year && q.raw_period.is_empty();
    let basis = if count_year {
        format!("({window} OR (p BETWEEN {jan} AND {jan}+11 AND firstp>={jan} AND cover>=0)){cond}")
    } else {
        format!("({window} OR {}){cond}", cumulative_basis(until))
    };
    let basis = if !aux && q.page == "余额" && q.balance_mode != "辅助汇总" {
        format!("{basis} AND memo IS NOT '按原表辅助明细汇总'")
    } else {
        basis
    };
    let filters = cond;
    let cond = format!("{window}{filters}");
    let selected = |ds: &str| {
        q.matches_aux(ds) && (!aux || q.matches_dims(ds) || q.page == "辅助展开" && ds.is_empty())
    };
    let mut anchored = BTreeSet::new();
    let mut cumulative_codes = BTreeSet::new();
    if aux && estimate && !q.dim_filters.is_empty() {
        for row in super::audit::sets(c,&format!("SELECT DISTINCT code,p/100 FROM entries WHERE k='B' AND {cond} AND cover>=0 AND coalesce(opening,closing) IS NOT NULL"))? {
            anchored.insert((row[0].clone(),row[1].parse::<i64>()?));
        }
    }
    let mut index = AuxIndex::default();
    let (mut skipped, groups) = if aux {
        aux_subtotals(c, "entries", &basis)?
    } else {
        Default::default()
    };
    let mut sources = BTreeMap::new();
    for g in groups.values() {
        skipped.extend_from_slice(&g.ids[1..]);
        sources.insert((g.src, g.group.lines[0]), g.group.lines.clone());
    }
    let skip = exclude_ids(&skipped);
    let mut table_keys = BTreeSet::new();
    // 同一截止月只保留一种口径。跨年时，后续年度也应优先选取已完整覆盖的累计数。
    let priority = if cross_year {
        format!("(firstp BETWEEN {from} AND p-1 AND firstp/100=p/100 AND cover>=0 AND coalesce(dr,cr) IS NOT NULL) DESC,")
    } else {
        String::new()
    };
    let mut stmt=c.prepare(&format!("SELECT code,{dim},p,name,opening,closing,dr,cr,firstp,cover,src,line,qty,unit,price,rawp,included,id,row_role,original_sides FROM entries h WHERE k='{kind}' AND {basis}{skip} ORDER BY (cover>=0) DESC,{priority}(firstp={from}) DESC,(firstp=p) DESC,length(rawp)=4,id"))?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let key: (String, String) = (r.get(0)?, r.get(1)?);
        let p: i64 = r.get(2)?;
        if aux && r.get::<_, i64>(9)? >= 0 {
            let first: i64 = r.get(8)?;
            // 后续独立月表只参与同年未列户计数，不带入当期余额或目录。
            if count_year && p <= jan + 11 {
                table_keys.insert(key.clone());
                if p > until && first > until {
                    continue;
                }
            }
            anchored.insert((key.0.clone(), p / 100));
            if p / 100 == from / 100
                && p % 100 <= 12
                && first < p
                && (from / 100 * 100 + 1..=from).contains(&first)
            {
                cumulative_codes.insert(key.0.clone());
            }
            index.insert(p / 100, &key.0, &key.1);
        }
        let rawp: String = r.get(15)?;
        let annual = rawp.len() == 4;
        // 年度表年初可以作滚算起点，只有取整年时才能取其累计发生和期末。
        let entire_year = from <= p - 11 && to >= p;
        let a = accounts.entry(key).or_default();
        a.record_name(
            r.get(3)?,
            p,
            name_at,
            r.get::<_, i64>(9)? >= 0 && (!opening_names || p / 100 == from / 100),
            true,
        );
        let x = a
            .points
            .entry(if annual && entire_year {
                normal(p)
            } else {
                (p, rawp.clone())
            })
            .or_default();
        let sides=r.get::<_,Option<String>>(19)?.filter(|s| !s.is_empty())
            .map(|text|serde_json::from_str::<[i64;6]>(&text)).transpose()?;
        if x.b && aux && r.get::<_,Option<String>>(18)?.is_some() &&
           x.src==r.get::<_,i64>(10)? && x.first==r.get::<_,i64>(8)? {
            // 原表展示保留每一行。推算按对象累计，列出组成该对象的所有源行。
            let add=|a:i64,b:i64|a.checked_add(b).context("辅助明细汇总金额超限");
            x.multiple=true;
            if let (Some(total),Some(values))=(&mut x.sides,sides) {
                for (v,n) in total.iter_mut().zip(values) {*v=add(*v,n)?;}
            } else {
                x.sides=None;
                x.net_only=true;
            }
            x.d=add(x.d,r.get::<_,Option<i64>>(6)?.unwrap_or_default())?;
            x.t=add(x.t,r.get::<_,Option<i64>>(7)?.unwrap_or_default())?;
            x.open=x.open.zip(r.get(4)?).map(|(a,b)|add(a,b)).transpose()?;
            x.close=x.close.zip(r.get(5)?).map(|(a,b)|add(a,b)).transpose()?;
            sources.entry((x.src,x.line)).or_insert_with(||vec![x.line]).push(r.get(11)?);
            continue;
        }
        if x.b {
            anyhow::ensure!(
                annual || x.first != r.get::<_, i64>(8)?,
                "{rawp} 期科目 {} 存在重复余额，请核实原表后重新导入",
                r.get::<_, String>(0)?
            );
            continue;
        }
        let group = groups.get(&r.get::<_, i64>(17)?);
        let [open, d, t, close] =
            group.map_or([r.get(4)?, r.get(6)?, r.get(7)?, r.get(5)?], |g| g.amounts);
        x.open = open;
        x.annual = annual;
        x.sides=sides;
        x.net_only=sides.is_none() && r.get::<_,Option<String>>(18)?.is_some();
        x.close = close.filter(|_| !annual || entire_year);
        x.has_flow = (!annual || entire_year) && (d.is_some() || t.is_some());
        x.d = d.unwrap_or(0);
        x.t = t.unwrap_or(0);
        x.first = r.get(8)?;
        x.cover = r.get(9)?;
        x.included = serde_json::from_str(&r.get::<_, String>(16)?)?;
        x.src = r.get(10)?;
        x.line = r.get(11)?;
        x.b = true;
        if let Some(g) = group {
            x.missing_qty = g.qty.is_none();
            x.qty = g.qty.unwrap_or_default();
            x.unit = g.unit.clone();
            x.price = g.price.clone();
            continue;
        }
        let qty = r
            .get::<_, Option<String>>(12)?
            .unwrap_or_default()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite());
        x.missing_qty = qty.is_none();
        x.qty = qty.unwrap_or_default();
        x.unit = r.get(13)?;
        x.price = r.get(14)?;
    }

    // 以后月份只参与累计勾稽，不能进入当期的分录、名称、数量或余额。
    let through = accounts
        .values()
        .filter_map(|a| a.points.last_key_value().map(|(k, _)| k.0))
        .max()
        .unwrap_or(until)
        .max(until);
    let cond = format!("p BETWEEN {start} AND {through}{filters}");
    // through 只限制读取范围。每个科目和分户按自己的累计原表核对。
    let cutoffs = accounts
        .iter()
        .filter_map(|(key, a)| {
            a.points
                .range(normal(jan + 1)..normal(jan + 12))
                .rev()
                .find(|(_, x)| x.b && x.cover >= 0 && x.first == jan)
                .map(|((p, _), _)| (key.clone(), *p))
        })
        .collect::<BTreeMap<_, _>>();
    let mut checks = BTreeMap::<(String, String), (i128, i128)>::new();
    let mut cut_by_code = BTreeMap::new();
    let cross_check = cross_year && aux && !q.dim_filters.is_empty()
        && q.raw_period.is_empty() && q.adjustments_raw.is_none();
    let mut cross_codes = BTreeSet::new();
    if count_year || cross_check {
        for ((code, ds), a) in &accounts {
            if cross_check && !selected(ds) {
                continue;
            }
            for ((p, _), x) in &a.points {
                let year_start = p / 100 * 100 + 1;
                let in_scope = if cross_check {
                    x.first == year_start && *p >= to.min(year_start + 11) && *p >= from
                } else {
                    year_start == jan && x.first >= jan
                };
                if in_scope && x.b && x.cover >= 0 && x.first < *p && *p <= year_start + 11
                {
                    if cross_check {
                        cross_codes.insert(quote(code));
                    }
                    let last = cut_by_code.entry((code.clone(), p / 100)).or_insert((*p, x.first));
                    *last = (*last).max((*p, x.first));
                }
            }
        }
    }
    // 只有余额表确实列出空分户，才归入未挂主维度的分录。成员键仍保留原始组合。
    let mut empty_keys = BTreeMap::new();
    if aux && accounts.keys().any(|(_, d)| d.is_empty()) {
        for (code, v) in catalog(c, if q.exact_code { &q.code } else { "" })? {
            if !accounts.contains_key(&(code.clone(), String::new())) {
                continue;
            }
            let dim = if q.page == "辅助展开" {
                q.dim_filters.first().map(|(k, _)| k.as_str())
            } else {
                v["rule"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or(v["auto"].as_str())
            };
            if let Some(dim) = dim.filter(|k| !k.is_empty() && *k != "待核") {
                empty_keys.insert(code, dim.to_owned());
            }
        }
    }
    let mut cumulative_checks = BTreeMap::new();
    if cross_check {
        // 分户可以整年无发生。空的发生额仍需与同年的科目及分户原表分别核对。
        for &(last, first) in cut_by_code.values() {
            cumulative_checks.insert((first, last), BTreeMap::new());
        }
    }
    let mut monthly_checks = BTreeMap::new();
    let sql = if aux {
        let dim = flow_dims;
        format!("SELECT code,{dim},p,CASE WHEN min(name)=max(name) THEN min(name) ELSE '{NAME_CONFLICT}' END,sum(dr),sum(cr),min(src),min(line),CASE WHEN count(*) FILTER(WHERE (ifnull(dr,0)<>0 OR ifnull(cr,0)<>0) AND nullif(trim(qty),'') IS NULL)=0 THEN sum(CAST(qty AS REAL)) END,min(unit),max(unit),rawp,max(ifnull(dr,0)<>0 OR ifnull(cr,0)<>0) FROM entries WHERE {types} AND {cond} GROUP BY code,{dim},rawp")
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
        let member = (aux
            && month(p)
                >= if for_moves {
                    from / 100 * 100 + 1
                } else {
                    from
                }
            && month(p) <= to)
            .then(|| key.1.clone());
        let period = (p, r.get::<_, String>(11)?);
        let covers = |a: &Account| {
            a.points
                .range(normal(month(p))..normal(p / 100 * 100 + 100))
                .any(|((m, raw), x)| {
                    x.b && x.cover >= 0
                        && x.first <= p
                        && (*m % 100 <= 12 || *m == p && *raw == period.1)
                })
        };
        if aux && !accounts.get(&key).is_some_and(covers) {
            if dims::same_marks("",&key.1) && empty_keys
                .get(&key.0)
                .is_some_and(|dim| dim_value(&key.1, dim).is_none())
                && accounts
                    .get(&(key.0.clone(), String::new()))
                    .is_some_and(covers)
                && !index
                    .matching(p / 100, &key.0, &key.1)
                    .any(|d| accounts.get(&(key.0.clone(), d.into())).is_some_and(covers))
            {
                key.1.clear();
            } else if let Some(parent) = index.resolve(p / 100, &key.0, &key.1, |ds| {
                covers(&accounts[&(key.0.clone(), ds.to_owned())])
            }) {
                if selected(parent) || !selected(&key.1) {
                    key.1 = parent.to_owned();
                } else if q.page == "辅助展开" && p <= until {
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
        let d = i128::from(r.get::<_, Option<i64>>(4)?.unwrap_or_default());
        let t = i128::from(r.get::<_, Option<i64>>(5)?.unwrap_or_default());
        if matches!(q.page.as_str(),"跨科目汇总"|"辅助余额"|"余额") && (!aux || r.get::<_,bool>(12)?) {
            if let Some(a)=accounts.get_mut(&key) {
                let pair=a.activity.entry(p).or_default();
                pair.0+=d;
                pair.1+=t;
            }
        }
        if (cross_check || !cross_year && p / 100 == to / 100) && p % 100 <= 12 {
            let accumulate = |sums: &mut (i128, i128)| {
                sums.0 += d;
                sums.1 += t;
            };
            if count_year || cross_check {
                if let Some(&(last, first)) =
                    cut_by_code.get(&(key.0.clone(), p / 100)).filter(|&&(m, f)| f <= p && p <= m)
                {
                    let flows = cumulative_checks
                        .entry((first, last))
                        .or_insert_with(BTreeMap::new);
                    accumulate(flows.entry(key.clone()).or_default());
                }
            }
            if !cross_year && aux && !estimate && for_moves && p <= to {
                // 历史分户也参与缺户计数，只有当月发生额参与月表核对。
                let sums = monthly_checks.entry(key.clone()).or_default();
                if p == to {
                    accumulate(sums);
                }
            }
            let mut add = |k| {
                if cutoffs.get(&k).is_some_and(|last| p <= *last) {
                    accumulate(checks.entry(k).or_default());
                }
            };
            add(key.clone());
            if !aux {
                for parent in ancestors(&key.0) {
                    add((parent.to_owned(), String::new()));
                }
            }
        }
        if p > until {
            continue;
        }
        periods.insert(period.clone());
        let a = accounts.entry(key).or_default();
        a.record_name(
            r.get(3)?,
            p,
            name_at,
            !opening_names || p / 100 == from / 100,
            false,
        );
        let x = a.points.entry(period).or_default();
        if let Some(member) = member {
            x.members.push(member);
        }
        x.dr =
            x.dr.checked_add(r.get::<_, Option<i64>>(4)?.unwrap_or(0))
                .context("科目汇总金额超限")?;
        x.cr =
            x.cr.checked_add(r.get::<_, Option<i64>>(5)?.unwrap_or(0))
                .context("科目汇总金额超限")?;
        if !x.b {
            x.src = r.get(6)?;
            x.line = r.get(7)?;
            let qty = r.get::<_, Option<f64>>(8)?;
            x.missing_qty |= qty.is_none();
            x.qty += qty.unwrap_or_default();
            let unit: String = r.get(9)?;
            if x.j && x.unit != unit || unit != r.get::<_, String>(10)? {
                x.unit = "混合".into()
            } else {
                x.unit = unit;
            }
        }
        x.j = true;
    }
    if !aux {
        // 月汇总只留一个名称。仅当名称来自凭证时，按编码和选中的期间回查是否存在异名。
        let mut conflict = c.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM entries WHERE k='J' AND code=? AND p=? AND name<>'' AND name<>?)",
        )?;
        for ((code, _), a) in &mut accounts {
            if let Some((_, p, false)) = a.name_rank {
                if conflict.query_row(rusqlite::params![code, p.abs(), a.name], |r| {
                    r.get::<_, bool>(0)
                })? {
                    a.name = NAME_CONFLICT.into();
                }
            }
        }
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
    for r in super::audit::sets(
        c,
        &format!(
            "SELECT DISTINCT p,rawp FROM flows WHERE p BETWEEN {} AND {through}",
            start
        ),
    )? {
        periods.insert((r[0].parse()?, r[1].clone()));
    }
    let gaps = (from..=to)
        .filter(|m| (1..=12).contains(&(m % 100)) && !periods.contains(&normal(*m)))
        .collect::<Vec<_>>();
    let complete_journal = !cross_year && gaps.is_empty();
    let mut reversed_month = BTreeSet::new();
    let mut annual_verified = BTreeSet::new();
    let mut matched_years = BTreeMap::<String, i64>::new();
    let selected_codes = if cross_codes.is_empty() {
        String::new()
    } else {
        format!(" AND b.code IN ({})", cross_codes.into_iter().collect::<Vec<_>>().join(","))
    };
    let mut conflicts = BTreeSet::new();
    // 按科目选择核平原表。独立月表只证明当月冲净，不能据此推年初。
    for (first, last, flows) in cumulative_checks
        .into_iter()
        .map(|((first, p), f)| (first, p, f))
        .chain(std::iter::once((to, to, monthly_checks)))
    {
        let annual = first != last;
        if !aux || !q.raw_period.is_empty() || !annual && flows.is_empty() {
            continue;
        }
        let jan = last / 100 * 100 + 1;
        let can_verify =
            (cross_check || !flows.is_empty()) && (!annual || (first..=last).all(|m| periods.contains(&normal(m))));
        let mut verified = BTreeSet::new();
        // 缺项保留 NULL。四项中任一明确不等即冲突，只有四项全齐且相等才核平。
        for r in super::audit::sets(c, &format!("WITH detail AS (
            SELECT code,
                CASE WHEN count(*)=count(opening) THEN sum(opening) END o,
                CASE WHEN count(*)=count(dr) THEN sum(dr) END d,
                CASE WHEN count(*)=count(cr) THEN sum(cr) END t,
                CASE WHEN count(*)=count(closing) THEN sum(closing) END e
            FROM entries h WHERE k='H' AND p={last} AND firstp={first} AND cover>=0 {skip}
            GROUP BY code HAVING max(cover)<={last} AND max(included)='[]'
        ) SELECT b.code,(b.opening,b.dr,b.cr,b.closing)=(h.o,h.d,h.t,h.e),
            NOT EXISTS(SELECT 1 FROM issues i WHERE i.code=b.code AND i.p={last} AND i.item='年初依据')
            AND NOT EXISTS(SELECT 1 FROM entries j WHERE j.code=b.code AND j.p BETWEEN {jan}+12 AND {jan}+98)
            AND NOT EXISTS(SELECT 1 FROM issues i WHERE i.code=b.code AND i.p IN ({last},{jan}+11)
              AND i.item IN ('年初冲突','期末冲突'))
          FROM entries b JOIN detail h ON h.code=b.code
          WHERE b.k='B' AND b.p={last} AND b.firstp={first} AND b.cover BETWEEN 0 AND {last} AND b.included='[]'{selected_codes}"))? {
            // 缺年度主账可另核月表，已知的账表差额不能由月表消除。
            if annual && cut_by_code.get(&(r[0].clone(),last/100))!=Some(&(last,first)) {continue;}
            if r[1] == "0" {
                conflicts.insert(r[0].clone());
            } else if can_verify && r[1] == "1" && r[2] == "1"
                && !conflicts.contains(&r[0]) && !annual_verified.contains(&r[0])
            {
                verified.insert(r[0].clone());
            }
        }
        if !can_verify {
            continue;
        }
        for (key, a) in &accounts {
            if !verified.contains(&key.0) {
                continue;
            }
            let (d, t) = flows.get(key).copied().unwrap_or_default();
            if let Some(x) = a.points.get(&normal(last)).filter(|x| x.b) {
                if x.first != first || x.cover < 0 {
                    verified.remove(&key.0);
                } else if (x.has_flow || x.open.is_some() && x.close.is_some())
                    && !x.matches_flow(d, t)
                {
                    conflicts.insert(key.0.clone());
                }
            }
        }
        verified.retain(|code| !conflicts.contains(code));
        let listed = |a: &Account| {
            a.points.get(&normal(last)).is_some_and(|x| {
                x.b && x.first == first && (0..=last).contains(&x.cover) && x.included.is_empty()
            })
        };
        if cross_check {
            // 跨年按各年度原有组合核对。未列入本年辅助表的分录不能由其他分户补足。
            for key in flows.keys() {
                if !accounts.get(key).is_some_and(listed) {
                    verified.remove(&key.0);
                }
            }
            let mut matched = BTreeSet::new();
            for ((code, ds), a) in &accounts {
                if verified.contains(code) && listed(a) && selected(ds) {
                    matched.insert(code);
                }
            }
            for code in matched {
                *matched_years.entry(code.clone()).or_default() += 1;
            }
            continue;
        }
        let mut omitted = BTreeMap::new();
        // 先合并分录和原表分户，再按本次核验期间排除已列户。
        let table_only = table_keys.iter().filter(|k| !flows.contains_key(*k));
        for key in flows.keys().chain(table_only) {
            let (code, ds) = key;
            if !verified.contains(code) || accounts.get(key).is_some_and(listed) {
                continue;
            }
            if omitted.insert(code, key).is_some()
                || flows.get(key) != Some(&(0, 0))
                || ds.is_empty()
                || index.matching(to / 100, code, ds).any(|other| {
                    accounts
                        .get(&(code.clone(), other.to_owned()))
                        .is_some_and(listed)
                })
            {
                verified.remove(code);
            }
        }
        for (code, key) in omitted {
            if verified.contains(code) {
                let Some(a) = accounts.get_mut(key) else {
                    continue;
                };
                if annual {
                    a.carry.insert(
                        first - 1,
                        (Some(0), "分户累计红冲归零，主账与分户四项核平".into()),
                    );
                } else {
                    reversed_month.insert(key.clone());
                }
            }
        }
        if annual {
            annual_verified.extend(verified);
        }
    }
    for a in accounts.values_mut() {
        a.roll_entries = roll_entries;
    }
    let mut coverage = BTreeMap::new();
    if aux && !index.0.is_empty() {
        coverage = index.coverage(
            &accounts,
            from,
            to,
            selected,
            q.page == "辅助明细",
            |a, inactive, p| closing(a, inactive, &periods, p, estimate).0,
        );
        for (key, plan) in &mut coverage {
            for (p, target) in &plan.remove {
                let old = accounts
                    .get_mut(key)
                    .context("缺少被覆盖的分户")?
                    .points
                    .remove(p)
                    .context("缺少被覆盖的分户月份")?;
                // 保留被覆盖月表所附的凭证，供拆月滚算和按原始成员联查。
                if let Some(dest) = target.as_ref().filter(|_| old.j) {
                    let x = accounts
                        .get_mut(dest)
                        .context("缺少承接分户")?
                        .points
                        .entry(p.clone())
                        .or_default();
                    x.j = true;
                    x.dr = x.dr.checked_add(old.dr).context("科目汇总金额超限")?;
                    x.cr = x.cr.checked_add(old.cr).context("科目汇总金额超限")?;
                    x.members.extend(old.members);
                }
            }
            let a = accounts.get_mut(key).unwrap();
            a.inactive = std::mem::take(&mut plan.inactive);
            a.flow_only = plan.flow_only
                && (plan.covered_open && plan.covered_close || !a.points.values().any(|x| x.b));
        }
        accounts.retain(|_, a| !a.points.is_empty());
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
        }
    }
    if !aux {
        // 只承认体检已核实的区间起点为零，各月仍按实际分录滚算。
        for r in super::audit::sets(c, &format!("SELECT code,json_extract(evidence,'$.from'),
            (SELECT name FROM flows WHERE code=i.code AND p BETWEEN json_extract(i.evidence,'$.from') AND i.p ORDER BY p LIMIT 1),
            json_extract(evidence,'$.parent')
            FROM issues i WHERE item='红冲归零' AND p BETWEEN {to} AND {to}/100*100+12
            AND json_extract(evidence,'$.kind')='B' AND json_extract(evidence,'$.balanceZero')=1
            AND json_extract(evidence,'$.from') BETWEEN {to}/100*100+1 AND max({to}/100*100+1,{from}) AND {}", code_filter(q)))? {
            let a = accounts.entry((r[0].clone(), String::new())).or_default();
            if a.name.is_empty() {
                a.name = r[2].clone();
            }
            let label = if r[3].is_empty() { UNLISTED_ZERO } else { "原表未列·红冲归零（余额推算） · 上级四项核平" };
            a.carry.insert(r[1].parse::<i64>()? - 1, (Some(0), label.into()));
        }
        if directory.is_empty(){add_parents(&mut accounts);}
    }
    // 下级原表只能证明有调整，不能把下级余额再加到上级原表。
    let mut adjusted_parents = BTreeSet::new();
    for ((code, ds), a) in &accounts {
        for ((p, _), x) in &a.points {
            if p % 100 <= 12 || x.adjustment(*p).is_none() {
                continue;
            }
            for parent in path_for(&directory,code).into_iter().chain(std::iter::once(code.as_str())) {
                if !aux {
                    if parent != code {
                        adjusted_parents.insert(((parent.to_owned(), String::new()), p / 100));
                    }
                } else {
                    for obj in index
                        .matching(p / 100, parent, ds)
                        .chain(std::iter::once(""))
                    {
                        adjusted_parents.insert(((parent.to_owned(), obj.to_owned()), p / 100));
                    }
                }
            }
        }
    }
    for (key, year) in adjusted_parents {
        if let Some(a) = accounts.get_mut(&key) {
            a.child_adjustments.insert(year);
        }
    }
    // 上级已有原表数时仅补充分录汇总，不能再加下级余额。
    if !aux {
        let stack=accounts.keys().map(|k|k.0.clone()).collect::<BTreeSet<_>>();
        let mut sums: BTreeMap<(String, (i64, String)), (i64, i64)> = BTreeMap::new();
        let mut children: BTreeMap<String, Vec<_>> = BTreeMap::new();
        for ((code, _), a) in &accounts {
            let ancestors = path_for(&directory,code).into_iter().filter_map(|s| stack.get(s));
            if let Some(parent) = ancestors.clone().next_back() {
                children
                    .entry(parent.clone())
                    .or_default()
                    .push((code.clone(), String::new()));
            }
            for parent in ancestors {
                for (p, x) in &a.points {
                    if x.j {
                        let total = sums.entry((parent.clone(), p.clone())).or_default();
                        total.0 = total.0.checked_add(x.dr).context("科目汇总金额超限")?;
                        total.1 = total.1.checked_add(x.cr).context("科目汇总金额超限")?;
                    }
                }
            }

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
    let items = if roll_entries || q.page.is_empty() || q.page == "月间" {
        "'红冲归零'"
    } else {
        "'年初冲突','年初依据','期末冲突','红冲归零'"
    };
    for r in super::audit::sets(c,&format!("SELECT code,coalesce(json_extract(evidence,'$.dims'),''),item,p,json_extract(evidence,'$.from'),json_extract(evidence,'$.verifiedOpening'),json_extract(evidence,'$.cover'),json_extract(evidence,'$.included') FROM issues WHERE p BETWEEN {start} AND {through} AND item IN ({items}) AND json_extract(evidence,'$.kind')='{kind}' ORDER BY item='年初冲突'"))?{
        let key=(r[0].clone(),r[1].clone());
        let p=r[3].parse()?;
        let first=r[4].parse()?;
        let Some(a)=accounts.get_mut(&key) else {continue};
        let mut value=r[5].parse().ok();
        if matches!(r[2].as_str(), "年初冲突" | "年初依据") {
            for x in a.points.values_mut().filter(|x| x.b && x.first == first) {
                x.open = value;
            }
        }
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
    let mut seen = accounts.iter().map(|(k,a)|(k.0.as_str(),a.name.as_str())).collect::<BTreeMap<_,_>>();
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
        let parents = path_for(&directory,code).into_iter()
            .filter_map(|s| seen.get(s).map(|n| (s, *n)))
            .collect::<Vec<_>>();
        seen.insert(code.as_str(), a.name.as_str());
        let level = parents.len() + 1;
        let full = names.full(c, code, &a.name)?.unwrap_or_else(|| {
            parents
                .iter()
                .take_while(|(_, n)| n.is_empty() || !a.name.starts_with(*n))
                .map(|(_, n)| *n)
                .chain([a.name.as_str()])
                .collect::<Vec<_>>()
                .join("/")
        });
        let visible = parents
            .iter()
            .all(|(s, _)| q.expand.iter().any(|k| k == *s))
            || level <= q.level.max(1)
            || !q.search.is_empty()
            || !q.code.is_empty()
            || aux;
        if q.exact_code && !q.code.is_empty() && code != &q.code
            || !visible
            || !q.code.is_empty() && code != &q.code && !path_for(&directory,code).contains(&q.code.as_str())
            || !(code.contains(&q.search) || full.contains(&q.search))
            || !selected(ds) && q.page != "辅助展开"
        {
            continue;
        }
        // 历史凭证的标签也能用于本年滚算。仅保留该组合，不能拆用较粗分户的余额。
        let historical = aux
            && !q.dim_filters.is_empty()
            && cumulative_codes.contains(code)
            && from % 100 > 1
            && a.points
                .range(normal(from / 100 * 100 + 1)..normal(from))
                .any(|(_, x)| x.j);
        if aux
            && !q.dim_filters.is_empty()
            && !historical
            && (estimate || !a.carry.contains_key(&(from / 100 * 100)))
            && !a.points.iter().any(|((p, _), x)| {
                x.b && x.cover >= 0 && x.first <= to && *p > end && x.open.is_some()
                    || month(*p) <= to
                        && (month(*p) >= from
                            || x.b && x.cover >= 0 && *p / 100 == from / 100 && x.close.is_some())
            })
        {
            continue;
        }
        let plan = coverage
            .remove(&(code.clone(), ds.clone()))
            .unwrap_or_default();
        if a.inactive.contains(&from)
            && a.inactive.contains(&to)
            && !a
                .points
                .range(normal(from)..=normal(end))
                .any(|(_, x)| x.j || x.b && x.cover >= 0)
        {
            continue;
        }
        let unsupported = |at: i64| {
            let year = at / 100;
            aux && !q.dim_filters.is_empty()
                && (estimate || !a.carry.contains_key(&(year * 100)))
                && a.inactive.range(year * 100 + 1..=at).next().is_none()
                && (anchored.contains(&(code.clone(), year))
                    || !a.points.keys().any(|(p, _)| p / 100 == year))
                && !a.points.iter().any(|((p, _), x)| {
                    p / 100 == year
                        && x.b
                        && x.cover >= 0
                        && (x.open.is_some() || x.close.is_some())
                })
        };
        let (mut open, mut close, mut label) = if original_month {
            let open = a
                .points
                .values()
                .find_map(|x| x.open.filter(|_| x.first == from));
            let close = a.points.get(&normal(to)).and_then(|x| x.close);
            (
                open,
                close,
                if open.is_some() || close.is_some() {
                    "原表时点余额"
                } else {
                    "已导入分录"
                }
                .to_owned(),
            )
        } else if a.flow_only {
            (None, None, String::from("余额见辅助分项，发生额按凭证列示"))
        } else {
            let (open, open_label) = amount_at(&accounts, a, &periods, from - 1, estimate, true)?;
            let (close, mut label) = amount_at(&accounts, a, &periods, to, estimate, false)?;
            if estimate && open_label.contains(SOURCE) && !label.contains(SOURCE) {
                label.push_str(&format!(" · 期初{open_label}"));
            }
            (open, close, label)
        };
        if let Some(items) = controls
            .get(&(code.clone(), ds.clone()))
            .filter(|_| !original_month)
        {
            for (item, p, f, verified) in items {
                match item.as_str() {
                    "红冲归零" if from == *f && to == *p => {
                        open = Some(0);
                        close = *verified;
                        if let Some((_, source)) = a.carry.get(&(from - 1)) {
                            label = source.clone();
                        }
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
        if unsupported(from)
            || aux
                && !q.dim_filters.is_empty()
                && a.points
                    .values()
                    .any(|x| x.b && x.first == from && x.open.is_none() && x.cover >= 0)
        {
            open = None;
        }
        if unsupported(to)
            || aux
                && !q.dim_filters.is_empty()
                && a.points
                    .get(&normal(to))
                    .is_some_and(|x| x.b && x.close.is_none() && x.cover >= 0)
        {
            close = None;
        }
        // 明细按每段实际有效期取起点。分户交出余额后再次发生独立业务，才能从零起算。
        // 显式开启无表零起点推算时沿用原约定，已有原表的分户仍须核对覆盖。
        let gap = gaps
            .first()
            .filter(|_| !roll_entries && (!estimate || a.points.values().any(|x| x.b)));
        if matches!(q.page.as_str(), "明细" | "辅助明细")
            && (!a.inactive.is_empty() || gap.is_some())
        {
            let mut starts = Vec::new();
            for p in from..=to {
                if a.inactive.contains(&p) && !plan.month_end.contains(&p) {
                    if p == from
                        || !a.inactive.contains(&(p - 1))
                        || plan.month_end.contains(&(p - 1))
                    {
                        starts.push((p, None));
                    }
                } else if gap.is_some_and(|gap| *gap < p) {
                    // 缺月之后逐月重新找原表依据，不能继承断点前的逐笔余额。
                    let value = amount_at(&accounts, a, &periods, p - 1, false, true)?.0;
                    starts.push((p, value));
                } else if a.inactive.contains(&(p - 1)) {
                    let mut values = a
                        .points
                        .values()
                        .filter(|x| x.b && x.cover >= 0 && x.first == p)
                        .map(|x| x.open);
                    let opening = match values.next() {
                        Some(v) => v.filter(|_| values.all(|n| n == v)),
                        None => Some(0),
                    };
                    starts.push((p, opening));
                }
            }
            if end > to && gap.is_some() && gaps.contains(&to) {
                // 调整前只能接续明确不含调整的十二月期末，不能叠加已含调整的余额。
                let before = a.points.get(&normal(to)).and_then(|x| {
                    x.close
                        .filter(|_| x.cover == to && x.included.is_empty() && !x.conflict)
                });
                starts.push((to + 1, before));
            }
            table
                .running_starts
                .insert((code.clone(), ds.clone()), starts);
        }
        // 余额已整体移交，区间两端只由各自当时的分户贡献。
        if a.inactive.contains(&from) && !plan.month_end.contains(&from) {
            open = Some(0);
            label.push_str(" · 期初见原分户");
        }
        if plan.covered_open {
            open = None;
        }
        if plan.covered_close {
            close = None;
        }
        if aux && (open.is_none() || close.is_none()) {
            label.push_str(" · 原账缺少对应分户余额依据");
        }
        let adjusted = end > to && a.has_adjustments(to / 100);
        if adjusted && !label.contains("含调整期数据") {
            label.push_str(" · 含调整期数据")
        }
        let (mut dr, mut cr) = (0i64, 0i64);
        let key = (code.clone(), ds.clone());
        let scope_verified = matched_years.get(code) == Some(&(to / 100 - from / 100 + 1))
            && !conflicts.contains(code) && !plan.conflict && !plan.missing_detail
            && (q.page == "跨科目汇总" || (from / 100..=to / 100).all(|yr|
                a.points.iter().any(|((p,_),x)| p / 100 == yr && x.b && x.cover >= 0)));
        let verified = scope_verified || complete_journal
            && (!aux || open.is_some() && close.is_some())
            && cutoffs.get(&key).is_none_or(|&last| {
                let Some(x) = a.points.get(&normal(last)) else {
                    return false;
                };
                let (d, t) = checks.get(&key).copied().unwrap_or_default();
                (jan..=last).all(|m| periods.contains(&normal(m)))
                    && x.has_flow
                    && x.matches_flow(d, t)
                    && x.cover <= last
                    && x.included.is_empty()
            });
        let mut available = verified
            || estimate
                && (!aux || q.dim_filters.is_empty())
                && !a
                    .points
                    .iter()
                    .any(|((p, _), x)| x.b && x.first <= to && month(*p) >= from);
        let mut qty = 0.;
        let mut units = BTreeSet::new();
        let mut missing_qty = false;
        // 辅助分项或跨年查询可直接采用完整落入范围的累计表。
        let mut uncertain = false;
        let mut missing_adjustment = false;
        let mut cumulative = BTreeMap::new();
        if !journal_month && (cross_year || aux) {
            for ((p, _), x) in &a.points {
                if x.has_flow
                    && x.first >= from
                    && x.first <= *p
                    && x.first / 100 == p / 100
                    && *p <= to
                    && p % 100 <= 12
                    && x.cover >= 0
                {
                    if x.cover == 0
                        && x.included.is_empty()
                        && p % 100 == 12
                        && a.has_adjustments(p / 100)
                    {
                        uncertain = true;
                        continue;
                    }
                    if x.first < *p {
                        cumulative.insert(p / 100, (*p, x));
                    }
                }
            }
        }
        let mut price = String::new();
        let (mut src, mut line) = (0, 0);
        // 月度分析只汇总本月原始分录。余额表发生额仅用于对照。
        if journal_month {
            available = periods.range(normal(from)..normal(end+1)).next().is_some();
        }
        for ((p, key), x) in &a.points {
            let p = *p;
            if month(p) < from || month(p) > to {
                continue;
            }
            if journal_month {
                if x.j {
                    dr=dr.checked_add(x.dr).context("月度借方金额超限")?;
                    cr=cr.checked_add(x.cr).context("月度贷方金额超限")?;
                    src=x.src;
                    line=x.line;
                    available=true;
                }
                continue;
            }
            if let Some(&(last, b)) = cumulative.get(&(p / 100)) {
                if p >= b.first && (p <= last || p % 100 > 12 && b.covers(p, key)) {
                    if p == last {
                        dr = dr.checked_add(b.d).context("科目汇总金额超限")?;
                        cr = cr.checked_add(b.t).context("科目汇总金额超限")?;
                        available = true;
                        missing_qty |= b.missing_qty;
                        units.insert(b.unit.clone());
                        qty += b.qty;
                        src = b.src;
                        line = b.line;
                    }
                    continue;
                }
            }
            if p % 100 > 12
                && a.points.get(&normal(p / 100 * 100 + 12)).is_some_and(|b| {
                    b.has_flow && b.cover >= 0 && b.first == p / 100 * 100 + 12 && b.covers(p, key)
                })
            {
                continue;
            }
            if p % 100 > 12
                && !x.j
                && !x.has_flow
                && x.adjustment(p).is_some_and(|(close, open)| close != open)
                && !a.points.get(&normal(to)).is_some_and(|b| {
                    b.has_flow && b.first == from && b.cover >= 0 && b.covers(p, key)
                })
            {
                missing_adjustment = true;
            }
            if x.j {
                if x.has_flow
                    && x.first == p
                    && x.cover >= 0
                    && !(p % 100 == 12 && a.has_adjustments(p / 100))
                    && (x.d, x.t) != (x.dr, x.cr)
                {
                    label.push_str(&format!(" · {p} 账表发生额不符待核"));
                }
                // 同一个月不因查询起止改变而切换来源。调整期另按覆盖清单去重。
                let (d, t) = if x.has_flow
                    && x.first == p
                    && x.cover >= 0
                    && !(adjusted && p == to && x.cover == 0 && x.included.is_empty())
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
            if !x.unit.is_empty() || cross_year && (x.j || x.has_flow) {
                missing_qty |= x.missing_qty;
                units.insert(x.unit.clone());
                qty += x.qty
            }
            if a.points.len() == 1 {
                price = x.price.clone()
            }
            src = x.src;
            line = x.line;
        }
        if journal_month {
            if !available {
                label.push_str(" · 该月未见分录");
            } else if a.points.get(&normal(to)).is_some_and(|x|
                x.has_flow && x.first == from && !adjusted && (x.d,x.t)!=(dr,cr)) {
                label.push_str(" · 账表发生额不符待核");
            }
            if roll_entries && !plan.covered_open && !plan.covered_close && !a.flow_only {
                // 年初余额只取一次。中间月份即使另有原表，也不能替换逐笔计算的发生额。
                let starts=a.points.values().filter(|x| x.b && x.first==jan && x.cover>=0)
                    .filter_map(|x| x.open).collect::<BTreeSet<_>>();
                if starts.len()==1 && a.inactive.range(jan..=to).next().is_none() {
                    let mut amount=i128::from(*starts.first().unwrap());
                    for (_,x) in a.points.range(normal(jan)..normal(from)) {
                        if x.j { amount+=i128::from(x.dr)-i128::from(x.cr); }
                    }
                    open=Some(i64::try_from(amount).context("月初余额超限")?);
                    close=Some(i64::try_from(amount+i128::from(dr)-i128::from(cr)).context("月末余额超限")?);
                    label=String::from("年初余额按分录推算") + label.find(" · ").map(|i| &label[i..]).unwrap_or("");
                    if a.points.get(&normal(to)).is_some_and(|x|x.b && x.close.is_some() && x.close!=close && !adjusted) {
                        label.push_str(" · 期末与原表不符待核");
                    }
                } else if starts.len()>1 {
                    open=None;
                    close=None;
                    label.push_str(" · 年初余额冲突待核");
                } else if let (Some(o),Some(e))=(open,close) {
                    if i128::from(o)+i128::from(dr)-i128::from(cr)!=i128::from(e) {
                        open=None;
                        close=None;
                        label.push_str(" · 起算余额与分录不符待核");
                    }
                }
            }
        } else if let Some(x) = a.points.get(&normal(to)).filter(|x| {
            x.has_flow
                && x.first == from
                && x.cover >= 0
                && !(adjusted && x.cover == 0 && x.included.is_empty())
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
        } else if !available
            && a.points
                .values()
                .any(|x| x.first < from && x.b && x.first > 0 && x.first / 100 == to / 100)
            && !a.points.values().any(|x| x.j)
        {
            label.push_str(" · 累计表无法拆月")
        }
        // 未核实覆盖范围时只能使用完整的序时账，不能把调整额叠加到未知口径的余额表。
        if !journal_month && adjusted
            && a.points
                .get(&normal(to))
                .is_some_and(|x| x.b && x.cover <= 0 && x.included.is_empty() && !x.j)
        {
            available = false;
        }
        if missing_adjustment {
            available = false;
            label.push_str(" · 调整期借贷发生额缺依据");
            table.incomplete_flows.insert((code.clone(), ds.clone()));
        }
        if uncertain {
            available = false;
            label.push_str(" · 调整期覆盖待核，跨年发生额缺依据");
            table.incomplete_flows.insert((code.clone(), ds.clone()));
        }
        let filtered_aux = aux && !q.dim_filters.is_empty();
        if filtered_aux || !gaps.is_empty() && (from < to || adjusted) {
            if filtered_aux
                && !historical
                && !available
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
            let mut covered = a.inactive.clone();
            for ((p, _), x) in &a.points {
                if p % 100 > 12 {
                    continue;
                }
                if x.j {
                    covered.insert(*p);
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
                    covered.extend(x.first..=*p);
                }
            }
            let expected = (to / 100 - from / 100) * 12 + to % 100 - from % 100 + 1;
            if gaps.iter().any(|p| !covered.contains(p))
                || filtered_aux
                    && (!available
                        || from > to
                        || !verified && (covered.range(from..=to).count() as i64) < expected)
            {
                label.push_str(" · 发生额资料不全");
                table.incomplete_flows.insert((code.clone(), ds.clone()));
            }
        }
        // 余额已另列或已证实两端为零才可跳过，未知分户交给重分类核对。
        if for_moves
            && itemized.contains(code)
            && (a.flow_only
                || reversed_month.contains(&key)
                || open == Some(0) && close == Some(0) && !a.points.values().any(|x| x.b))
        {
            continue;
        }
        let mut both=false;
        if matches!(q.page.as_str(),"跨科目汇总"|"辅助余额"|"余额") &&
            (scope_verified || a.points.values().any(|x| x.sides.is_some() || x.net_only)) {
            let mut sides=[a.sides(from,true,open,&periods),a.sides(to,false,close,&periods)];
            both=sides.iter().flatten().any(|x| *x!=[0,0]);
            if let Some([d,c])=sides[0] {open=d.checked_sub(c);}
            if let Some([d,c])=sides[1] {close=d.checked_sub(c);}
            // 合计只加该时点实际存在的分户，不给其他年份新增的细项补历史余额。
            if q.page == "跨科目汇总" && scope_verified {
                for (side, at) in sides.iter_mut().zip([from,to]) {
                    if !a.points.keys().any(|(p,_)| p / 100 == at / 100) {
                        *side = Some([0,0]);
                    }
                }
            }
            table.balance_sides.insert(key.clone(),sides);
        }
        if q.zero && close == Some(0)
            || q.idle && dr == 0 && cr == 0
            || q.hide_all_zero && available && !both && (open, dr, cr, close) == (Some(0), 0, 0, Some(0))
        {
            continue;
        }
        if plan.conflict {
            label.push_str(" · 跨分户月表与累计发生额待核");
            table.incomplete_flows.insert((code.clone(), ds.clone()));
        }
        if plan.missing_detail {
            label.push_str(" · 缺少分项凭证依据");
        }
        if aux {
            let mut members = plan.members;
            for ((p, _), x) in &a.points {
                members.extend(x.members.iter().map(|s| (*p, s.clone())));
            }
            if members.is_empty()
                && !ds.is_empty()
                && (plan.missing_detail || available && (dr != 0 || cr != 0))
            {
                // 没有可归属的分录时，仅给界面限定原表月份，不能回退到其他月。
                let scope = a
                    .points
                    .iter()
                    .filter(|((p, _), x)| {
                        x.b && x.cover >= 0 && month(*p) >= from && month(*p) <= to
                    })
                    .map(|((p, _), _)| (*p, ds))
                    .collect::<Vec<_>>();
                if !scope.is_empty() {
                    if !plan.missing_detail {
                        label.push_str(" · 缺少分项凭证依据");
                    }
                    table.row_meta.insert(
                        json!([code, ds]).to_string(),
                        json!({"auxKeys":[ds],"auxPeriodKeys":scope}),
                    );
                }
            } else if !members.is_empty() {
                if !plan.transferred.is_empty() {
                    table
                        .aux_transfers
                        .insert((code.clone(), ds.clone()), plan.transferred);
                }
                table
                    .aux_members
                    .insert((code.clone(), ds.clone()), members);
            }
        }
        if opening_names {
            // 与 amount_at 选用同一张期初原表。无原表时不把期末来源当作期初证据。
            (src, line) = a
                .points
                .values()
                .find(|x| x.first == from && x.open.is_some() && x.cover >= 0 && x.open == open)
                .or_else(|| {
                    a.points
                        .get(&normal(from - 1))
                        .filter(|x| x.close.is_some() && x.close == open && x.cover >= 0)
                })
                .map_or((0, 0), |x| (x.src, x.line));
        }
        if let Some(lines) = sources.get(&(src, line)) {
            label.push_str(&format!(" · 由原表 {} 行汇总", lines.len()));
            table
                .row_meta
                .entry(json!([code, ds]).to_string())
                .or_default()["sourceLines"] = json!(lines);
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
            if !uncertain
                && !missing_adjustment
                && !missing_qty
                && units.len() == 1
                && !units.contains("")
                && !units.contains("混合")
            {
                qty.to_string()
            } else {
                String::new()
            },
            if units.contains("") {
                String::new()
            } else {
                units.into_iter().collect::<Vec<_>>().join("/")
            },
            price,
            label,
            src.to_string(),
            line.to_string(),
        ]);
    }
    if !aux {
        // 无原表的上级也可能只有下级月表，未提供序时账。按直接下级自底向上汇总一次。
        if accounts
            .values()
            .any(|a| !a.children.is_empty() && !a.points.values().any(|x| x.b))
        {
            let mut amounts = row_amounts(&result)?;
            for row in result.iter_mut().rev() {
                let a = &accounts[&(row[0].clone(), String::new())];
                if a.children.is_empty()
                    || a.points.values().any(|x| x.b)
                    || !a.children.iter().all(|key| amounts.contains_key(&key.0))
                {
                    continue;
                }
                let mut total = Amounts::default();
                for key in &a.children {
                    total.add(amounts[&key.0], false)?;
                }
                row[6] = total.0[1].map(money).unwrap_or_default();
                row[7] = total.0[2].map(money).unwrap_or_default();
                let key = (row[0].clone(), String::new());
                if total.0[1].is_some()
                    && total.0[2].is_some()
                    && a.children
                        .iter()
                        .all(|k| !table.incomplete_flows.contains(k))
                {
                    table.incomplete_flows.remove(&key);
                    row[13] = row[13].replace(" · 发生额资料不全", "");
                }
                amounts.insert(row[0].clone(), total);
            }
        }
        let candidates = result
            .iter()
            .filter(|r| {
                summary_label(&r[0], &r[1])
                    && !accounts[&(r[0].clone(), String::new())]
                        .points
                        .iter()
                        .any(|((p, _), x)| x.j && *p >= from && *p <= end)
            })
            .map(|r| r[0].clone())
            .collect::<Vec<_>>();
        if !candidates.is_empty() {
            let amounts = row_amounts(&result)?;
            let excluded = non_leaves(&amounts, &candidates)?;
            table
                .summaries
                .extend(candidates.into_iter().filter(|k| excluded.contains_key(k)));
        }
        if q.page != "余额" {
            result.retain(|r| !table.summaries.contains(&r[0]));
        }
    }
    table.rows = result;
    table.sort(q);
    Ok(table)
}

fn row_amounts(rows: &[Vec<String>]) -> Result<BTreeMap<String, Amounts>> {
    rows.iter()
        .map(|r| Ok((r[0].clone(), Amounts::read(r)?)))
        .collect()
}

pub(crate) type Paths = BTreeMap<String, Vec<String>>;

fn totals(table: &Table, paths: &Paths) -> Result<Value> {
    let rows = &table.rows;
    let summaries = &table.summaries;
    let mut sums = [0i64; 6];
    let mut known = [!rows.is_empty(); 3];
    let mut partial = false;
    let mut consistent = [true; 3];
    let mut unchecked = Vec::new();
    let amounts = row_amounts(rows)?;
    let mut branches = BTreeMap::<String, Amounts>::new();
    let mut included = [!rows.is_empty(); 4];
    for (code, amount) in &amounts {
        if let Some(parent) = paths[code].iter().rev().find(|p| amounts.contains_key(*p)) {
            branches
                .entry(parent.clone())
                .or_default()
                .add(*amount, false)?;
        }
    }
    let mut diffs = Vec::new();
    let mut leaf = Amounts::default();
    for r in rows {
        if summaries.contains(&r[0]) && rows.iter().any(|x| summary_member(&r[0], &x[0])) {
            continue;
        }
        if paths[&r[0]].first().is_some_and(|s|s=="未确认上级"){
            partial=true;
            unchecked.push(&r[0]);
            continue;
        }
        let amount = amounts[&r[0]];
        let [opening, debit, credit, closing] = amount.0;
        known[0] &= opening.is_some();
        known[1] &= debit.is_some() && credit.is_some();
        partial |= table
            .incomplete_flows
            .contains(&(r[0].clone(), String::new()));
        known[2] &= closing.is_some();
        if let Some(&total) = branches.get(&r[0]) {
            let mut delta = amount;
            delta.add(total, true)?;
            if delta.0.contains(&None) {
                unchecked.push(&r[0]);
            }
            let [o, d, c, e] = delta.0.map(|v| v.is_some_and(|n| n != 0));
            if o || d || c || e {
                consistent[0] &= !o;
                consistent[1] &= !d && !c;
                consistent[2] &= !e;
                let mut v = delta.data(&r[1]);
                v["code"] = json!(r[0]);
                diffs.push(v);
            }
        } else {
            leaf.add(amount, false)?;
        }
        if paths[&r[0]]
            .iter()
            .any(|s| amounts.contains_key(s) && !summaries.contains(s))
        {
            continue;
        }
        for (ok, value) in included.iter_mut().zip(amount.0) {
            *ok &= value.is_some();
        }
        let [a, dr, cr, b] = amount.0.map(Option::unwrap_or_default);
        let [o,e]=table.balance_sides.get(&(r[0].clone(),String::new())).copied()
            .unwrap_or([Some([a.max(0), -a.min(0)]),Some([b.max(0), -b.min(0)])]);
        included[0]&=o.is_some();
        included[3]&=e.is_some();
        let [od,oc]=o.unwrap_or_default();
        let [ed,ec]=e.unwrap_or_default();
        for (s, x) in sums
            .iter_mut()
            .zip([od,oc,dr,cr,ed,ec])
        {
            *s = s.checked_add(x).context("全账合计超限")?;
        }
    }
    let [open, dr, cr, end] = leaf.0;
    let complete = !partial && known.iter().all(|&v| v);
    let balanced = [
        known[0].then_some(consistent[0] && open == Some(0)),
        (known[1] && !partial).then_some(consistent[1] && dr == cr),
        known[2].then_some(consistent[2] && end == Some(0)),
    ];
    let reason = if !complete {
        "资料不完整"
    } else if !diffs.is_empty() {
        "上下级科目金额不一致"
    } else if open != Some(0) || end != Some(0) || dr != cr {
        "末级科目借贷不平"
    } else {
        ""
    };
    let [o, debit, credit, closing] = included;
    let [a, b, d, h, e, f] =
        std::array::from_fn(|i| [o, o, debit, credit, closing, closing][i].then(|| money(sums[i])));
    Ok(json!({
        "openingDr":a,"openingCr":b,"dr":d,"cr":h,"closingDr":e,"closingCr":f,
        "openingBalanced":balanced[0],"movementBalanced":balanced[1],"closingBalanced":balanced[2],
        "complete":complete,"balanced":complete.then_some(reason.is_empty()),
        "parentChildDiff":diffs,"parentChildUnchecked":unchecked,"balanceReason":reason
    }))
}
pub(crate) fn catalog(c: &Connection, code: &str) -> Result<BTreeMap<String, Value>> {
    let mut map = BTreeMap::<String, (String, BTreeSet<String>)>::new();
    let inherited = crate::importer::preferences(c, "entries")?;
    let mut unknown = BTreeSet::new();
    let mut st = c.prepare(&format!(
        "SELECT DISTINCT code,name,dims,main='待核' FROM entries WHERE (dims!='' OR k='H' AND cover>=0) {}",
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
            || crate::importer::dims::parts(&raw).any(|s| dims::unparsed(&raw, s))
        {
            unknown.insert(code.clone());
        }
        let item = map.entry(code).or_insert((r.get(1)?, BTreeSet::new()));
        item.1
            .extend(dimensions(&raw).filter_map(|x| x.split_once(':').map(|(k, _)| k.to_string())));
    }
    let present = map.keys().cloned().collect::<BTreeSet<_>>();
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
        let business = dims
            .iter()
            .filter(|s| !matches!(s.as_str(), "补充资料" | "主表项目"))
            .collect::<Vec<_>>();
        let auto = inherited.get(&code).cloned().unwrap_or_else(|| {
            if business.len() == 1 {
                business[0].clone()
            } else {
                crate::importer::parse::primary(&code, &name, &keys, "", dims.len()).0
            }
        });
        let status = if dims.is_empty() && rule.is_empty() && !unknown.contains(&code) {
            "未挂辅助"
        } else if !rule.is_empty() && dims.contains(&rule) {
            "已指定"
        } else if !rule.is_empty() || auto == "待核" || auto.is_empty() || unknown.contains(&code)
        {
            "待核"
        } else {
            "自动"
        };
        out.insert(
            code.clone(),
            json!({"code":code,"name":name,"dims":dims,"auto":auto,"rule":rule,"status":status,"hasAux":present.contains(&code)}),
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

// 分项只有上级凭证时，双击不能再附加凭证中不存在的项目条件。
fn link_dims(ds: &str, keys: &BTreeSet<(i64, String)>) -> Option<String> {
    let common = dimensions(ds)
        .filter(|d| keys.iter().all(|(_, s)| dimensions(s).any(|v| v == *d)))
        .collect::<Vec<_>>()
        .join("；");
    (common != ds).then_some(common)
}

// 旧跨年接口中，只有十二月至次年一月且没有调整时，年度和月份才完全等价。
fn year_keys(c: &Connection, from: i64, to: i64) -> Result<bool> {
    Ok(from % 100 == 12 && to == from + 89 && !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM entries WHERE k IN ('J','A','H') AND p BETWEEN ?1+1 AND ?1+87)",
        [from], |r| r.get::<_,bool>(0))?)
}

fn display_members(keys: &BTreeSet<(i64, String)>, annual: bool) -> Vec<(i64, &str)> {
    keys.iter()
        .map(|(p, ds)| (if annual { p / 100 } else { *p }, ds.as_str()))
        .collect()
}

// 每次只读一张原表的一个期间。年度索引中的 12 不代表客户写明了 12 月。
fn original(c: &Connection, q: &Query, aux: bool) -> Result<(Table, Paths)> {
    let mut t = balance_table(aux);
    let include_summary = aux || q.balance_mode == "辅助汇总";
    let kind = if aux { "H" } else { "B" };
    let (from, to) = bounds(c, q)?;
    let until = if to % 100 == 12 { to + 87 } else { to };
    let mut ranges = Vec::new();
    let mut selected = None;
    let mut stmt = c.prepare(
        "SELECT DISTINCT firstp,p,rawp FROM entries
        WHERE k=?1 AND p>0 AND p BETWEEN ?2 AND ?3 AND (?4='' OR rawp=?4)
        AND (length(rawp)<>4 OR (firstp>=?2 AND p<=?5))
        AND (?6 OR memo IS NOT '按原表辅助明细汇总')
        ORDER BY (firstp=?2 AND p=?5) DESC,p/100 DESC,(p%100<=12) DESC,
                 (firstp=?2) DESC,p DESC,firstp,rawp",
    )?;
    let mut rows = stmt.query(rusqlite::params![
        kind,
        from,
        until,
        q.raw_period,
        to,
        include_summary
    ])?;
    while let Some(r) = rows.next()? {
        let (first, p, raw): (i64, i64, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
        let key = format!("{first}:{raw}");
        let annual = raw == (p / 100).to_string();
        let label = if annual {
            format!("{raw}年度")
        } else if p % 100 > 12 {
            format!("{raw}调整期")
        } else if first == p {
            format!("{}年{}月", p / 100, p % 100)
        } else {
            format!("{}年{}至{}月", p / 100, first % 100, p % 100)
        };
        let range = json!({"key":key,"from":(!annual).then_some(first),"to":(!annual).then_some(p),"rawPeriod":raw,"label":label});
        if selected.is_none() || key == q.balance_range_key {
            t.meta["balanceRange"] = range.clone();
            selected = Some((first, p, raw, label));
        }
        ranges.push(range);
    }
    t.meta["balanceRanges"] = json!(ranges);
    let mut paths = Paths::new();
    let Some((first, p, raw, label)) = selected else {
        t.note = "所选期间没有对应原表".into();
        return Ok((t, paths));
    };
    let mut stmt = c.prepare(
        "SELECT code,name,extra,dims,opening,dr,cr,closing,qty,unit,price,src,line,top_code,memo,parent_code,parent_state,original_sides
        FROM entries WHERE k=? AND firstp=? AND p=? AND rawp=?
        AND (? OR memo IS NOT '按原表辅助明细汇总') ORDER BY CASE WHEN row_role IS NOT NULL THEN CAST(extra AS INTEGER) ELSE 0 END,code,src,line",
    )?;
    let mut rows = stmt.query(rusqlite::params![kind, first, p, raw, include_summary])?;
    let mut levels = BTreeMap::new();
    let source = if raw.len() == 4 || p % 100 > 12 {
        label
    } else {
        format!("{label}（{raw}）")
    };
    while let Some(r) = rows.next()? {
        let text = |i| r.get::<_, Option<String>>(i).map(Option::unwrap_or_default);
        let code = text(0)?;
        let ds = text(3)?;
        let name = text(1)?;
        let open = r.get(4)?;
        let dr: Option<i64> = r.get(5)?;
        let cr: Option<i64> = r.get(6)?;
        let close = r.get(7)?;
        let src: i64 = r.get(11)?;
        let line: i64 = r.get(12)?;
        let raw_sides=text(17)?;
        let six=(!raw_sides.is_empty()).then(||serde_json::from_str::<[i64;6]>(&raw_sides)).transpose()?;
        if aux
            && (!q.matches_aux(&ds)
                || !q.matches_dims(&ds)
                || !q.code.is_empty()
                    && q.code != code
                    && (q.exact_code || !is_child_code(&q.code, &code))
                || !(code.contains(&q.search)
                    || name.contains(&q.search)
                    || dims::decode(&ds).contains(&q.search))
                || q.zero && close == Some(0)
                || q.idle && (dr, cr) == (Some(0), Some(0))
                || q.hide_all_zero && [open, dr, cr, close] == [Some(0); 4] && six.is_none_or(|v|v==[0;6]))
        {
            continue;
        }
        let level = text(2)?.parse::<usize>().ok().filter(|n| *n > 0);
        let top = text(13)?;
        let mut path = Vec::new();
        if !aux {
            // 有级次时以原表为准。旧表没有级次时才按原有分隔符和编码规则补充。
            if let Some(parent)=r.get::<_,Option<String>>(15)? {
                if text(16)?=="未知"{
                    if !t.note.contains("上级未知"){t.note.push_str(" 存在上级未知的科目，请用末级或全部查看。合计仅含已确认范围。");}
                    path.push(String::from("未确认上级"));
                }else if !parent.is_empty(){
                    path=paths.get(&parent).context("上级科目未载入")?.clone();
                    path.push(parent);
                }
            }else if let Some(parent) = original_parent(&code, &top, level, &levels) {
                path = paths[parent].clone();
                path.push(parent.to_owned());
            }
            anyhow::ensure!(
                !paths.contains_key(&code),
                "{source}科目 {code} 存在多份原表，请先选定来源"
            );
            paths.insert(code.clone(), path.clone());
        }
        if let Some(sides)=six {
            if !aux {
                t.balance_sides.insert((code.clone(),String::new()),[Some([sides[0],sides[1]]),Some([sides[4],sides[5]])]);
            }
            let id=if aux {json!([code,ds,src.to_string(),line.to_string()])}else{json!([code,""])};
            t.row_meta.entry(id.to_string()).or_default()["originalSides"]=json!(sides.map(money));
        }
        let display=|net,i:usize| match six.map(|v|[v[i],v[i+1]]) {
            Some([d,0]) if d<0 => ("借".into(),money(d)),
            Some([0,c]) if c<0 => ("贷".into(),money(c)),
            _ => (dir(net),abs(net)),
        };
        let (od,oa)=display(open,0);
        let (ed,ea)=display(close,4);
        let n = level.unwrap_or(path.len() + 1);
        levels.insert(code.clone(), n);
        let basis = if text(14)? == "按原表辅助明细汇总" {
            "辅助明细汇总"
        } else {
            "原表"
        };
        t.rows.push(vec![
            code,
            name,
            if text(16)?=="未知" {"0".into()}else{n.to_string()},
            ds,
            od,
            oa,
            dr.map(money).unwrap_or_default(),
            cr.map(money).unwrap_or_default(),
            ed,
            ea,
            text(8)?,
            text(9)?,
            text(10)?,
            format!("{source}{basis}"),
            src.to_string(),
            line.to_string(),
        ]);
    }
    if aux {
        t.sort(q);
        let mut same=BTreeMap::<_,Vec<usize>>::new();
        for r in &t.rows {
            same.entry((r[0].clone(),r[3].clone())).or_default().push(r[15].parse()?);
        }
        for row in &mut t.rows {
            let id = json!([row[0], row[3], row[14], row[15]]).to_string();
            let meta=t.row_meta.entry(id.clone()).or_default();
            meta["auxiliary"]=json!(row[3]);
            meta["auxKeys"]=json!([row[3]]);
            let lines=&same[&(row[0].clone(),row[3].clone())];
            if lines.len()>1 {
                meta["sourceLines"]=json!(lines);
                if t.note.is_empty() {t.note="同一科目有多行辅助组合相同，仅能按组合联查分录。".into();}
            }
            t.row_ids.push(id);
            row[3] = super::query::clean_dims_display(&row[3]);
        }
    }
    Ok((t, paths))
}

pub fn view(c: &Connection, q: &Query) -> Result<Table> {
    if q.page == "辅助余额" {
        if q.balance_mode == "原表" {
            return Ok(original(c, q, true)?.0);
        }
        let mut t = build(c, q, true)?;
        let (from, to) = bounds(c, q)?;
        let annual = year_keys(c, from, to)?;
        if t.rows.iter().any(|r| r[5].is_empty() || r[9].is_empty()) {
            t.note = "部分分户缺少原账余额依据，对应余额留空".into();
        }
        if !t.incomplete_flows.is_empty() {
            t.note.push_str(" 发生额资料不全，仅列已知数");
        }
        for r in &mut t.rows {
            let id = json!([r[0], r[3]]).to_string();
            if let Some(members) = t.aux_members.remove(&(r[0].clone(), r[3].clone())) {
                let keys = members.iter().map(|(_, k)| k).collect::<BTreeSet<_>>();
                let meta = t.row_meta.entry(id.clone()).or_default();
                meta["auxKeys"] = json!(keys);
                meta["auxPeriodKeys"] = json!(display_members(&members, annual));
                if let Some(ds) = link_dims(&r[3], &members) {
                    meta["auxiliary"] = json!(ds);
                }
            }
            let meta = t.row_meta.entry(id.clone()).or_default();
            if meta["auxKeys"].is_null() {
                meta["auxKeys"] = json!([r[3]]);
            }
            t.row_ids.push(id);
            r[3] = super::query::clean_dims_display(&r[3]);
        }
        return Ok(t);
    }
    let all = Query {
        page: "余额".into(),
        balance_mode: q.balance_mode.clone(),
        from: q.from,
        to: q.to,
        level: usize::MAX,
        full: q.full,
        ..Default::default()
    };
    let original_view = matches!(q.balance_mode.as_str(), "原表" | "辅助汇总");
    let (mut t, mut paths) = if original_view {
        original(c, q, false)?
    } else {
        let t = build(c, &all, false)?;
        let keys = t
            .rows
            .iter()
            .map(|r| r[0].as_str())
            .collect::<BTreeSet<_>>();
        let directory=period_paths(c,bounds(c,q)?.0,bounds(c,q)?.1)?;
        let paths = keys
            .iter()
            .map(|k| {
                (
                    k.to_string(),
                    path_for(&directory,k).into_iter()
                        .filter(|s| *s=="未确认上级" || keys.contains(s))
                        .map(str::to_owned)
                        .collect(),
                )
            })
            .collect();
        (t, paths)
    };
    let amounts = row_amounts(&t.rows)?;
    for r in &t.rows {
        if summary_label(&r[0], &r[1]) && non_leaves(&amounts, [&r[0]])?.contains_key(&r[0]) {
            t.summaries.insert(r[0].clone());
        }
    }
    for (code, path) in &mut paths {
        if let Some(s) = code
            .get(..2)
            .filter(|s| t.summaries.contains(*s) && summary_member(s, code))
        {
            path.insert(0, s.to_owned());
        }
    }
    // 读表时按级次建立父子关系，显示时按完整路径让下级紧跟上级。
    t.rows.sort_by(|a, b| {
        paths[&a[0]].iter().chain([&a[0]])
            .cmp(paths[&b[0]].iter().chain([&b[0]]))
    });
    let full = totals(&t, &paths)?;
    if !t.incomplete_flows.is_empty() {
        t.note = "发生额资料不全，仅列已知数".into();
    }
    let catalog = catalog(c, "")?;
    let branches = paths
        .values()
        .flatten()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let mut seen = BTreeMap::new();
    let mut full_names = BTreeMap::new();
    let mut visible = BTreeSet::new();
    let (from, to) = bounds(c, q)?;
    let mut diffs = BTreeMap::<String, Vec<Value>>::new();
    let source = |r: &[String]| json!({"label":r[13],"src":r[14],"line":r[15]});
    anyhow::ensure!(to / 100 - from / 100 <= 9999, "年度范围无效");
    for year in (from / 100 + 1..=to / 100).filter(|_| !original_view) {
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
    for r in &t.rows {
        let code = &r[0];
        let header = code
            .get(..2)
            .filter(|s| t.summaries.contains(*s) && summary_member(s, code));
        let level = r[2].parse::<usize>()? + usize::from(header.is_some());
        let parents = paths[code]
            .iter()
            .map(String::as_str)
            .filter(|s| seen.contains_key(s))
            .collect::<Vec<_>>();
        seen.insert(code.as_str(), r[1].as_str());
        let names = parents
            .iter()
            .map(|s| seen[s])
            .chain([r[1].as_str()])
            .collect::<Vec<_>>();
        let children = branches.contains(code.as_str()) || t.summaries.contains(code);
        let full_name = names.join("/");
        let show = if paths[code].first().is_some_and(|s|s=="未确认上级"){
            q.level_mode=="leaf" && !children || q.level>=999 || !q.search.is_empty() || !q.code.is_empty()
        }else{match q.level_mode.as_str() {
            "exact" => level == q.level.max(1),
            "leaf" => !children,
            _ => {
                level <= q.level.max(1)
                    || parents.iter().all(|x| q.expand.iter().any(|k| k == *x))
                    || !q.search.is_empty()
                    || !q.code.is_empty()
            }
        }};
        if !(q.search.is_empty() || code.contains(&q.search) || full_name.contains(&q.search))
            || !q.code.is_empty()
                && code != &q.code
                && !paths[code].contains(&q.code)
            || q.exact_code && !q.code.is_empty() && code != &q.code
            || q.zero && signed(r, 8)? == Some(0)
            || q.idle
                && !r[6].is_empty()
                && !r[7].is_empty()
                && val(&r[6])? == 0
                && val(&r[7])? == 0
            || q.hide_all_zero && Amounts::read(r)?.0 == [Some(0); 4]
                && !t.balance_sides.get(&(code.clone(),String::new())).is_some_and(|s| s.iter().flatten().any(|v|*v!=[0,0]))
        {
            continue;
        }
        if show {
            if q.full && original_view && !parents.is_empty() {
                full_names.insert(code.clone(), full_name);
            }
            visible.insert(code.clone());
            let dims = catalog
                .get(code)
                .map(|x| x["dims"].clone())
                .unwrap_or(json!([]));
            let id=json!([code,""]).to_string();
            let original=t.row_meta.remove(&id).unwrap_or_default();
            t.row_meta.insert(id,json!({"originalSides":original["originalSides"],"ancestors":paths[code],"hasChildren":children,"hasAux":catalog.get(code).is_some_and(|x|x["hasAux"]==true),"auxDims":dims,"carryDiff":diffs.get(code).and_then(|v|v.last()).map(|v|&v["diff"]),"carryDiffs":diffs.remove(code).unwrap_or_default()}));
        }
    }
    t.rows.retain(|r| visible.contains(&r[0]));
    for r in &mut t.rows {
        if let Some(name) = full_names.remove(&r[0]) {
            r[1] = name;
        }
        if r[0]
            .get(..2)
            .is_some_and(|s| t.summaries.contains(s) && summary_member(s, &r[0]))
        {
            r[2] = "2".into();
        }
    }
    t.meta["fullTotals"] = full;
    t.meta["filteredTotals"] = totals(&t, &paths)?;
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

#[cfg(test)]
pub fn aux_children(c: &Connection, code: &str, from: i64, to: i64, dim_by: &str) -> Result<Value> {
    aux_children_for(c, code, from, to, dim_by, "")
}

pub fn aux_children_for(
    c: &Connection,
    code: &str,
    from: i64,
    to: i64,
    dim_by: &str,
    range_key: &str,
) -> Result<Value> {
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
    if !range_key.is_empty() {
        return original_children(c, &q, key, &cat["dims"], range_key);
    }
    let parent = build(c, &q, false)?.rows;
    let mut detail = q.clone();
    if key != "原始组合" {
        detail.page = "辅助展开".into();
        detail.dim_filters.push((key.to_owned(), String::new()));
    }
    let mut groups = BTreeMap::<String, (Amounts, BTreeSet<(i64, String)>)>::new();
    let mut unassigned = Amounts::default();
    let mut missing = false;
    let mut table = build(c, &detail, true)?;
    for r in table.rows {
        let x = Amounts::read(&r)?;
        if let Some(obj) = dim_value(&r[3], key) {
            missing |= x.0[0].is_none() || x.0[3].is_none();
            let (amount, members) = groups.entry(obj.into()).or_default();
            amount.add(x, false)?;
            if let Some(keys) = table.aux_members.remove(&(r[0].clone(), r[3].clone())) {
                members.extend(keys);
            }
        } else {
            unassigned.add(x, false)?;
        }
    }
    let (lo, hi) = bounds(c, &q)?;
    let annual = year_keys(c, lo, hi)?;
    let end = if hi % 100 == 12 { hi + 87 } else { hi };
    let mut diff = parent
        .first()
        .map(|r| Amounts::read(r))
        .transpose()?
        .unwrap_or(Amounts([None; 4]));
    let mut rows = vec![];
    let leaves = aux_leaves(
        c,
        &format!(
            "code={} AND p BETWEEN {} AND {end}",
            quote(code),
            lo / 100 * 100
        ),
    )?;
    let empty_account:bool=c.query_row(&format!("SELECT EXISTS(SELECT 1 FROM entries h WHERE k='H' AND code=? AND p BETWEEN ? AND ? AND (row_role='未列明辅助明细' OR (row_role IS NULL AND (dims='' OR (by_level=1 AND dims='未拆分:未列明辅助项目')))) {leaves})"),rusqlite::params![code,lo/100*100,end],|r|r.get(0))?;
    for (name, (x, members)) in groups {
        diff.add(x, true)?;
        let mut row = x.data(&crate::importer::dims::decode(&name));
        if !members.is_empty() {
            row["auxKeys"] = json!(members.iter().map(|(_, k)| k).collect::<BTreeSet<_>>());
            row["auxPeriodKeys"] = json!(display_members(&members, annual));
        } else if key == "原始组合" {
            if let Some(scope) = table.row_meta.get(&json!([code, name]).to_string()) {
                row["auxKeys"] = scope["auxKeys"].clone();
                row["auxPeriodKeys"] = scope["auxPeriodKeys"].clone();
            }
        }
        if row["name"] != name {
            row["auxiliary"] = json!(if key == "原始组合" {
                name.clone()
            } else {
                format!("{key}:{name}")
            });
        }
        if key == "原始组合" {
            row["displayAux"] = json!(name);
        }
        if !members.is_empty() && key == "原始组合" {
            if let Some(ds) = link_dims(&name, &members) {
                row["auxiliary"] = json!(ds);
            }
        }
        rows.push(row);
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
    unspecified["missingDim"] = json!(if key == "原始组合" { "*" } else { key });
    unspecified["hasBalance"] = json!(empty_account);
    unspecified["pending"] = json!(pending);
    Ok(
        json!({"rows":rows,"dimBy":key,"unassigned":unspecified,"diff":diff.data("待核差额"),"missingBalanceReason":if missing{"无余额依据"}else{""},"dims":cat["dims"]}),
    )
}

// 原表展开与母行使用相同起止和原始期间。没有对应辅助原表时只列区间内的发生额。
fn original_children(
    c: &Connection,
    q: &Query,
    key: &str,
    dims: &Value,
    range_key: &str,
) -> Result<Value> {
    let (from, to) = bounds(c, q)?;
    let until = if to % 100 == 12 { to + 87 } else { to };
    let mut stmt = c.prepare(
        "SELECT firstp,p,rawp,opening,dr,cr,closing FROM entries
        WHERE k='B' AND code=? AND p>0 AND p BETWEEN ? AND ? AND firstp||':'||rawp=?",
    )?;
    let mut parent = stmt.query(rusqlite::params![q.code, from, until, range_key])?;
    let row = parent.next()?.context("请重新选择原表期间")?;
    let (first, p, raw): (i64, i64, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
    let mut diff = Amounts([row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?]);
    anyhow::ensure!(parent.next()?.is_none(), "存在多份原表，请先选定来源");
    let scope = format!(
        "code={} AND firstp={first} AND p={p} AND rawp={}",
        quote(&q.code),
        quote(&raw)
    );
    let mut scope=scope;
    let mut options=BTreeMap::<String,bool>::new();
    let mut labels=c.prepare(&format!("SELECT DISTINCT scope_group,dims FROM entries WHERE k='H' AND scope_group IS NOT NULL AND {scope}"))?;
    let mut tags=labels.query([])?;
    while let Some(r)=tags.next()?{
        let group:String=r.get(0)?;
        let ds:String=r.get(1)?;
        *options.entry(group.clone()).or_default() |= group==key || dim_value(&ds,key).is_some();
    }
    if options.len()>1 {
        let hits:Vec<_>=options.iter().filter(|(_,ok)|**ok).collect();
        anyhow::ensure!(hits.len()==1,"存在多个独立的辅助维度组，请选定单一维度后查看");
        scope.push_str(&format!(" AND scope_group={}",quote(hits[0].0)));
    }
    let leaves = aux_leaves(c, &scope)?;
    let mut groups = BTreeMap::<String, (Amounts, BTreeSet<String>)>::new();
    let mut unassigned = Amounts::default();
    let mut empty = false;
    let mut read = |sql: &str| -> Result<bool> {
        let mut stmt = c.prepare(sql)?;
        let mut rows = stmt.query([])?;
        let mut found = false;
        while let Some(r) = rows.next()? {
            found = true;
            let ds: String = r.get(0)?;
            let x = Amounts([r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?]);
            diff.add(x, true)?;
            if let Some(obj) = dim_value(&ds, key) {
                let (amount, members) = groups.entry(obj.into()).or_default();
                amount.add(x, false)?;
                members.insert(ds);
            } else {
                empty = true;
                unassigned.add(x, false)?;
            }
        }
        Ok(found)
    };
    let actual = read(&format!(
        "SELECT dims,opening,dr,cr,closing FROM entries h WHERE k='H' AND {scope}{leaves}"
    ))?;
    if !actual {
        let (types, dim) = aux_entries(c)?;
        read(&format!(
            "SELECT {dim},NULL,sum(dr),sum(cr),NULL FROM entries WHERE {types}
            AND code={} AND p BETWEEN {first} AND {p} GROUP BY {dim}",
            quote(&q.code)
        ))?;
    }
    let mut rows = vec![];
    for (name, (amount, members)) in groups {
        let mut row = amount.data(&crate::importer::dims::decode(&name));
        row["auxKeys"] = json!(members);
        if key == "原始组合" {
            row["displayAux"] = json!(name);
            row["auxiliary"] = json!(name);
        } else if row["name"] != name {
            row["auxiliary"] = json!(format!("{key}:{name}"));
        }
        rows.push(row);
    }
    let mut unspecified = unassigned.data(&format!("未指定{key}"));
    unspecified["missingDim"] = json!(if key == "原始组合" { "*" } else { key });
    unspecified["hasBalance"] = json!(actual && empty);
    unspecified["pending"] = json!(diff.0.iter().flatten().any(|&x| x != 0));
    Ok(
        json!({"rows":rows,"dimBy":key,"dims":dims,"diff":diff.data("待核差额"),"unassigned":unspecified,
        "missingBalanceReason":if actual{""}else{"无同期间辅助原表，仅列分录发生额"}}),
    )
}

#[derive(Default)]
struct CrossAmounts {
    sums: [Option<i64>; 6],
    missing: [bool; 3],
}
impl CrossAmounts {
    fn add(&mut self, Amounts([open, dr, cr, close]): Amounts, sides: Option<&[Option<[i64;2]>;2]>) -> Result<()> {
        let [o,e] = sides.copied().unwrap_or_else(||[open,close].map(|v|v.map(|n|[n.max(0),-n.min(0)])));
        self.missing[0] |= o.is_none();
        self.missing[1] |= dr.is_none() || cr.is_none();
        self.missing[2] |= e.is_none();
        let values=[o.map(|x|x[0]), o.map(|x|x[1]), dr, cr, e.map(|x|x[0]), e.map(|x|x[1])];
        for (sum, value) in self.sums.iter_mut().zip(values) {
            if let Some(n) = value {
                *sum = Some(sum.unwrap_or(0).checked_add(n).context("跨科目金额超限")?);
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
    let (first,last)=bounds(c,&q)?;
    let tree=period_paths(c,first,last)?;
    let branches=table.rows.iter().flat_map(|r|path_for(&tree,&r[0])).collect::<BTreeSet<_>>();
    let mut groups = BTreeMap::<&str, (&str, CrossAmounts)>::new();
    let mut total = CrossAmounts::default();
    for r in &table.rows {
        let code = r[0].as_str();
        if branches.contains(code) {
            continue;
        }
        let amounts = Amounts::read(r)?;
        let group = &mut groups
            .entry(code)
            .or_insert_with(|| (&r[1], Default::default()))
            .1;
        let sides=table.balance_sides.get(&(r[0].clone(),r[3].clone()));
        group.add(amounts,sides)?;
        total.add(amounts,sides)?;
        if table
            .incomplete_flows
            .contains(&(r[0].clone(), r[3].clone()))
        {
            group.missing[1] = true;
            total.missing[1] = true;
        }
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

#[cfg(test)]
mod 六轮分户 {
    use super::*;

    const 客户: &str = "客户:甲";
    const 项目: &str = "客户:甲；项目:A";

    fn 样本(second: &str) -> Connection {
        let mut c = Connection::open_in_memory().unwrap();
        crate::db::resources::tune(&c, 1).unwrap();
        crate::db::migrate(&mut c, false).unwrap();
        for (p, ds, journal, opening, cr) in [
            (202501, 客户, 项目, 0, 100),
            (202502, 项目, second, -100, 200),
        ] {
            for (k, dims) in [("H", ds), ("J", journal), ("B", "")] {
                c.execute("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price,day,v,word,no,main,party,memo,fx,ref)
                    VALUES(?1,?2,?2,?2,?2,'1122','应收账款',?3,?4,0,?5,?4-?5,1,1,'','','',
                    '2025-'||substr(?2,5,2)||'-01',?2,'记','1','','','','','')",
                    rusqlite::params![k,p,dims,opening*10000,cr*10000]).unwrap();
            }
        }
        c.execute_batch("INSERT INTO flows SELECT * FROM monthly")
            .unwrap();
        c
    }

    fn 余额(c: &Connection, from: i64) -> Table {
        view(
            c,
            &Query {
                page: "辅助余额".into(),
                from,
                to: 202502,
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn 分户接替时单月和区间余额不重计() {
        let c = 样本(项目);
        let t = 余额(&c, 202502);
        assert_eq!(t.rows.len(), 1);
        assert_eq!(
            &t.rows[0][4..10],
            ["贷", "100.00", "0.00", "200.00", "贷", "300.00"]
        );
        for (from, open, flow) in [(202502, "100.00", "200.00"), (202501, "0.00", "300.00")] {
            let v =
                party_cross_summary(&c, &json!({"party":"甲","from":from,"to":202502})).unwrap();
            assert_eq!(v["openingCr"], open);
            assert_eq!(v["cr"], flow);
            assert_eq!(v["net"], "-300.00");
            assert_eq!(v["complete"], true);
            assert_eq!(v["flowComplete"], true);
        }
    }

    fn 累计(monthly: i64) -> Connection {
        let c = 样本(项目);
        c.execute_batch(
            "UPDATE entries SET firstp=202501,opening=0,cr=3000000 WHERE k='H' AND p=202502",
        )
        .unwrap();
        c.execute(
            "UPDATE entries SET cr=?1,closing=-?1 WHERE k='H' AND p=202501",
            [monthly * 10000],
        )
        .unwrap();
        c
    }

    fn 多项目累计() -> Connection {
        let c = 累计(100);
        c.execute_batch("UPDATE entries SET dims='客户:甲' WHERE k='J';
            UPDATE entries SET p=202502,rawp='202502',firstp=202502,cover=202502,opening=-1000000,cr=2000000,closing=-3000000 WHERE k='H' AND p=202501;
            UPDATE entries SET cr=1200000,closing=-1200000 WHERE k='H' AND dims='客户:甲；项目:A';
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            VALUES('H',202502,'202502',202501,202502,'1122','应收账款','客户:甲；项目:B',0,0,1800000,-1800000,1,3,'','')").unwrap();
        c
    }

    fn 期末(c: &Connection, from: i64, to: i64) -> i64 {
        let t = build(
            c,
            &Query {
                from,
                to,
                code: "1122".into(),
                ..Default::default()
            },
            true,
        )
        .unwrap();
        t.rows.iter().filter_map(|r| signed(r, 8).unwrap()).sum()
    }

    fn 期间合计(c: &Connection, from: i64, to: i64) -> (i64, i64, i64) {
        let q = Query {
            from,
            to,
            ..Default::default()
        };
        let t = build(c, &q, true).unwrap();
        let sum = |i| t.rows.iter().filter_map(|r| signed(r, i).unwrap()).sum();
        let cr = t.rows.iter().filter_map(|r| val(&r[7]).ok()).sum();
        (sum(4), cr, sum(8))
    }

    fn 核对中间月(c: Connection) {
        c.execute_batch(
            "UPDATE entries SET opening=opening-500000,closing=closing-500000 WHERE k='H';
             UPDATE entries SET dims='' WHERE k='J' AND p=202501;
             UPDATE entries SET p=202503,rawp='202503',cover=202503 WHERE k='H' AND p=202502",
        )
        .unwrap();
        crate::db::put(&c, OPTION, "1").unwrap();
        let actual =
            [(1, 1), (1, 2), (1, 3), (2, 2)].map(|(a, b)| 期间合计(&c, 202500 + a, 202500 + b));
        assert_eq!(
            actual,
            [
                (-500000, 1000000, -1500000),
                (-500000, 3000000, -3500000),
                (-500000, 3000000, -3500000),
                (-1500000, 2000000, -3500000),
            ]
        );
    }

    #[test]
    fn 十二轮01_客户累计中间有凭证仍只计一次项目年初() {
        核对中间月(项目转客户());
    }

    #[test]
    fn 十二轮01_项目累计中间有凭证仍只计一次客户年初() {
        核对中间月(累计(100));
    }

    fn 项目仅有余额() -> Connection {
        let c = 项目转客户();
        c.execute_batch(
            "UPDATE entries SET dr=NULL,cr=NULL WHERE k='H' AND p=202501;
             UPDATE entries SET dims='客户:甲' WHERE k='J' AND p=202501",
        )
        .unwrap();
        crate::db::put(&c, OPTION, "1").unwrap();
        c
    }

    #[test]
    fn 十二轮02_项目缺发生额单查保留客户凭证() {
        let c = 项目仅有余额();
        assert_eq!(期间合计(&c, 202501, 202501), (0, 1000000, -1000000));
        assert!(推算一月(&c).incomplete_flows.is_empty());
    }

    #[test]
    fn 十二轮02_项目净额核平后不再滚存旧余额() {
        let c = 项目仅有余额();
        for mode in ["", "1"] {
            crate::db::put(&c, OPTION, mode).unwrap();
            assert_eq!(期间合计(&c, 202501, 202502), (0, 3000000, -3000000));
            assert_eq!(期间合计(&c, 202502, 202502), (-1000000, 2000000, -3000000));
            assert!(余额(&c, 202501).incomplete_flows.is_empty());
        }
    }

    #[test]
    fn 十二轮02_凭证借贷双向按净变动核平仍保留两侧() {
        let c = 项目仅有余额();
        c.execute_batch(
            "UPDATE entries SET dr=200000,cr=cr+200000
             WHERE (k='J' AND p=202501) OR (k='H' AND p=202502)",
        )
        .unwrap();
        let t = 推算一月(&c);
        assert_eq!(&t.rows[0][6..10], ["20.00", "120.00", "贷", "100.00"]);
        assert!(t.incomplete_flows.is_empty());
    }

    #[test]
    fn 十二轮02_净变动冲突保留唯一客户发生额并待核() {
        let c = 项目仅有余额();
        c.execute_batch(
            "UPDATE entries SET cr=900000 WHERE k='J' AND p=202501;
             UPDATE entries SET cr=2900000,closing=-2900000 WHERE k='H' AND p=202502",
        )
        .unwrap();
        assert_eq!(期间合计(&c, 202501, 202501), (0, 900000, -1000000));
        for t in [推算一月(&c), 余额(&c, 202501)] {
            assert!(t
                .rows
                .iter()
                .any(|r| r[3] == 项目 && r[13].contains("待核")));
            assert!(!t.incomplete_flows.is_empty());
        }
    }

    #[test]
    fn 十二轮02_缺月凭证即使累计相等也不能核平() {
        let c = 项目仅有余额();
        c.execute_batch(
            "UPDATE entries SET dims='' WHERE k='J' AND p=202501;
             UPDATE entries SET cr=3000000 WHERE k='J' AND p=202502",
        )
        .unwrap();
        for t in [推算一月(&c), 余额(&c, 202501)] {
            assert!(t
                .rows
                .iter()
                .any(|r| r[3] == 项目 && r[13].contains("待核")));
            assert!(!t.incomplete_flows.is_empty());
        }
    }

    fn 核对项目筛选(c: &Connection, exact: bool, credit: i64) {
        let mut q = Query {
            page: "辅助余额".into(),
            from: 202501,
            to: 202501,
            ..Default::default()
        };
        if exact {
            q.exact_aux = true;
            q.aux = 项目.into();
        } else {
            q.dim_filters.push(("项目".into(), "A".into()));
        }
        let t = build(c, &q, true).unwrap();
        assert_eq!(t.rows.len(), 1);
        let r = &t.rows[0];
        assert_eq!(r[3], 项目);
        assert_eq!(val(&r[7]).unwrap(), credit);
        assert_eq!(signed(r, 8).unwrap(), Some(-credit));
    }

    #[test]
    fn 十二轮03_未来累计按项目筛选保留真实一月凭证() {
        let c = 累计(100);
        crate::db::put(&c, OPTION, "1").unwrap();
        assert_eq!(期间合计(&c, 202501, 202501), (0, 1000000, -1000000));
        核对项目筛选(&c, false, 1000000);
    }

    #[test]
    fn 十二轮03_未来累计精确查询保留项目组合() {
        let c = 累计(100);
        crate::db::put(&c, OPTION, "1").unwrap();
        核对项目筛选(&c, true, 1000000);
    }

    fn 分项目凭证与非零客户年初() -> Connection {
        let c = 项目凭证累计();
        c.execute_batch("UPDATE entries SET cr=600000 WHERE k='J' AND p=202501;
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line,qty,unit,price)
            VALUES('J',202501,'202501',202501,202501,'1122','应收账款','客户:甲；项目:B',0,400000,1,6,'','','');
            UPDATE entries SET cr=800000,closing=-800000 WHERE k='H' AND dims='客户:甲；项目:A';
            UPDATE entries SET opening=opening-500000,closing=closing-500000 WHERE k='H' AND dims!='客户:甲；项目:A';
            UPDATE entries SET cr=2200000,closing=-2700000 WHERE k='H' AND dims='客户:甲；项目:B'").unwrap();
        crate::db::put(&c, OPTION, "1").unwrap();
        c
    }

    #[test]
    fn 十二轮03_多项目筛选不分摊客户及其他项目余额() {
        let c = 分项目凭证与非零客户年初();
        assert_eq!(期间合计(&c, 202501, 202501), (-500000, 1000000, -1500000));
        assert!(推算一月(&c).incomplete_flows.is_empty());
        for exact in [false, true] {
            核对项目筛选(&c, exact, 600000);
        }
    }

    #[test]
    fn 十二轮03_多项目回查明细使用各自累计表期初() {
        let c = 分项目凭证与非零客户年初();
        for (ds, open, close) in [(项目, 0, -600000), ("客户:甲；项目:B", -500000, -900000)]
        {
            let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202501,
                "code":"1122","exactCode":true,"aux":ds,"exactAux":true}))
            .unwrap();
            let t = crate::db::query::query(&c, &q).unwrap();
            assert_eq!(t.ids.len(), 1);
            assert_eq!((t.opening, t.ids[0].1), (Some(open), Some(close)), "{ds}");
        }
    }

    #[test]
    fn 十二轮04_精确联查项目不得继承客户期初和其他项目发生() {
        let c = 样本(项目);
        c.execute_batch(
            "UPDATE entries SET opening=5000000,dr=1000000,cr=0,closing=6000000 WHERE k='H' AND p=202501;
             UPDATE entries SET dr=600000,cr=0 WHERE id=2;
             UPDATE entries SET p=202501,rawp='202501',firstp=202501,cover=202501,day='2025-01-02',
                dims='客户:甲；项目:B',dr=400000,cr=0 WHERE id=5",
        )
        .unwrap();
        for (ds, id, debit) in [("客户:甲；项目:B", 5, 400000), (项目, 2, 600000)] {
            let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202501,
                "code":"1122","exactCode":true,"aux":ds,"exactAux":true}))
            .unwrap();
            let t = crate::db::query::query(&c, &q).unwrap();
            assert_eq!((t.dr, t.cr), (debit, 0));
            assert_eq!((t.ids, t.opening), (vec![(id, None)], None));
            assert!(t.note.contains("缺少唯一"));
        }
    }

    #[test]
    fn 十二轮04_单项目承接不授权被归集的其他项目() {
        let c = 累计(100);
        c.execute_batch("UPDATE entries SET dims='客户:甲；项目:B' WHERE k='J' AND p=202501")
            .unwrap();
        let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202502,
            "code":"1122","exactCode":true,"aux":"客户:甲；项目:B","exactAux":true}))
        .unwrap();
        let t = crate::db::query::query(&c, &q).unwrap();
        assert_eq!((t.cr, t.ids, t.opening), (1000000, vec![(2, None)], None));
    }

    #[test]
    fn 十二轮04_累计期初不符不得覆盖原客户明细起点() {
        let c = 累计(100);
        c.execute_batch(
            "UPDATE entries SET dims='客户:甲' WHERE k='J' AND p=202501;
             UPDATE entries SET opening=-500000,closing=-3500000 WHERE k='H' AND p=202502",
        )
        .unwrap();
        let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202502,
            "code":"1122","exactCode":true,"aux":客户,"exactAux":true}))
        .unwrap();
        let t = crate::db::query::query(&c, &q).unwrap();
        assert_eq!((t.ids, t.opening), (vec![(2, Some(-1000000))], Some(0)));
    }

    fn 项目凭证累计() -> Connection {
        let c = 多项目累计();
        c.execute_batch("UPDATE entries SET dr=NULL,cr=NULL WHERE k='H' AND dims='客户:甲';
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,closing,src,line,unit,price)
            VALUES('H',202501,'202501',202501,202501,'1122','应收账款','客户:甲',0,-1000000,1,4,'','');
            UPDATE entries SET dims='客户:甲；项目:A',cr=CASE p WHEN 202501 THEN 1000000 ELSE 200000 END WHERE k='J';
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line,qty,unit,price)
            VALUES('J',202502,'202502',202502,202502,'1122','应收账款','客户:甲；项目:B',0,1800000,1,5,'','','')").unwrap();
        c
    }

    #[test]
    fn 十一轮01_项目凭证逐月核平客户无发生额月表() {
        let c = 项目凭证累计();
        for from in [202501, 202502] {
            let t = 余额(&c, from);
            assert_eq!(期末(&c, from, 202502), -3000000);
            assert_eq!(t.rows.len(), 2);
            assert!(t.incomplete_flows.is_empty());
            assert_eq!(
                t.rows.iter().map(|r| val(&r[7]).unwrap()).sum::<i64>(),
                if from == 202501 { 3000000 } else { 2000000 }
            );
        }
    }

    #[test]
    fn 十一轮01_项目凭证缺月或跨月错位不得核平() {
        for sql in [
            "UPDATE entries SET dims='' WHERE k='J' AND p=202501",
            "UPDATE entries SET dims='' WHERE k='J' AND p=202501;
             UPDATE entries SET cr=1200000 WHERE k='J' AND p=202502 AND dims='客户:甲；项目:A'",
            "UPDATE entries SET cr=600000 WHERE k='J' AND dims='客户:甲；项目:A'",
        ] {
            let c = 项目凭证累计();
            c.execute_batch(sql).unwrap();
            let t = 余额(&c, 202501);
            assert!(t.rows.iter().any(|r| r[13].contains("待核")), "{sql}");
            assert!(!t.incomplete_flows.is_empty());
        }
    }

    fn 推算一月(c: &Connection) -> Table {
        crate::db::put(c, OPTION, "1").unwrap();
        build(
            c,
            &Query {
                from: 202501,
                to: 202501,
                ..Default::default()
            },
            true,
        )
        .unwrap()
    }

    #[test]
    fn 十一轮02_未来客户累计缺凭证保留一月项目原表() {
        let c = 项目转客户();
        c.execute_batch("UPDATE entries SET dims='' WHERE k='J' AND p=202501")
            .unwrap();
        let t = 推算一月(&c);
        let cr = t.rows.iter().filter_map(|r| val(&r[7]).ok()).sum::<i64>();
        assert_eq!((cr, 期末(&c, 202501, 202501)), (1000000, -1000000));
        assert_eq!(t.rows[0][3], 项目);
        assert!(!t.incomplete_flows.is_empty());
    }

    #[test]
    fn 十一轮02_双向未来累计凭证冲突保留非零期初和原表发生() {
        for (c, ds) in [(项目转客户(), 项目), (累计(100), 客户)] {
            c.execute_batch(
                "UPDATE entries SET opening=opening-500000,closing=closing-500000 WHERE k='H';
                UPDATE entries SET cr=900000 WHERE k='J' AND p=202501",
            )
            .unwrap();
            let t = 推算一月(&c);
            assert_eq!(期末(&c, 202501, 202501), -1500000, "{ds}");
            let row = t.rows.iter().find(|r| r[3] == ds).unwrap();
            assert_eq!(
                &row[4..10],
                ["贷", "50.00", "0.00", "100.00", "贷", "150.00"]
            );
            assert!(!t.incomplete_flows.is_empty());
        }
    }

    #[test]
    fn 十一轮02_未来客户累计期初不符不能覆盖项目原表() {
        let c = 项目转客户();
        c.execute_batch(
            "UPDATE entries SET opening=-500000,closing=-1500000 WHERE k='H' AND p=202501",
        )
        .unwrap();
        let t = 推算一月(&c);
        assert_eq!(期末(&c, 202501, 202501), -1500000);
        assert!(!t.incomplete_flows.is_empty());
    }

    #[test]
    fn 十一轮02_项目月表与客户层凭证同月不可重复() {
        for credit in [100, 90] {
            let c = 项目转客户();
            c.execute(
                "UPDATE entries SET dims='客户:甲',cr=? WHERE k='J' AND p=202501",
                [credit * 10000],
            )
            .unwrap();
            let t = 推算一月(&c);
            let cr = t.rows.iter().filter_map(|r| val(&r[7]).ok()).sum::<i64>();
            assert_eq!((cr, 期末(&c, 202501, 202501)), (1000000, -1000000));
            assert_eq!(t.incomplete_flows.is_empty(), credit == 100);
        }
    }

    #[test]
    fn 十一轮02_未来客户累计中间有凭证也不重复项目年初() {
        let c = 项目转客户();
        c.execute_batch(
            "UPDATE entries SET opening=opening-500000,closing=closing-500000 WHERE k='H';
             UPDATE entries SET dims='' WHERE k='J' AND p=202501;
             UPDATE entries SET p=202503,rawp='202503',cover=202503 WHERE k='H' AND p=202502",
        )
        .unwrap();
        推算一月(&c);
        assert_eq!(期末(&c, 202501, 202501), -1500000);
    }

    #[test]
    fn 十一轮03_同月客户与项目凭证共用次月客户期初() {
        let c = 多项目累计();
        c.execute_batch("UPDATE entries SET cr=600000 WHERE k='J' AND p=202501;
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line,qty,unit,price)
            VALUES('J',202501,'202501',202501,202501,'1122','应收账款','客户:甲；项目:A',0,400000,1,5,'','','')").unwrap();
        let t = 推算一月(&c);
        let cr = t.rows.iter().filter_map(|r| val(&r[7]).ok()).sum::<i64>();
        assert_eq!((cr, 期末(&c, 202501, 202501)), (1000000, -1000000));
    }

    #[test]
    fn 十一轮03_未来多项目累计保留客户凭证和次月期初() {
        let c = 多项目累计();
        let t = 推算一月(&c);
        let row = t.rows.iter().find(|r| r[3] == 客户).unwrap();
        assert_eq!(row[7], "100.00");
        assert_eq!(signed(row, 8).unwrap(), Some(-1000000));
        assert_eq!(期末(&c, 202501, 202501), -1000000);
        for from in [202501, 202502] {
            for to in [202502, 202503] {
                assert_eq!(期末(&c, from, to), -3000000, "{from}-{to}");
            }
        }
    }

    #[test]
    fn 十一轮03_客户仅有凭证时次月真实期初优先于从零推算() {
        let c = 多项目累计();
        c.execute_batch(
            "UPDATE entries SET opening=opening-500000,closing=closing-500000
            WHERE k='H' AND dims!='客户:甲；项目:B'",
        )
        .unwrap();
        推算一月(&c);
        assert_eq!(期末(&c, 202501, 202501), -1500000);
    }

    #[test]
    fn 十一轮04_单项目累计承接后精确联查只返回原组合逐笔余额() {
        let c = 累计(100);
        c.execute_batch(
            "UPDATE entries SET dr=NULL,cr=NULL WHERE k='H' AND p=202501;
            UPDATE entries SET dims='客户:甲' WHERE k='J' AND p=202501",
        )
        .unwrap();
        for (ds, id, opening, close) in [(客户, 2, 0, -1000000), (项目, 5, -1000000, -3000000)]
        {
            let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202502,
                "code":"1122","exactCode":true,"aux":ds,"exactAux":true}))
            .unwrap();
            let t = crate::db::query::query(&c, &q).unwrap();
            assert_eq!(t.ids, [(id, Some(close))]);
            assert_eq!(t.opening, Some(opening));
        }
    }

    #[test]
    fn 十轮06_独立辅助表预览和重导与正式末级金额一致() {
        use crate::importer::{read::Sheet, Batch};
        for total in ["", "\n202502,1122,应收账款,,,0,100,0,100"] {
            let mut c = Connection::open_in_memory().unwrap();
            crate::db::resources::tune(&c, 1).unwrap();
            crate::db::migrate(&mut c, false).unwrap();
            let data = format!(
                "期间,科目编码,科目名称,客户,项目,期初余额,借方发生额,贷方发生额,期末余额{total}\n\
                202502,1122,应收账款,甲,,0,100,0,100\n\
                202502,1122,应收账款,甲,A,0,60,0,60\n\
                202502,1122,应收账款,甲,B,0,40,0,40"
            );
            let sheet = || Sheet {
                file: "辅助余额表".into(),
                sheet: "表一".into(),
                format: "CSV".into(),
                rows: data
                    .lines()
                    .map(|s| s.split(',').map(str::to_owned).collect())
                    .collect(),
                ..Default::default()
            };
            let mut batch = Batch::new(&c, vec![sheet()]).unwrap();
            let preview = batch.preview(&mut c).unwrap();
            batch.commit(&mut c, "更新").unwrap();
            let t = build(&c, &Query::default(), true).unwrap();
            assert_eq!(t.rows.len(), 2);
            assert_eq!(
                t.rows
                    .iter()
                    .map(|r| crate::reports::signed(r, 8).unwrap().unwrap())
                    .sum::<i64>(),
                1000000
            );
            let again = Batch::new(&c, vec![sheet()])
                .unwrap()
                .preview(&mut c)
                .unwrap();
            for row in [&preview["totals"][0], &again["overlap"][0]] {
                assert_eq!(row[0], "H");
                assert_eq!(row[2], if total.is_empty() { "3" } else { "4" });
                assert_eq!(row[3], "100.0000");
                assert_eq!(row[5], "100.0000");
            }
        }
    }

    #[test]
    fn 十轮03_客户月表缺发生额时用凭证核平多项目累计() {
        let c = 多项目累计();
        c.execute_batch("UPDATE entries SET dr=NULL,cr=NULL WHERE k='H' AND dims='客户:甲';
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,closing,src,line,unit,price)
            VALUES('H',202501,'202501',202501,202501,'1122','应收账款','客户:甲',0,-1000000,1,4,'','')").unwrap();
        for from in [202501, 202502] {
            let t = 余额(&c, from);
            let cr = t.rows.iter().filter_map(|r| val(&r[7]).ok()).sum::<i64>();
            let expected = if from == 202501 { 3000000 } else { 2000000 };
            assert_eq!((cr, 期末(&c, from, 202502)), (expected, -3000000));
            assert!(t.incomplete_flows.is_empty());
            let q = serde_json::from_value(json!({"page":"辅助明细","from":from,"to":202502,
                "code":"1122","exactCode":true,"aux":客户,"exactAux":true}))
            .unwrap();
            let t = crate::db::query::query(&c, &q).unwrap();
            assert_eq!(
                t.ids.iter().map(|v| v.1).collect::<Vec<_>>(),
                [Some(-1000000), Some(-3000000)][(from - 202501) as usize..]
            );
        }
    }

    #[test]
    fn 十轮03_两月凭证合计相符但逐月净变动冲突须待核() {
        let c = 多项目累计();
        c.execute_batch(
            "UPDATE entries SET dr=NULL,cr=NULL WHERE k='H' AND dims='客户:甲';
            UPDATE entries SET cr=1500000 WHERE k='J'",
        )
        .unwrap();
        let t = 余额(&c, 202501);
        assert!(!t.incomplete_flows.is_empty());
    }

    #[test]
    fn 十轮04_未来累计缺少本月凭证时保留客户月表() {
        let c = 累计(100);
        c.execute_batch("UPDATE entries SET dims='' WHERE k='J' AND p=202501")
            .unwrap();
        crate::db::put(&c, OPTION, "1").unwrap();
        let q = Query {
            from: 202501,
            to: 202501,
            ..Default::default()
        };
        let t = build(&c, &q, true).unwrap();
        let cr = t.rows.iter().filter_map(|r| val(&r[7]).ok()).sum::<i64>();
        assert_eq!((cr, 期末(&c, 202501, 202501)), (1000000, -1000000));
    }

    #[test]
    fn 十轮04_未来多项目累计不重复客户原账年初() {
        let c = 多项目累计();
        c.execute_batch("UPDATE entries SET opening=opening-500000,closing=closing-500000
            WHERE k='H' AND dims!='客户:甲；项目:B';
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            VALUES('H',202501,'202501',202501,202501,'1122','应收账款','客户:甲',-500000,0,1000000,-1500000,1,4,'','')").unwrap();
        crate::db::put(&c, OPTION, "1").unwrap();
        assert_eq!(期末(&c, 202501, 202501), -1500000);
        assert_eq!(期末(&c, 202501, 202502), -3500000);
    }

    #[test]
    fn 十轮04_未来项目累计只证明归属不带入未来发生() {
        for journal in [项目, 客户] {
            let c = 累计(100);
            c.execute("UPDATE entries SET dims=? WHERE k='J'", [journal])
                .unwrap();
            crate::db::put(&c, OPTION, "1").unwrap();
            for (to, n) in [(202501, 1000000), (202502, 3000000)] {
                let q = Query {
                    from: 202501,
                    to,
                    ..Default::default()
                };
                let t = build(&c, &q, true).unwrap();
                let cr = t.rows.iter().filter_map(|r| val(&r[7]).ok()).sum::<i64>();
                assert_eq!((cr, 期末(&c, 202501, to)), (n, -n), "{journal} {to}");
                assert!(t.incomplete_flows.is_empty());
            }
        }
    }

    #[test]
    fn 十轮04_未来客户累计不重复倒推项目月表() {
        let c = 项目转客户();
        crate::db::put(&c, OPTION, "1").unwrap();
        assert_eq!(期末(&c, 202501, 202501), -1000000);
        assert_eq!(期末(&c, 202501, 202502), -3000000);
    }

    #[test]
    fn 九轮03_多项目承接跨月持续至独立业务() {
        let c = 多项目累计();
        c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line,qty,unit,price) VALUES
            ('J',202503,'202503',202503,202503,'1002','银行存款','',200000,0,2,1,'','',''),
            ('J',202504,'202504',202504,202504,'1122','应收账款','客户:甲',0,200000,2,2,'','','');
            INSERT INTO flows SELECT * FROM monthly WHERE p>=202503").unwrap();
        for from in [202502, 202501] {
            for to in [202502, 202503, 202504] {
                let expected = if to == 202504 { -3200000 } else { -3000000 };
                assert_eq!(期末(&c, from, to), expected, "{from}-{to}");
                let v =
                    party_cross_summary(&c, &json!({"party":"甲","from":from,"to":to})).unwrap();
                assert_eq!(v["net"], money(expected));
                assert_eq!(
                    v["cr"],
                    money(-expected - if from == 202502 { 1000000 } else { 0 })
                );
            }
        }
        assert_eq!(期末(&c, 202503, 202503), -3000000);
        assert_eq!(期末(&c, 202504, 202504), -3200000);
    }

    #[test]
    fn 九轮03_累计期末核平仍保留客户原账逐笔金额() {
        let c = 多项目累计();
        c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            VALUES('H',202501,'202501',202501,202501,'1122','应收账款','客户:甲',0,0,1000000,-1000000,1,4,'','');
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line,qty,unit,price,day,v,word,no,main,party,memo,fx,ref)
            VALUES('J',202503,'202503',202503,202503,'1122','应收账款','客户:甲',0,200000,2,1,'','','','2025-03-01','202503','记','1','','','','','');
            INSERT INTO flows SELECT * FROM monthly WHERE p=202503").unwrap();
        for from in [202501, 202502] {
            let q=serde_json::from_value(json!({"page":"辅助明细","from":from,"to":202503,"code":"1122","exactCode":true,"aux":客户,"exactAux":true})).unwrap();
            let t = crate::db::query::query(&c, &q).unwrap();
            assert_eq!(
                t.ids.iter().map(|v| v.1).collect::<Vec<_>>(),
                [Some(-1000000), Some(-3000000), Some(-200000)][(from - 202501) as usize..]
            );
        }
    }

    #[test]
    fn 九轮03_累计承接后独立月表另取期初() {
        let c = 多项目累计();
        c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            VALUES('H',202504,'202504',202504,202504,'1122','应收账款','客户:甲',-50000,0,200000,-250000,2,1,'','');
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line,qty,unit,price)
            VALUES('J',202503,'202503',202503,202503,'1002','银行存款','',200000,0,2,1,'','',''),
            ('J',202504,'202504',202504,202504,'1002','银行存款','',200000,0,2,1,'','','');
            INSERT INTO flows SELECT * FROM monthly WHERE p>=202503").unwrap();
        assert_eq!(期末(&c, 202502, 202503), -3000000);
        assert_eq!(期末(&c, 202502, 202504), -3250000);
    }

    #[test]
    fn 九轮04_项目转客户不得倒推重复一月() {
        let c = 样本(项目);
        c.execute_batch("UPDATE entries SET dims=CASE p WHEN 202501 THEN '客户:甲；项目:A' ELSE '客户:甲' END WHERE k='H'").unwrap();
        crate::db::put(&c, OPTION, "1").unwrap();
        assert_eq!(期末(&c, 202501, 202501), -1000000);
        assert_eq!(期末(&c, 202501, 202502), -3000000);
    }

    #[test]
    fn 九轮04_客户转项目不得倒推重复一月() {
        let c = 样本(项目);
        crate::db::put(&c, OPTION, "1").unwrap();
        assert_eq!(期末(&c, 202501, 202501), -1000000);
        assert_eq!(期末(&c, 202501, 202502), -3000000);
    }

    #[test]
    fn 九轮05_反复交接按各自真实期初起算() {
        let c = 样本(项目);
        crate::db::put(&c, OPTION, "1").unwrap();
        c.execute_batch("UPDATE entries SET dims='客户:甲' WHERE k='J' AND p=202501")
            .unwrap();
        for (p, ds, opening, cr) in [
            (202503, 客户, -300, 20),
            (202504, 项目, -320, 10),
            (202505, 客户, -5, 2),
        ] {
            for k in ["H", "J"] {
                c.execute("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price,day,v,word,no,main,party,memo,fx,ref)
                    VALUES(?1,?2,?2,?2,?2,'1122','应收账款',?3,?4,0,?5,?4-?5,1,1,'','','','2025-'||substr(?2,5,2)||'-01',?2,'记','1','','','','','')",
                    rusqlite::params![k,p,ds,opening*10000,cr*10000]).unwrap();
            }
        }
        c.execute_batch("INSERT INTO flows SELECT * FROM monthly WHERE p>=202503")
            .unwrap();
        let q = serde_json::from_value(
            json!({"page":"辅助明细","from":202501,"to":202505,"code":"1122","exactCode":true}),
        )
        .unwrap();
        let t = crate::db::query::query(&c, &q).unwrap();
        assert_eq!(
            t.ids.iter().map(|v| v.1).collect::<Vec<_>>(),
            [-100, -300, -320, -330, -7].map(|v| Some(v * 10000))
        );
        for (p, n) in [
            (202501, -100),
            (202502, -300),
            (202503, -320),
            (202504, -330),
            (202505, -337),
        ] {
            assert_eq!(期末(&c, 202501, p), n * 10000, "{p}");
        }
    }

    #[test]
    fn 九轮05_逐笔余额按分户重新启用月份起算() {
        let c = 样本(项目);
        crate::db::put(&c, OPTION, "1").unwrap();
        c.execute_batch("UPDATE entries SET dims='客户:甲' WHERE k='J' AND p=202501;
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line,qty,unit,price,day,v,word,no,main,party,memo,fx,ref)
            VALUES('J',202503,'202503',202503,202503,'1122','应收账款','客户:甲',0,200000,2,1,'','','','2025-03-01','202503','记','1','','','','','');
            INSERT INTO flows SELECT * FROM monthly WHERE p=202503").unwrap();
        for (from, to) in [
            (202501, 202503),
            (202502, 202503),
            (202501, 202502),
            (202503, 202503),
        ] {
            for filter in [json!([]), json!([["客户", "甲"]])] {
                let q=serde_json::from_value(json!({"page":"辅助明细","from":from,"to":to,"code":"1122","exactCode":true,"dimFilters":filter})).unwrap();
                let t = crate::db::query::query(&c, &q).unwrap();
                let expected = [(2, Some(-1000000)), (5, Some(-3000000)), (7, Some(-200000))];
                assert_eq!(
                    t.ids,
                    &expected[(from - 202501) as usize..(to - 202500) as usize],
                    "{from}-{to} {filter}"
                );
            }
        }
        let t = build(
            &c,
            &Query {
                from: 202503,
                to: 202503,
                ..Default::default()
            },
            true,
        )
        .unwrap();
        assert_eq!(
            signed(t.rows.iter().find(|r| r[3] == 客户).unwrap(), 8).unwrap(),
            Some(-200000)
        );
    }

    #[test]
    fn 八轮03_多项目累计只保留客户月发生额() {
        let c = 多项目累计();
        for from in [202502, 202501] {
            let t = 余额(&c, from);
            assert_eq!(
                t.rows
                    .iter()
                    .filter_map(|r| signed(r, 8).unwrap())
                    .sum::<i64>(),
                -3000000
            );
            if from == 202502 {
                let row = t.rows.iter().find(|r| r[3] == 客户).unwrap();
                assert_eq!(&row[4..10], ["", "", "0.00", "200.00", "", ""]);
            }
            let v =
                party_cross_summary(&c, &json!({"party":"甲","from":from,"to":202502})).unwrap();
            assert_eq!(v["net"], "-300.00");
            assert_eq!(v["cr"], if from == 202502 { "200.00" } else { "300.00" });
        }
    }

    fn 项目转客户() -> Connection {
        let c = 累计(100);
        c.execute_batch("UPDATE entries SET dims=CASE p WHEN 202501 THEN '客户:甲；项目:A' ELSE '客户:甲' END WHERE k='H'").unwrap();
        c
    }

    #[test]
    fn 八轮04_客户本月与累计并存承接项目期末() {
        let c = 项目转客户();
        c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            VALUES('H',202502,'202502',202502,202502,'1122','应收账款','客户:甲',-1000000,0,2000000,-3000000,1,2,'','')").unwrap();
        for from in [202502, 202501] {
            let t = 余额(&c, from);
            assert_eq!(
                t.rows
                    .iter()
                    .filter_map(|r| signed(r, 8).unwrap())
                    .sum::<i64>(),
                -3000000
            );
            assert_eq!(t.rows.len(), 1);
            assert_eq!(
                t.rows[0][7],
                if from == 202502 { "200.00" } else { "300.00" }
            );
        }
    }

    #[test]
    fn 八轮04_三月项目不得倒推重复二月客户余额() {
        let c = 项目转客户();
        crate::db::put(&c, OPTION, "1").unwrap();
        c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            VALUES('H',202503,'202503',202503,202503,'1122','应收账款','客户:甲；项目:A',-3000000,0,0,-3000000,1,3,'','')").unwrap();
        for from in [202502, 202501] {
            let t = 余额(&c, from);
            assert_eq!(
                t.rows
                    .iter()
                    .filter_map(|r| signed(r, 8).unwrap())
                    .sum::<i64>(),
                -3000000
            );
            assert_eq!(t.rows[0][3], 客户);
        }
    }

    #[test]
    fn 八轮04_仅有客户月表也须核平后才接替() {
        let c = 样本(项目);
        c.execute_batch("UPDATE entries SET dims=CASE p WHEN 202501 THEN '客户:甲；项目:A' ELSE '客户:甲' END WHERE k='H'").unwrap();
        for from in [202501, 202502] {
            let t = 余额(&c, from);
            assert_eq!(
                t.rows
                    .iter()
                    .filter_map(|r| signed(r, 8).unwrap())
                    .sum::<i64>(),
                -3000000
            );
            assert_eq!(
                t.rows.iter().filter_map(|r| val(&r[7]).ok()).sum::<i64>(),
                if from == 202501 { 3000000 } else { 2000000 }
            );
        }
        c.execute_batch("UPDATE entries SET opening=0,closing=-2000000 WHERE k='H' AND p=202502")
            .unwrap();
        assert_eq!(余额(&c, 202502).rows.len(), 2);
    }

    #[test]
    fn 八轮05_承接月原表期初冲突时留空提示() {
        let c = 样本(项目);
        c.execute_batch("UPDATE entries SET dims='客户:甲' WHERE k='J' AND p=202501;
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            VALUES('H',202503,'202503',202502,202503,'1122','应收账款','客户:甲；项目:A',-1100000,0,2000000,-3100000,2,3,'','')").unwrap();
        let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202503,
            "code":"1122","exactCode":true,"auxPeriodKeys":[[202502,项目]]}))
        .unwrap();
        let detail = crate::db::query::query(&c, &q).unwrap();
        assert_eq!((detail.opening, detail.ids[0].1), (None, None));
        assert!(detail.note.contains("期初"));
    }

    #[test]
    fn 八轮05_承接后按月份与凭证原始组合滚算() {
        let c = 样本(客户);
        let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202502,
            "code":"1122","exactCode":true,"auxPeriodKeys":[[202502,客户]]}))
        .unwrap();
        let detail = crate::db::query::query(&c, &q).unwrap();
        assert_eq!(
            (detail.opening, detail.ids[0].1),
            (Some(-1000000), Some(-3000000))
        );
        let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202502,
            "code":"1122","exactCode":true}))
        .unwrap();
        let all = crate::db::query::query(&c, &q).unwrap();
        assert_eq!(all.ids, [(2, Some(-1000000)), (5, Some(-3000000))]);
    }

    #[test]
    fn 八轮05_联查从项目承接月原表期初滚算() {
        let c = 样本(项目);
        c.execute_batch("UPDATE entries SET dims='客户:甲' WHERE k='J' AND p=202501")
            .unwrap();
        let q = serde_json::from_value(
            json!({"page":"辅助余额","from":202501,"to":202502,"dimFilters":[["项目","A"]]}),
        )
        .unwrap();
        let t = view(&c, &q).unwrap();
        let row = &t.page(&c, 0).unwrap()["rows"][0];
        assert_eq!(row["auxPeriodKeys"], json!([[202502, 项目]]));
        let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202502,
            "code":"1122","exactCode":true,"side":"贷","exactAux":true,"aux":项目,
            "auxKeys":row["auxKeys"],"auxPeriodKeys":row["auxPeriodKeys"]}))
        .unwrap();
        let detail = crate::db::query::query(&c, &q).unwrap();
        assert_eq!((detail.len(), detail.cr), (1, 2000000));
        assert_eq!(
            (detail.opening, detail.ids[0].1),
            (Some(-1000000), Some(-3000000))
        );
    }

    #[test]
    fn 七轮04_单查二月与合查截止余额一致() {
        let c = 累计(100);
        for from in [202501, 202502] {
            let t = 余额(&c, from);
            assert_eq!(
                t.rows
                    .iter()
                    .map(|r| signed(r, 8).unwrap().unwrap())
                    .sum::<i64>(),
                -3000000
            );
            assert_eq!(t.rows.len(), 1);
            if from == 202502 {
                assert_eq!(
                    &t.rows[0][4..10],
                    ["贷", "100.00", "0.00", "200.00", "贷", "300.00"]
                );
            }
        }
    }

    #[test]
    fn 七轮04_累计明细承接客户凭证也能拆月() {
        let c = 累计(100);
        c.execute_batch("UPDATE entries SET dims='客户:甲' WHERE k='J'")
            .unwrap();
        let t = 余额(&c, 202502);
        assert_eq!(t.rows.len(), 1);
        assert_eq!(
            &t.rows[0][4..10],
            ["贷", "100.00", "0.00", "200.00", "贷", "300.00"]
        );
        assert_eq!(
            t.page(&c, 0).unwrap()["rows"][0]["auxPeriodKeys"],
            json!([[202502, 客户]])
        );
    }

    #[test]
    fn 七轮05_多个项目月表归入客户累计() {
        let c = 累计(100);
        c.execute_batch("UPDATE entries SET dims=CASE p WHEN 202501 THEN '客户:甲；项目:A' ELSE '客户:甲' END WHERE k='H';
            UPDATE entries SET cr=600000,closing=-600000 WHERE p=202501 AND k IN ('J','H');
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            SELECT k,p,rawp,firstp,cover,code,name,'客户:甲；项目:B',0,0,400000,-400000,src,2,'',''
            FROM entries WHERE p=202501 AND k IN ('J','H')").unwrap();
        let t = 余额(&c, 202501);
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.rows[0][7], "300.00");
        assert!(t.incomplete_flows.is_empty());
        assert_eq!(
            t.page(&c, 0).unwrap()["rows"][0]["auxPeriodKeys"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn 七轮05_客户累计覆盖项目月表() {
        let c = 累计(100);
        c.execute_batch("UPDATE entries SET dims=CASE p WHEN 202501 THEN '客户:甲；项目:A' ELSE '客户:甲' END WHERE k='H'").unwrap();
        for from in [202501, 202502] {
            let t = 余额(&c, from);
            assert_eq!(
                t.rows.iter().map(|r| val(&r[7]).unwrap()).sum::<i64>(),
                if from == 202501 { 3000000 } else { 2000000 }
            );
            assert_eq!(t.rows.len(), 1);
            assert_eq!(signed(&t.rows[0], 8).unwrap(), Some(-3000000));
            assert_eq!(
                signed(&t.rows[0], 4).unwrap(),
                Some(if from == 202501 { 0 } else { -1000000 })
            );
            let page = t.page(&c, 0).unwrap();
            let q = serde_json::from_value(json!({"page":"辅助明细","from":from,"to":202502,
                "code":"1122","side":"贷","auxPeriodKeys":page["rows"][0]["auxPeriodKeys"]}))
            .unwrap();
            assert_eq!(
                super::super::query::query(&c, &q).unwrap().cr,
                if from == 202501 { 3000000 } else { 2000000 }
            );
        }
        c.execute_batch("UPDATE entries SET cr=1500000 WHERE p=202501 AND k='H'")
            .unwrap();
        assert!(!余额(&c, 202501).incomplete_flows.is_empty());
    }

    #[test]
    fn 七轮06_承接后调整与次年期初() {
        let c = 样本(项目);
        crate::db::put(&c, OPTION, "1").unwrap();
        c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line,qty,unit,price)
            VALUES('J',202513,'202513',202513,202513,'1122','应收账款','客户:甲',0,200000,2,1,'','','');
            INSERT INTO flows SELECT * FROM monthly WHERE p=202513").unwrap();
        for (from, to, col) in [(202501, 202512, 8), (202601, 202601, 4)] {
            let t = build(
                &c,
                &Query {
                    from,
                    to,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
            assert_eq!(
                t.rows
                    .iter()
                    .map(|r| signed(r, col).unwrap().unwrap())
                    .sum::<i64>(),
                -3200000
            );
            assert_eq!(signed(&t.rows[0], col).unwrap(), Some(-200000));
        }
    }

    #[test]
    fn 七轮06_承接后普通新业务从零滚算() {
        let c = 样本(项目);
        crate::db::put(&c, OPTION, "1").unwrap();
        c.execute_batch("INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,dr,cr,src,line,qty,unit,price)
            VALUES('J',202503,'202503',202503,202503,'1122','应收账款','客户:甲',0,200000,2,1,'','','');
            INSERT INTO flows SELECT * FROM monthly WHERE p=202503").unwrap();
        let t = build(
            &c,
            &Query {
                from: 202503,
                to: 202503,
                ..Default::default()
            },
            true,
        )
        .unwrap();
        assert_eq!(
            &t.rows[0][4..10],
            ["平", "0.00", "0.00", "20.00", "贷", "20.00"]
        );
    }

    #[test]
    fn 七轮07_筛选后精确成员命中原始客户凭证() {
        let c = 样本(客户);
        let q = serde_json::from_value(json!({"page":"辅助余额","from":202502,"to":202502,
            "dimFilters":[["项目","A"]]}))
        .unwrap();
        let t = view(&c, &q).unwrap();
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.rows[0][7], "200.00");
        let row = &t.page(&c, 0).unwrap()["rows"][0];
        assert_eq!(row["auxPeriodKeys"], json!([[202502, 客户]]));
        let q = serde_json::from_value(json!({"page":"辅助明细","from":202502,"to":202502,
            "code":"1122","exactCode":true,"side":"贷","exactAux":true,"aux":客户,
            "auxKeys":row["auxKeys"],"auxPeriodKeys":row["auxPeriodKeys"]}))
        .unwrap();
        let detail = crate::db::query::query(&c, &q).unwrap();
        assert_eq!((detail.len(), detail.cr), (1, 2000000));
    }

    #[test]
    fn 七轮展示_展开原分户与联查键分开() {
        let c = 样本(客户);
        let v = aux_children(&c, "1122", 202501, 202502, "原始组合").unwrap();
        assert_eq!(v["rows"][1]["displayAux"], 项目);
        assert_eq!(v["rows"][1]["auxPeriodKeys"], json!([[202502, 客户]]));
    }

    #[test]
    fn 项目累计覆盖客户月表() {
        let t = 余额(&累计(100), 202501);
        assert_eq!(
            t.rows.iter().map(|r| val(&r[7]).unwrap()).sum::<i64>(),
            3000000
        );
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.rows[0][3], 项目);
    }

    #[test]
    fn 月表与累计明细冲突明确待核() {
        let t = 余额(&累计(150), 202501);
        assert!(t.rows.iter().any(|r| r[13].contains("待核")));
        assert!(!t.incomplete_flows.is_empty());
        assert_ne!(
            t.rows.iter().filter_map(|r| val(&r[7]).ok()).sum::<i64>(),
            4500000
        );
    }

    #[test]
    fn 查询延长后不重复累计已核平的月份() {
        let c = 累计(100);
        let t = view(
            &c,
            &Query {
                page: "辅助余额".into(),
                from: 202501,
                to: 202503,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            t.rows.iter().map(|r| val(&r[7]).unwrap()).sum::<i64>(),
            3000000
        );
    }

    #[test]
    fn 多个项目不能共用一笔客户凭证串查上月() {
        let c = 样本(客户);
        c.execute_batch("UPDATE entries SET cr=1200000,closing=-2200000 WHERE k='H' AND p=202502;
            INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,unit,price)
            VALUES('H',202502,'202502',202502,202502,'1122','应收账款','客户:甲；项目:B',0,0,800000,-800000,1,2,'','')").unwrap();
        let t = 余额(&c, 202501);
        let page = t.page(&c, 0).unwrap();
        for i in [1, 2] {
            let row = &page["rows"][i];
            assert!(t.rows[i][13].contains("缺少分项凭证依据"));
            let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202502,
                "code":"1122","exactCode":true,"side":"贷","aux":t.rows[i][3],"exactAux":true,
                "auxPeriodKeys":row["auxPeriodKeys"].as_array().cloned().unwrap_or_default()}))
            .unwrap();
            assert_eq!(crate::db::query::query(&c, &q).unwrap().len(), 0);
        }
    }

    #[test]
    fn 新分户当月缺凭证不能查出旧月份() {
        let c = 样本(项目);
        c.execute_batch("UPDATE entries SET dims='客户:乙' WHERE k='J' AND p=202502")
            .unwrap();
        let t = 余额(&c, 202501);
        let page = t.page(&c, 0).unwrap();
        let i = t.rows.iter().position(|r| r[3] == 项目).unwrap();
        let row = &page["rows"][i];
        let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202502,
            "code":"1122","exactCode":true,"side":"贷","aux":项目,"exactAux":true,
            "auxPeriodKeys":row["auxPeriodKeys"].as_array().cloned().unwrap_or_default()}))
        .unwrap();
        assert_eq!(crate::db::query::query(&c, &q).unwrap().len(), 0);
        assert!(t.rows[i][13].contains("缺少分项凭证依据"));
        let expanded = aux_children(&c, "1122", 202501, 202502, "原始组合").unwrap();
        let project = expanded["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["name"] == 项目)
            .unwrap();
        assert_eq!(project["auxPeriodKeys"], json!([[202502, 项目]]));
    }

    #[test]
    fn 跨年联查十二月与独立调整期分开() {
        let c = 样本(项目);
        c.execute_batch(
            "UPDATE entries SET p=p+11,firstp=p+11,cover=p+11,rawp=p+11;
            INSERT INTO flows SELECT * FROM monthly",
        )
        .unwrap();
        let t = view(
            &c,
            &Query {
                page: "辅助余额".into(),
                from: 202512,
                to: 202601,
                ..Default::default()
            },
        )
        .unwrap();
        let page = t.page(&c, 0).unwrap();
        for (i, p) in [(0, 202512), (1, 202513)] {
            assert_eq!(page["rows"][i]["auxPeriodKeys"], json!([[p, 项目]]));
        }
    }

    #[test]
    fn 跨月滚算承接后旧余额不再带入次年() {
        let c = 样本(项目);
        crate::db::put(&c, OPTION, "1").unwrap();
        c.execute_batch(
            "UPDATE entries SET p=202503,firstp=202503,cover=202503,rawp='202503'
            WHERE p=202502;
            INSERT INTO flows SELECT * FROM monthly WHERE p=202503",
        )
        .unwrap();
        for p in [202503, 202601] {
            let t = build(
                &c,
                &Query {
                    from: p,
                    to: p,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
            assert_eq!(
                t.rows
                    .iter()
                    .map(|r| signed(r, 8).unwrap().unwrap_or(0))
                    .sum::<i64>(),
                -3000000
            );
        }
    }

    #[test]
    fn 交叉分户按贡献月精确联查() {
        let c = 样本(客户);
        let t = 余额(&c, 202501);
        assert_eq!(t.rows.len(), 2);
        let page = t.page(&c, 0).unwrap();
        println!("交叉分户样本 {page}");
        for (i, ds, amount, p, member, id) in [
            (0, 客户, 100, 202501, 项目, 2),
            (1, 项目, 200, 202502, 客户, 5),
        ] {
            let row = &page["rows"][i];
            assert_eq!(t.rows[i][3], ds);
            assert_eq!(t.rows[i][7], format!("{amount}.00"));
            // 余额行双击还会将联查对象拆成维度筛选条件。
            let filters = dimensions(row["auxiliary"].as_str().unwrap_or(ds))
                .filter_map(|s| s.split_once(':'))
                .collect::<Vec<_>>();
            let q = serde_json::from_value(json!({"page":"辅助明细","from":202501,"to":202502,
                "code":"1122","exactCode":true,"exactAux":true,"side":"贷",
                "dimFilters":filters,
                "auxKeys":row["auxKeys"],"auxPeriodKeys":row["auxPeriodKeys"]}))
            .unwrap();
            let detail = crate::db::query::query(&c, &q).unwrap();
            assert_eq!((detail.len(), detail.cr), (1, amount * 10000));
            assert_eq!(detail.ids[0].0, id);
            assert_eq!(row["auxPeriodKeys"], json!([[p, member]]));
        }
    }
}
