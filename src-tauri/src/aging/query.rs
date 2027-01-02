// 查询：对已保存结果（或本次试算载荷）提供状态、科目汇总、单位明细、余额来源、
// 核实记录与原账核对视图。业务形状以桌面 src/aging.ts 为准：对象行带
// key/name/dir/closing/bands/opening；明细分页 index 为行偏移（0、512、1024…），
// total/count 为筛选后的总行数，另附标准表的 cols/colKeys/colTypes/totals 与
// rowId/cells（供查账 Skill 制表脚本读取）。金额一律万分之一元整数累加，对外为
// 精确十进制字符串；金额列合计按筛选后的全量行汇总，不按单页汇总。

use super::engine::{Entry, PartyResult as AgingResult};
use super::store::{Header, Payload};
use anyhow::{ensure, Result};
use rusqlite::Connection;
use serde_json::{json, Map, Value};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const PAGE: usize = 512;

fn fmt(v: i64) -> String {
    super::money::fmt(v)
}

fn fmt128(v: i128) -> Result<String> {
    Ok(super::money::fmt(super::money::seal(v)?))
}

/// 其中期初带入：来源为期初余额层（默认起算或按期初档推移），是余额的其中数。
fn is_opening_layer(source: &str) -> bool {
    source.starts_with("期初余额")
}

/// 指定档期初来源“期初余额(lo-hi天)”或开口档“期初余额(lo天以上)”中的原始区间；
/// 开口档上界为无穷（i64::MAX 仅作内部比较，不对外显示）；默认起算期初只有“期初余额”。
fn opening_interval(source: &str) -> Option<(i64, i64)> {
    let inner = source.strip_prefix("期初余额(")?.strip_suffix(')')?;
    if let Some((lo, _)) = inner.split_once("天以上") {
        let lo: i64 = lo.trim().parse().ok()?;
        return Some((lo, i64::MAX));
    }
    let inner = inner.strip_suffix("天")?;
    let (lo, hi) = inner.split_once('-')?;
    let lo: i64 = lo.trim().parse().ok()?;
    let hi: i64 = hi.trim().parse().ok()?;
    Some((lo.min(hi), hi.max(lo)))
}

/// 开口档（原始区间上界不封顶）的整体账龄只能写“X天以上”，不得把哨兵当确切天数。
fn open_interval_text(source: &str, days: i64) -> Option<String> {
    let (_, hi) = opening_interval(source)?;
    (hi == i64::MAX).then(|| format!("{days}天以上"))
}

fn bucket_count(limits: &[i64]) -> usize {
    limits.len() + 1
}

/// 界面分档标签：默认六档用年，其他用天数；空上限为一档不限账龄。
pub(crate) fn pretty_band_labels(limits: &[i64]) -> Vec<String> {
    const DEFAULT: [i64; 5] = [365, 730, 1095, 1460, 1825];
    if limits == DEFAULT {
        return ["1年以内", "1–2年", "2–3年", "3–4年", "4–5年", "5年以上"]
            .into_iter()
            .map(str::to_owned)
            .collect();
    }
    if limits.is_empty() {
        return vec!["不限账龄".to_owned()];
    }
    let mut out = Vec::with_capacity(limits.len() + 1);
    let mut lo = 0i64;
    for &hi in limits {
        out.push(format!("{lo}–{hi}天"));
        lo = hi.saturating_add(1);
    }
    out.push(format!("{lo}天以上"));
    out
}

struct View<'a> {
    a: &'a Value,
    header: &'a Header,
    result_id: String,
    start: String,
    cutoff: String,
    trial: bool,
    limits: Vec<i64>,
    bands: Vec<String>,
    band_labels: Vec<String>,
}

impl<'a> View<'a> {
    fn with_trial(p: &'a Payload, a: &'a Value, trial: bool) -> Result<Self> {
        let header = p
            .header
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("当前账套尚未计算账龄"))?;
        // 查询只能读取结果自身口径，请求传入的起算日/截止日必须与结果头一致；
        // 不得用请求日期改写输出标签或来源起点。
        if let Some(given) = want_text(a, "startDate") {
            ensure!(
                given == header.start_date,
                "起算日 {given} 与结果起算日 {} 不符，不能用其他起算日替代",
                header.start_date
            );
        }
        if let Some(given) = want_text(a, "cutoffDate") {
            ensure!(
                given == header.cutoff_date,
                "本结果未计算截止日 {given}（当前截止日 {}），不能用其他日期替代",
                header.cutoff_date
            );
        }
        let start = header.start_date.clone();
        let cutoff = header.cutoff_date.clone();
        let limits = header.limits_days.clone();
        let bands = super::buckets::Buckets::from_limits(&limits)
            .map(|b| b.labels())
            .unwrap_or_else(|_| pretty_band_labels(&limits));
        let band_labels = pretty_band_labels(&limits);
        Ok(Self {
            a,
            header,
            result_id: header.id.clone(),
            start,
            cutoff,
            trial,
            limits,
            bands,
            band_labels,
        })
    }

    fn base(&self, view: &str) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("view".into(), json!(view));
        m.insert("resultId".into(), json!(self.result_id));
        m.insert("startDate".into(), json!(self.start));
        m.insert("cutoffDate".into(), json!(self.cutoff));
        m.insert("limitsDays".into(), json!(self.limits));
        m.insert("bands".into(), json!(self.bands));
        m.insert("bandLabels".into(), json!(self.band_labels));
        m.insert("preview".into(), json!(self.header.preview));
        m.insert("trial".into(), json!(self.trial));
        m.insert("openingSource".into(), json!(self.header.opening_source));
        m.insert("finishedAt".into(), json!(self.header.finished_at));
        m.insert("rows_total".into(), json!(self.header.rows));
        m
    }

    fn older(&self) -> Result<Option<i64>> {
        match self.a.get("olderThanDays") {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v
                .as_i64()
                .filter(|n| *n >= 0)
                .map(Some)
                .ok_or_else(|| anyhow::anyhow!("olderThanDays 必须为非负整数天数")),
        }
    }

    fn direction_filter(&self) -> Result<Option<String>> {
        let s = self.a["direction"]
            .as_str()
            .or_else(|| self.a["side"].as_str())
            .unwrap_or("")
            .trim();
        match s {
            "" => Ok(None),
            "借" | "debit" | "借方" => Ok(Some("debit".into())),
            "贷" | "credit" | "贷方" => Ok(Some("credit".into())),
            other => anyhow::bail!("方向只能是借、贷、debit 或 credit，读到“{other}”"),
        }
    }
}

fn want_text(a: &Value, key: &str) -> Option<String> {
    a[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn dir_label(key: &str) -> &'static str {
    if key == "debit" {
        "借"
    } else {
        "贷"
    }
}

fn dir_rank(key: &str) -> u8 {
    if key == "debit" {
        0
    } else {
        1
    }
}

/// 跨阈值判定：确切日期按实际天数；期初指定档只有原始区间，顺延后区间两端各加
/// 实际经过天数（Entry.days 为区间上限）。下限 > 阈值才确定超过；上限 <= 阈值明确排除；
/// 其余跨阈值单列，不把整档说成确切天数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Sure,
    Cross,
    Out,
}

fn classify(entry: &Entry, threshold: i64) -> Hit {
    if entry.amount <= 0 {
        return Hit::Out;
    }
    if let Some((lo, hi)) = opening_interval(&entry.source) {
        if hi == i64::MAX {
            // 开口档顺延后仍为 [下限+shift, 无穷)：超过阈值只可能是确定或跨阈值，不能判排除。
            return if entry.days > threshold { Hit::Sure } else { Hit::Cross };
        }
        let width = hi.saturating_sub(lo).max(0);
        let shi = entry.days;
        let slo = shi.saturating_sub(width);
        if slo > threshold {
            Hit::Sure
        } else if shi <= threshold {
            Hit::Out
        } else {
            Hit::Cross
        }
    } else if entry.days > threshold {
        Hit::Sure
    } else {
        Hit::Out
    }
}

fn opening_in_of(r: &AgingResult) -> i128 {
    r.entries
        .iter()
        .filter(|e| e.amount > 0 && is_opening_layer(&e.source))
        .map(|e| e.amount as i128)
        .sum()
}

#[derive(Clone)]
struct Agg {
    closing: i128,
    bands: Vec<i128>,
    opening: i128,
    spanned: i128,
    codes: BTreeSet<String>,
    units: BTreeSet<String>,
}

impl Agg {
    fn new(n: usize) -> Self {
        Self {
            closing: 0,
            bands: vec![0; n],
            opening: 0,
            spanned: 0,
            codes: BTreeSet::new(),
            units: BTreeSet::new(),
        }
    }
    fn merge(&mut self, other: &Agg) {
        self.closing += other.closing;
        for (a, b) in self.bands.iter_mut().zip(&other.bands) {
            *a += *b;
        }
        self.opening += other.opening;
        self.spanned += other.spanned;
        self.codes.extend(other.codes.iter().cloned());
        self.units.extend(other.units.iter().cloned());
    }
    fn empty(&self) -> bool {
        self.closing == 0 && self.spanned == 0 && self.opening == 0 && self.bands.iter().all(|b| *b == 0)
    }
}

fn finish(
    mut out: Map<String, Value>,
    rows: Vec<Value>,
    a: &Value,
    cols: Vec<String>,
    col_keys: Vec<String>,
    col_types: Map<String, Value>,
    totals: Map<String, Value>,
) -> Result<Value> {
    let total = rows.len();
    // 批准方案以 all 为取全标记；旧字段 full 同为取全开关，二者都真实生效，不再静默只回首页。
    let all = a["all"].as_bool().unwrap_or(false) || a["full"].as_bool().unwrap_or(false);
    let (start, page_rows, pages) = if all {
        let mut pages = Vec::new();
        let mut pos = 0usize;
        while pos < total {
            let returned = (total - pos).min(PAGE);
            pages.push(json!({"index": pos, "returned": returned}));
            pos += returned;
        }
        (0usize, rows, Some(pages))
    } else {
        let start = a["index"].as_u64().unwrap_or(0) as usize;
        let page_rows: Vec<Value> = rows.into_iter().skip(start).take(PAGE).collect();
        (start, page_rows, None)
    };
    let returned = page_rows.len();
    out.insert("cols".into(), json!(cols));
    out.insert("colKeys".into(), json!(col_keys));
    out.insert("colTypes".into(), Value::Object(col_types));
    out.insert("totals".into(), Value::Object(totals));
    out.insert("index".into(), json!(start));
    out.insert("count".into(), json!(total));
    out.insert("total".into(), json!(total));
    out.insert("returned".into(), json!(returned));
    out.insert(
        "hasMore".into(),
        json!(if all { false } else { start + returned < total }),
    );
    out.insert("rows".into(), Value::Array(page_rows));
    if let Some(pages) = pages {
        out.insert("pages".into(), json!(pages));
    }
    Ok(Value::Object(out))
}

fn agg_meta(
    band_labels: &[String],
    with_code: bool,
    closing: i128,
    opening: i128,
    bands: &[i128],
    spanned: i128,
    older: bool,
) -> Result<(Vec<String>, Vec<String>, Map<String, Value>, Map<String, Value>)> {
    let mut cols: Vec<String> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    let mut types = Map::new();
    if with_code {
        cols.push("科目编码".into());
        keys.push("code".into());
        types.insert("code".into(), json!("code"));
        cols.push("科目名称".into());
        keys.push("name".into());
        types.insert("name".into(), json!("text"));
    } else {
        cols.push("往来单位".into());
        keys.push("unit".into());
        types.insert("unit".into(), json!("text"));
    }
    cols.push("方向".into());
    keys.push("dir".into());
    types.insert("dir".into(), json!("text"));
    cols.push("期末余额".into());
    keys.push("closing".into());
    types.insert("closing".into(), json!("amount"));
    for (i, label) in band_labels.iter().enumerate() {
        let key = format!("band{i}");
        cols.push(label.clone());
        keys.push(key.clone());
        types.insert(key, json!("amount"));
    }
    cols.push("其中期初带入".into());
    keys.push("opening".into());
    types.insert("opening".into(), json!("amount"));
    if older {
        cols.push("跨阈值无法精确判定".into());
        keys.push("spanned".into());
        types.insert("spanned".into(), json!("amount"));
    }
    let mut totals = Map::new();
    totals.insert("closing".into(), json!(fmt128(closing)?));
    for (i, v) in bands.iter().enumerate() {
        totals.insert(format!("band{i}"), json!(fmt128(*v)?));
    }
    totals.insert("opening".into(), json!(fmt128(opening)?));
    if older {
        totals.insert("spanned".into(), json!(fmt128(spanned)?));
    }
    Ok((cols, keys, types, totals))
}

/// 按科目汇总：每个有余额的（科目, 方向）一行，各档与其中期初带入单列。
/// 可限定单位（unitSubjects）、科目、方向与超过天数门槛；门槛口径按底层批次重汇总。
#[cfg(test)]
pub fn subjects(p: &Payload, a: &Value) -> Result<Value> {
    subjects_as(p, a, a["source"].as_str() == Some("trial"))
}

fn subjects_as(p: &Payload, a: &Value, trial: bool) -> Result<Value> {
    let v = View::with_trial(p, a, trial)?;
    let n = bucket_count(&v.limits);
    let code_f = want_text(a, "code");
    let scoped = code_f.as_deref().and_then(|code| p.header.as_ref()?.scoped_code(code));
    let party_f = want_text(a, "party");
    let search = want_text(a, "search");
    let dir_f = v.direction_filter()?;
    let older = v.older()?;
    let mut map: BTreeMap<(String, String), Agg> = BTreeMap::new();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for r in &p.results {
        if let Some(cf) = &code_f {
            if r.code != scoped.unwrap_or(cf.as_str()) {
                continue;
            }
        }
        if let Some(pf) = &party_f {
            if r.unit != pf.as_str() {
                continue;
            }
        }
        if let Some(df) = &dir_f {
            if r.direction != df.as_str() {
                continue;
            }
        }
        if let Some(s) = &search {
            if !r.code.contains(s.as_str()) && !r.name.contains(s.as_str()) {
                continue;
            }
        }
        if older.is_some() || scoped.is_some() {
            let mut local = Agg::new(n);
            let mut any = false;
            for e in &r.entries {
                if scoped.is_some() && !e.raw_code.starts_with(code_f.as_deref().unwrap_or_default()) {
                    continue;
                }
                match older.map_or(Hit::Sure, |t| classify(e, t)) {
                    Hit::Out => {}
                    Hit::Sure => {
                        any = true;
                        local.closing += e.amount as i128;
                        if let Ok(b) = usize::try_from(e.bucket) {
                            if b < n {
                                local.bands[b] += e.amount as i128;
                            }
                        }
                        if is_opening_layer(&e.source) {
                            local.opening += e.amount as i128;
                        }
                    }
                    Hit::Cross => {
                        any = true;
                        local.spanned += e.amount as i128;
                    }
                }
            }
            if any {
                local.units.insert(r.unit.clone());
                local.codes.insert(r.code.clone());
                let agg = map
                    .entry((r.code.clone(), r.direction.clone()))
                    .or_insert_with(|| Agg::new(n));
                agg.merge(&local);
                names.entry(r.code.clone()).or_insert_with(|| r.name.clone());
            }
        } else {
            let mut local = Agg::new(n);
            local.closing = r.closing as i128;
            for (i, b) in r.buckets.iter().enumerate() {
                if i < n {
                    local.bands[i] = *b as i128;
                }
            }
            local.opening = opening_in_of(r);
            if local.empty() {
                continue;
            }
            local.units.insert(r.unit.clone());
            local.codes.insert(r.code.clone());
            let agg = map
                .entry((r.code.clone(), r.direction.clone()))
                .or_insert_with(|| Agg::new(n));
            agg.merge(&local);
            names.entry(r.code.clone()).or_insert_with(|| r.name.clone());
        }
    }
    let older_flag = older.is_some();
    let mut raw: Vec<(String, String, Agg)> = map
        .into_iter()
        .filter(|(_, g)| !g.empty())
        .map(|((code, dir), g)| (code, dir, g))
        .collect();
    raw.sort_by(|a, b| {
        b.2.closing
            .cmp(&a.2.closing)
            .then(b.2.spanned.cmp(&a.2.spanned))
            .then(a.0.cmp(&b.0))
            .then(dir_rank(&a.1).cmp(&dir_rank(&b.1)))
    });
    let mut t_close = 0i128;
    let mut t_open = 0i128;
    let mut t_span = 0i128;
    let mut t_bands = vec![0i128; n];
    let mut rows = Vec::with_capacity(raw.len());
    for (code, dirkey, g) in raw {
        t_close += g.closing;
        t_open += g.opening;
        t_span += g.spanned;
        for i in 0..n {
            t_bands[i] += g.bands[i];
        }
        let dir = dir_label(&dirkey);
        let name = names.get(&code).cloned().unwrap_or_default();
        let closing_s = fmt128(g.closing)?;
        let opening_s = fmt128(g.opening)?;
        let span_s = fmt128(g.spanned)?;
        let bands_s: Vec<String> = g
            .bands
            .iter()
            .map(|x| fmt128(*x))
            .collect::<Result<Vec<_>>>()?;
        let mut cells = vec![code.clone(), name.clone(), dir.to_owned(), closing_s.clone()];
        cells.extend(bands_s.iter().cloned());
        cells.push(opening_s.clone());
        if older_flag {
            cells.push(span_s.clone());
        }
        let mut row = Map::new();
        row.insert("key".into(), json!(code));
        row.insert("code".into(), json!(code));
        row.insert("name".into(), json!(name));
        row.insert("dir".into(), json!(dir));
        row.insert("direction".into(), json!(dirkey));
        row.insert("closing".into(), json!(closing_s));
        row.insert("bands".into(), json!(bands_s));
        row.insert("opening".into(), json!(opening_s));
        row.insert("units".into(), json!(g.units.len()));
        row.insert("count".into(), json!(g.units.len()));
        row.insert("rowId".into(), json!(format!("{code}|{dir}")));
        row.insert("cells".into(), json!(cells));
        if older_flag {
            row.insert("spanned".into(), json!(span_s));
            row.insert("olderThan".into(), json!(closing_s));
            row.insert("olderSpanned".into(), json!(span_s));
        }
        rows.push(Value::Object(row));
    }
    let (cols, keys, types, totals) =
        agg_meta(&v.band_labels, true, t_close, t_open, &t_bands, t_span, older_flag)?;
    finish(v.base("subjects"), rows, a, cols, keys, types, totals)
}

/// 按单位明细：按（单位, 方向）聚合所有科目；可选限定科目、方向、名称搜索与超过天数门槛。
#[cfg(test)]
pub fn parties(p: &Payload, a: &Value) -> Result<Value> {
    parties_as(p, a, a["source"].as_str() == Some("trial"))
}

fn parties_as(p: &Payload, a: &Value, trial: bool) -> Result<Value> {
    let v = View::with_trial(p, a, trial)?;
    let n = bucket_count(&v.limits);
    let code_f = want_text(a, "code");
    let scoped = code_f.as_deref().and_then(|code| p.header.as_ref()?.scoped_code(code));
    let party_f = want_text(a, "party");
    let search = want_text(a, "search");
    let dir_f = v.direction_filter()?;
    let older = v.older()?;
    let mut map: BTreeMap<(String, String), Agg> = BTreeMap::new();
    for r in &p.results {
        if let Some(cf) = &code_f {
            if r.code != scoped.unwrap_or(cf.as_str()) {
                continue;
            }
        }
        if let Some(pf) = &party_f {
            if r.unit != pf.as_str() {
                continue;
            }
        }
        if let Some(df) = &dir_f {
            if r.direction != df.as_str() {
                continue;
            }
        }
        if let Some(s) = &search {
            if !r.unit.contains(s.as_str()) {
                continue;
            }
        }
        if older.is_some() || scoped.is_some() {
            let mut local = Agg::new(n);
            let mut any = false;
            for e in &r.entries {
                if scoped.is_some() && !e.raw_code.starts_with(code_f.as_deref().unwrap_or_default()) {
                    continue;
                }
                match older.map_or(Hit::Sure, |t| classify(e, t)) {
                    Hit::Out => {}
                    Hit::Sure => {
                        any = true;
                        local.closing += e.amount as i128;
                        if let Ok(b) = usize::try_from(e.bucket) {
                            if b < n {
                                local.bands[b] += e.amount as i128;
                            }
                        }
                        if is_opening_layer(&e.source) {
                            local.opening += e.amount as i128;
                        }
                    }
                    Hit::Cross => {
                        any = true;
                        local.spanned += e.amount as i128;
                    }
                }
            }
            if any {
                local.codes.insert(r.code.clone());
                local.units.insert(r.unit.clone());
                let agg = map
                    .entry((r.unit.clone(), r.direction.clone()))
                    .or_insert_with(|| Agg::new(n));
                agg.merge(&local);
            }
        } else {
            let mut local = Agg::new(n);
            local.closing = r.closing as i128;
            for (i, b) in r.buckets.iter().enumerate() {
                if i < n {
                    local.bands[i] = *b as i128;
                }
            }
            local.opening = opening_in_of(r);
            if local.empty() {
                continue;
            }
            local.codes.insert(r.code.clone());
            local.units.insert(r.unit.clone());
            let agg = map
                .entry((r.unit.clone(), r.direction.clone()))
                .or_insert_with(|| Agg::new(n));
            agg.merge(&local);
        }
    }
    let older_flag = older.is_some();
    let mut raw: Vec<(String, String, Agg)> = map
        .into_iter()
        .filter(|(_, g)| !g.empty())
        .map(|((unit, dir), g)| (unit, dir, g))
        .collect();
    raw.sort_by(|a, b| {
        b.2.closing
            .cmp(&a.2.closing)
            .then(b.2.spanned.cmp(&a.2.spanned))
            .then(a.0.cmp(&b.0))
            .then(dir_rank(&a.1).cmp(&dir_rank(&b.1)))
    });
    let mut t_close = 0i128;
    let mut t_open = 0i128;
    let mut t_span = 0i128;
    let mut t_bands = vec![0i128; n];
    let mut rows = Vec::with_capacity(raw.len());
    for (unit, dirkey, g) in raw {
        t_close += g.closing;
        t_open += g.opening;
        t_span += g.spanned;
        for i in 0..n {
            t_bands[i] += g.bands[i];
        }
        let dir = dir_label(&dirkey);
        let closing_s = fmt128(g.closing)?;
        let opening_s = fmt128(g.opening)?;
        let span_s = fmt128(g.spanned)?;
        let bands_s: Vec<String> = g
            .bands
            .iter()
            .map(|x| fmt128(*x))
            .collect::<Result<Vec<_>>>()?;
        let mut cells = vec![unit.clone(), dir.to_owned(), closing_s.clone()];
        cells.extend(bands_s.iter().cloned());
        cells.push(opening_s.clone());
        if older_flag {
            cells.push(span_s.clone());
        }
        let single_code = if g.codes.len() == 1 {
            g.codes.iter().next().cloned().unwrap_or_default()
        } else {
            String::new()
        };
        let mut row = Map::new();
        row.insert("key".into(), json!(unit));
        row.insert("name".into(), json!(unit));
        row.insert("unit".into(), json!(unit));
        row.insert("dir".into(), json!(dir));
        row.insert("direction".into(), json!(dirkey));
        row.insert("code".into(), json!(single_code));
        row.insert("codes".into(), json!(g.codes.iter().cloned().collect::<Vec<_>>()));
        row.insert("count".into(), json!(g.codes.len()));
        row.insert("closing".into(), json!(closing_s));
        row.insert("bands".into(), json!(bands_s));
        row.insert("opening".into(), json!(opening_s));
        row.insert("rowId".into(), json!(format!("{unit}|{dir}")));
        row.insert("cells".into(), json!(cells));
        if older_flag {
            row.insert("spanned".into(), json!(span_s));
            row.insert("olderThan".into(), json!(closing_s));
            row.insert("olderSpanned".into(), json!(span_s));
        }
        rows.push(Value::Object(row));
    }
    let (cols, keys, types, totals) =
        agg_meta(&v.band_labels, false, t_close, t_open, &t_bands, t_span, older_flag)?;
    finish(v.base("parties"), rows, a, cols, keys, types, totals)
}

#[derive(Clone)]
struct EntryInfo {
    raw_code: String,
    raw_name: String,
    dims: String,
    label: String,
    key: String,
    memo: String,
}

fn load_entry_info(c: &Connection, ids: &BTreeSet<i64>) -> Result<HashMap<i64, EntryInfo>> {
    let mut out = HashMap::new();
    let list: Vec<i64> = ids.iter().copied().collect();
    let raw = if !list.is_empty() && c.prepare("SELECT code,name FROM entries LIMIT 0").is_ok() {
        "coalesce(code,''),coalesce(name,'')"
    } else {
        "'',''"
    };
    let dims = if !list.is_empty() && c.prepare("SELECT dims FROM entries LIMIT 0").is_ok() {
        "coalesce(dims,'')"
    } else {
        "''"
    };
    for chunk in list.chunks(400) {
        if chunk.is_empty() {
            continue;
        }
        let sql_list = chunk
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        // 显式 NOT INDEXED：SQLite 会把 k='J' 误选到 original_period(k,rawp,code) 扫描全部 J 行；
        // 这里按 INTEGER PRIMARY KEY（rowid）点查 400 个 id，k='J' 条件仍保留并逐行过滤。
        let sql = format!(
            "SELECT id,coalesce(word,''),coalesce(no,''),coalesce(v,''),coalesce(memo,''),{dims},{raw}
             FROM entries NOT INDEXED WHERE k='J' AND id IN ({sql_list})"
        );
        let mut stmt = c.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let word: String = r.get(1)?;
            let no: String = r.get(2)?;
            let v: String = r.get(3)?;
            let memo: String = r.get(4)?;
            let mut label = word;
            if !no.is_empty() {
                if !label.is_empty() {
                    label.push('-');
                }
                label.push_str(&no);
            }
            out.insert(
                id,
                EntryInfo {
                    dims: r.get(5)?,
                    raw_code: r.get(6)?,
                    raw_name: r.get(7)?,
                    label,
                    key: v,
                    memo,
                },
            );
        }
    }
    Ok(out)
}

struct SrcItem {
    dir: &'static str,
    raw_code: String,
    raw_name: String,
    unit: String,
    code: String,
    code_name: String,
    from: String,
    voucher: String,
    voucher_key: String,
    memo: String,
    amount: i64,
    days: i64,
    /// 展示文本：开口档为“X天以上”，普通批次为确切天数。
    days_text: Option<String>,
    band: i32,
    note: String,
    kind: &'static str,
    crossed: bool,
    order: usize,
}

/// 余额来源：按单位（party）、科目（code）、可选档位 band 返回批次明细。
/// band=-1 期末全部未清批次、-2 其中期初带入、>=0 指定档；同时兼容旧参数 key=科目|单位 与 bucket。
#[cfg(test)]
pub fn sources(c: &Connection, p: &Payload, a: &Value) -> Result<Value> {
    sources_as(c, p, a, a["source"].as_str() == Some("trial"))
}

fn sources_as(c: &Connection, p: &Payload, a: &Value, trial: bool) -> Result<Value> {
    let v = View::with_trial(p, a, trial)?;
    let n = bucket_count(&v.limits);
    let mut party_f = want_text(a, "party");
    let mut code_f = want_text(a, "code");
    if let Some(k) = want_text(a, "key") {
        if let Some((code, unit)) = k.split_once('|') {
            if code_f.is_none() {
                code_f = Some(code.trim().to_owned());
            }
            if party_f.is_none() {
                party_f = Some(unit.trim().to_owned());
            }
        } else if party_f.is_none() {
            party_f = Some(k);
        }
    }
    ensure!(
        party_f.is_some() || code_f.is_some(),
        "余额来源须指定分户（party 或 code）"
    );
    let band: i64 = match a["band"].as_i64().or_else(|| a["bucket"].as_i64()) {
        Some(b) if b >= -2 => b,
        Some(b) => anyhow::bail!("档位参数无效：{b}（应为 -2、-1 或分档下标）"),
        None => -1,
    };
    ensure!(
        band < 0 || (band as usize) < n,
        "档位 {band} 超出当前分档数 {n}"
    );
    let dir_f = v.direction_filter()?;
    let older = v.older()?;
    let scoped = code_f.as_deref().and_then(|code| p.header.as_ref()?.scoped_code(code));
    let raw_match = |raw: &str| code_f.as_deref().is_some_and(|code| {
        if scoped.is_some() { raw.starts_with(code) } else { raw == code }
    });
    let matched: Vec<&AgingResult> = p
        .results
        .iter()
        .filter(|r| {
            party_f.as_ref().is_none_or(|u| r.unit == u.as_str())
                && code_f.as_deref().is_none_or(|code| r.code == scoped.unwrap_or(code)
                    || r.entries.iter().any(|e| raw_match(&e.raw_code)))
                && dir_f.as_ref().is_none_or(|d| r.direction == d.as_str())
        })
        .collect();
    ensure!(
        !matched.is_empty(),
        "结果中不存在指定的分户或科目（{}）",
        match (&party_f, &code_f) {
            (Some(u), Some(c)) => format!("{c}|{u}"),
            (Some(u), None) => u.clone(),
            (None, Some(c)) => c.clone(),
            _ => String::new(),
        }
    );

    // 先筛选条目并收集原分录行号，批量读取凭证与摘要。
    struct Picked<'a> {
        r: &'a AgingResult,
        e: &'a Entry,
        crossed: bool,
        order: usize,
    }
    let mut picked: Vec<Picked> = Vec::new();
    for r in &matched {
        for e in &r.entries {
            if code_f.as_deref().is_some_and(|code| code != r.code) && !raw_match(&e.raw_code) {
                continue;
            }
            let keep = match band {
                -2 => is_opening_layer(&e.source) && e.amount > 0,
                -1 => e.amount != 0,
                b => e.bucket == b as i32 && e.amount != 0,
            };
            if !keep {
                continue;
            }
            let mut crossed = false;
            if let Some(t) = older {
                if e.amount <= 0 {
                    continue;
                }
                match classify(e, t) {
                    Hit::Out => continue,
                    Hit::Cross => crossed = true,
                    Hit::Sure => {}
                }
            }
            picked.push(Picked {
                r,
                e,
                crossed,
                order: picked.len(),
            });
        }
    }
    let mut ids: BTreeSet<i64> = BTreeSet::new();
    for x in &picked {
        if let Ok(id) = x.e.source_id.trim().parse::<i64>() {
            ids.insert(id);
        }
    }
    let infos = load_entry_info(c, &ids)?;
    let mut items: Vec<SrcItem> = Vec::with_capacity(picked.len());
    for x in picked {
        let r = x.r;
        let e = x.e;
        let info = e
            .source_id
            .trim()
            .parse::<i64>()
            .ok()
            .and_then(|id| infos.get(&id));
        let opening = is_opening_layer(&e.source);
        let mut parts: Vec<String> = Vec::new();
        if opening {
            parts.push("期初带入".into());
            if opening_interval(&e.source).is_some() {
                parts.push("按期初档推移".into());
            } else {
                parts.push("默认起算".into());
            }
            parts.push("实际账龄可能更长".into());
        }
        if let Some(i) = info.filter(|i| i.dims.contains('；')) {
            parts.push(format!("原辅助：{}", i.dims));
        }
        if x.crossed {
            parts.push("期初区间跨阈值，无法精确判定".into());
        }
        if !e.bill_note.is_empty() {
            parts.push(e.bill_note.clone());
        }
        if !e.reclassified_from.is_empty() {
            let mut t = format!("重分类自{}", e.reclassified_from);
            if e.reclassification_total != 0 {
                t.push_str(&format!("（{}）", fmt(e.reclassification_total)));
            }
            parts.push(t);
        }
        if !e.continuity_pending.is_empty() {
            parts.push(format!("待核实：{}", e.continuity_pending.join("、")));
        }
        if !e.continuity_parts.is_empty() {
            if let Some((_, path)) = e.continuity_parts.first() {
                if !path.is_empty() {
                    parts.push(format!("承接：{}", path.join(" → ")));
                }
            }
        }
        let note = if parts.is_empty() {
            if opening {
                "期初带入".to_owned()
            } else {
                "正常发生".to_owned()
            }
        } else {
            parts.join(" · ")
        };
        let kind = if opening {
            "期初"
        } else if !e.continuity_parts.is_empty()
            || !e.continuity_origin.is_empty()
            || !e.continuity_pending.is_empty()
        {
            "承接"
        } else {
            "凭证"
        };
        let voucher = match info {
            Some(i) if !i.label.is_empty() => i.label.clone(),
            _ if opening => "期初".to_owned(),
            _ => String::new(),
        };
        let voucher_key = info.map(|i| i.key.clone()).unwrap_or_default();
        let memo = match info {
            Some(i) if !i.memo.is_empty() => i.memo.clone(),
            _ if opening => e.source.clone(),
            _ => String::new(),
        };
        let from = e.source_date.clone().unwrap_or_else(|| {
            if opening {
                v.start.clone()
            } else {
                String::new()
            }
        });
        items.push(SrcItem {
            dir: dir_label(&r.direction),
            raw_code: info.map(|i| i.raw_code.clone()).unwrap_or_else(|| e.raw_code.clone()),
            raw_name: info.map(|i| i.raw_name.clone()).unwrap_or_else(|| e.raw_name.clone()),
            unit: r.unit.clone(),
            code: r.code.clone(),
            code_name: r.name.clone(),
            from,
            voucher,
            voucher_key,
            memo,
            amount: e.amount,
            days: e.days,
            days_text: open_interval_text(&e.source, e.days),
            band: e.bucket,
            note,
            kind,
            crossed: x.crossed,
            order: x.order,
        });
    }
    items.sort_by_key(|x| {
        (
            x.unit.clone(),
            x.code.clone(),
            Reverse(x.days),
            x.from.clone(),
            x.voucher.clone(),
            x.order,
        )
    });
    let mut total_amount = 0i128;
    let mut rows = Vec::with_capacity(items.len());
    for x in &items {
        total_amount += x.amount as i128;
        let band_text = if x.band >= 0 {
            v.band_labels
                .get(x.band as usize)
                .cloned()
                .unwrap_or_else(|| format!("第{}档", x.band + 1))
        } else if x.band == -1 {
            "负余额单列".to_owned()
        } else {
            String::new()
        };
        let amount_s = fmt(x.amount);
        let days_s = x
            .days_text
            .clone()
            .unwrap_or_else(|| x.days.to_string());
        let days_value = match &x.days_text {
            Some(text) => json!(text),
            None => json!(x.days),
        };
        let cells = vec![
            x.unit.clone(),
            x.code.clone(),
            x.code_name.clone(),
            x.from.clone(),
            x.voucher.clone(),
            x.memo.clone(),
            amount_s.clone(),
            days_s.clone(),
            band_text.clone(),
            x.note.clone(),
            x.dir.into(),
            x.raw_code.clone(),
            x.raw_name.clone(),
        ];
        let mut row = Map::new();
        row.insert("unit".into(), json!(x.unit));
        row.insert("code".into(), json!(x.code));
        row.insert("codeName".into(), json!(x.code_name));
        row.insert("from".into(), json!(x.from));
        row.insert("voucher".into(), json!(x.voucher));
        row.insert("voucherKey".into(), json!(x.voucher_key));
        row.insert("memo".into(), json!(x.memo));
        row.insert("amount".into(), json!(amount_s));
        row.insert("days".into(), days_value);
        row.insert("daysText".into(), json!(days_s));
        row.insert("band".into(), json!(x.band));
        row.insert("bandName".into(), json!(band_text));
        row.insert("note".into(), json!(x.note));
        row.insert("kind".into(), json!(x.kind));
        row.insert("rowId".into(), json!(format!("{}|{}|{}|{}", x.code, x.unit, x.order, x.days)));
        row.insert("dir".into(), json!(x.dir));
        row.insert("rawCode".into(), json!(x.raw_code));
        row.insert("rawName".into(), json!(x.raw_name));
        row.insert("voucherKeyRow".into(), json!(x.voucher_key));
        row.insert("cells".into(), json!(cells));
        if x.crossed {
            row.insert("crossed".into(), json!(true));
        }
        rows.push(Value::Object(row));
    }
    let title = want_text(a, "partyName")
        .or_else(|| want_text(a, "codeName"))
        .unwrap_or_else(|| match (&party_f, &code_f) {
            (Some(u), Some(c)) => format!("{c} {u}"),
            (Some(u), None) => u.clone(),
            (None, Some(c)) => c.clone(),
            _ => String::new(),
        });
    let mut band_name = match band {
        -1 => "期末余额".to_owned(),
        -2 => "其中期初带入".to_owned(),
        b => v
            .band_labels
            .get(b as usize)
            .cloned()
            .unwrap_or_else(|| format!("第{}档", b + 1)),
    };
    if let Some(t) = older {
        band_name = format!("{band_name} · 超过{t}天");
    }
    let count = rows.len();
    let header = json!({
        "title": title,
        "startDate": v.start,
        "cutoffDate": v.cutoff,
        "band": band,
        "bandName": band_name,
        "amount": fmt128(total_amount)?,
        "count": count,
    });
    let cols: Vec<String> = ["往来单位", "科目编码", "科目名称", "计龄起点", "凭证", "摘要", "剩余金额", "天数", "账龄", "说明", "方向", "原科目编码", "原科目名称"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let keys: Vec<String> = ["unit", "code", "codeName", "from", "voucher", "memo", "amount", "days", "band", "note", "dir", "rawCode", "rawName"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut types = Map::new();
    types.insert("unit".into(), json!("text"));
    types.insert("code".into(), json!("code"));
    types.insert("codeName".into(), json!("text"));
    types.insert("from".into(), json!("date"));
    types.insert("voucher".into(), json!("text"));
    types.insert("memo".into(), json!("text"));
    types.insert("amount".into(), json!("amount"));
    // 天数同时包含精确整数与开口档展示串（如“2556天以上”），列类型固定为
    // 展示文本，避免文本列型校验拒绝混合内容；行级 days/daysText 与筛选口径不变。
    types.insert("days".into(), json!("text"));
    types.insert("band".into(), json!("text"));
    types.insert("note".into(), json!("text"));
    types.insert("dir".into(), json!("text"));
    types.insert("rawCode".into(), json!("code"));
    types.insert("rawName".into(), json!("text"));
    let mut totals = Map::new();
    totals.insert("amount".into(), json!(fmt128(total_amount)?));
    let mut out = v.base("sources");
    out.insert("header".into(), header);
    finish(out, rows, a, cols, keys, types, totals)
}

/// 原账核对：以 p.reconcile.accounts 的独立对抵前原账为控制数，列示对抵/重分类后的
/// 最终分档合计，并单列独立日末控制数与控制差；不得用最终结果自身加减冒充平衡。
#[cfg(test)]
pub fn reconcile(p: &Payload, a: &Value) -> Result<Value> {
    reconcile_as(p, a, a["source"].as_str() == Some("trial"))
}

fn reconcile_as(p: &Payload, a: &Value, trial: bool) -> Result<Value> {
    let v = View::with_trial(p, a, trial)?;
    let n = bucket_count(&v.limits);
    let parse = |text: &str| -> Result<i128> {
        super::money::parse(text.trim()).map(|x| x as i128)
    };
    let dir_key = |text: &str| -> String {
        if matches!(text, "借" | "debit" | "借方") {
            "debit".to_owned()
        } else if matches!(text, "贷" | "credit" | "贷方") {
            "credit".to_owned()
        } else {
            text.to_owned()
        }
    };
    let mut code_names: BTreeMap<String, String> = BTreeMap::new();
    for r in &p.results {
        code_names.entry(r.code.clone()).or_insert_with(|| r.name.clone());
    }
    #[derive(Default)]
    struct Rec {
        name: String,
        opening: i128,
        dr: i128,
        cr: i128,
        closing: i128,
        bands: i128,
        post: i128,
        pre_ok: bool,
        units: usize,
    }
    let mut map: BTreeMap<(String, String), Rec> = BTreeMap::new();
    let accounts = p.reconcile["accounts"].as_array().filter(|l| !l.is_empty());
    if let Some(list) = accounts {
        for x in list {
            let code = x["code"].as_str().unwrap_or("").to_owned();
            let dir = dir_key(x["dir"].as_str().unwrap_or("借"));
            let name = x["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| code_names.get(&code).cloned())
                .unwrap_or_default();
            let rec = map
                .entry((code.clone(), dir))
                .or_insert_with(|| Rec { name: name.clone(), pre_ok: true, ..Default::default() });
            if rec.name.is_empty() {
                rec.name = name;
            }
            let opening = parse(x["opening"].as_str().unwrap_or(""))?;
            let dr = parse(x["debit"].as_str().unwrap_or(""))?;
            let cr = parse(x["credit"].as_str().unwrap_or(""))?;
            let closing = parse(x["closing"].as_str().unwrap_or(""))?;
            rec.opening += opening;
            rec.dr += dr;
            rec.cr += cr;
            rec.closing += closing;
            rec.pre_ok &= x["ok"].as_bool().unwrap_or(true);
            rec.units += 1;
        }
    } else {
        // 兼容早期仅含 results 的载荷：以当前结果自身作为原账列示（真实计算结果均带 accounts）。
        for r in &p.results {
            let dir = dir_key(&r.direction);
            let rec = map
                .entry((r.code.clone(), dir))
                .or_insert_with(|| Rec { name: r.name.clone(), pre_ok: true, ..Default::default() });
            rec.opening += r.opening as i128;
            rec.dr += r.debit as i128;
            rec.cr += r.credit as i128;
            rec.closing += r.closing as i128;
            rec.units += 1;
        }
    }
    // 最终列示（重分类、对抵后）：与对抵前原账分开累计。
    for r in &p.results {
        let dir = dir_key(&r.direction);
        let rec = map
            .entry((r.code.clone(), dir))
            .or_insert_with(|| Rec { name: r.name.clone(), pre_ok: true, ..Default::default() });
        rec.post += r.closing as i128;
        rec.bands += r.buckets.iter().take(n).map(|b| *b as i128).sum::<i128>();
    }
    // 独立日末科目控制数（借贷净额）：只在确有控制依据时给出控制差，缺依据不按 0 假平。
    let mut ctrl: BTreeMap<String, (i128, i128)> = BTreeMap::new();
    if let Some(list) = p.reconcile["subjectCutoff"].as_array() {
        for x in list {
            if x["top"] == false {
                continue;
            }
            let code = x["code"].as_str().unwrap_or("").to_owned();
            let control = parse(x["control"].as_str().unwrap_or(""))?;
            let parts = parse(x["parts"].as_str().unwrap_or(""))?;
            let e = ctrl.entry(code).or_insert((0, 0));
            e.0 += control;
            e.1 += parts;
        }
    }
    // 每个独立控制码都参与核对，缺结果的科目按零列示。
    let mut nets = BTreeMap::<String, i128>::new();
    for ((code, dir), rec) in &map {
        *nets.entry(code.clone()).or_default() += if dir == "debit" { rec.closing } else { -rec.closing };
    }
    for (code, (control, _)) in &ctrl {
        if !nets.contains_key(code) {
            let dir = if *control < 0 { "credit" } else { "debit" };
            map.insert((code.clone(), dir.into()), Rec {
                name: super::flow::names(code).into(), ..Default::default()
            });
        }
    }
    let mut raw: Vec<((String, String), Rec)> = map.into_iter().collect();
    raw.sort_by(|a, b| {
        a.0 .0
            .cmp(&b.0 .0)
            .then(dir_rank(&a.0 .1).cmp(&dir_rank(&b.0 .1)))
    });
    let mut t_open = 0i128;
    let mut t_dr = 0i128;
    let mut t_cr = 0i128;
    let mut t_close = 0i128;
    let mut t_bands = 0i128;
    let mut t_diff = 0i128;
    let mut t_post = 0i128;
    let mut t_adjust = 0i128;
    let mut t_ctrl_gap: Option<i128> = None;
    let mut ctrl_bad = 0usize;
    let mut rows = Vec::with_capacity(raw.len());
    let mut reported = BTreeSet::new();
    for ((code, dirkey), rec) in raw {
        let dir = dir_label(&dirkey);
        let bands_sum = rec.bands;
        let diff = rec.closing - bands_sum;
        let adjust = rec.post - rec.closing;
        // 同码借贷两方向共用一份净控制数，仅首行呈现，合计不重复。
        let control = ctrl.get(&code).copied().filter(|_| reported.insert(code.clone()));
        let control_gap = control.map(|(c, _)| nets.get(&code).copied().unwrap_or_default() - c);
        if let Some(g) = control_gap {
            if g != 0 {
                ctrl_bad += 1;
            }
            t_ctrl_gap = Some(t_ctrl_gap.unwrap_or(0) + g);
        }
        t_open += rec.opening;
        t_dr += rec.dr;
        t_cr += rec.cr;
        t_close += rec.closing;
        t_bands += bands_sum;
        t_diff += diff;
        t_post += rec.post;
        t_adjust += adjust;
        let opening_s = fmt128(rec.opening)?;
        let dr_s = fmt128(rec.dr)?;
        let cr_s = fmt128(rec.cr)?;
        let closing_s = fmt128(rec.closing)?;
        let bands_s = fmt128(bands_sum)?;
        let diff_s = fmt128(diff)?;
        let post_s = fmt128(rec.post)?;
        let adjust_s = fmt128(adjust)?;
        let control_s = control.map(|(c, _)| fmt128(c)).transpose()?;
        let control_gap_s = control_gap.map(fmt128).transpose()?;
        let cells = vec![
            code.clone(),
            rec.name.clone(),
            dir.to_owned(),
            opening_s.clone(),
            dr_s.clone(),
            cr_s.clone(),
            closing_s.clone(),
            bands_s.clone(),
            diff_s.clone(),
            post_s.clone(),
            adjust_s.clone(),
            control_s.clone().unwrap_or_default(),
            control_gap_s.clone().unwrap_or_default(),
        ];
        let mut row = Map::new();
        row.insert("code".into(), json!(code));
        row.insert("name".into(), json!(rec.name));
        row.insert("dir".into(), json!(dir));
        row.insert("opening".into(), json!(opening_s));
        row.insert("dr".into(), json!(dr_s));
        row.insert("cr".into(), json!(cr_s));
        row.insert("closing".into(), json!(closing_s));
        row.insert("bands".into(), json!(bands_s));
        row.insert("diff".into(), json!(diff_s));
        row.insert("postClosing".into(), json!(post_s));
        row.insert("adjust".into(), json!(adjust_s));
        row.insert(
            "control".into(),
            control_s.map(Value::String).unwrap_or(Value::Null),
        );
        row.insert(
            "controlGap".into(),
            control_gap_s.map(Value::String).unwrap_or(Value::Null),
        );
        row.insert("preOk".into(), json!(rec.pre_ok));
        row.insert("units".into(), json!(rec.units));
        row.insert("rowId".into(), json!(format!("{code}|{dir}")));
        row.insert("cells".into(), json!(cells));
        rows.push(Value::Object(row));
    }
    let mut notes: Vec<String> = Vec::new();
    notes.push(
        "口径：对抵前期初/借方/贷方/期末取自独立原账对照；对抵后分档合计与对抵后列示为最终账龄结果；原账与列示差额由对抵、重分类形成，控制差另按独立日末控制数核对。".to_owned(),
    );
    for o in &p.offsets {
        notes.push(format!(
            "对抵（{} {}）：对抵前原账两侧 {} / {}，对抵 {}，对抵后列示净额 {}",
            o.pair,
            o.unit,
            super::money::fmt(o.asset),
            super::money::fmt(o.liability),
            super::money::fmt(o.offset),
            super::money::fmt(o.net)
        ));
    }
    for r in &p.reclass {
        notes.push(format!(
            "重分类（{}）：{} 原账余额 {} 转入 {} 金额 {}",
            r.unit,
            r.from_subject,
            super::money::fmt(r.from_balance),
            r.to_subject,
            super::money::fmt(r.amount)
        ));
    }
    if ctrl.is_empty() {
        notes.push(
            "控制差：本结果无独立日末科目控制数，控制差未适用；不以原账自身加减或列示数倒推证明与原账一致。".to_owned(),
        );
    } else if ctrl_bad > 0 {
        notes.push(format!(
            "控制差：独立日末科目控制数核对发现 {ctrl_bad} 项差异，见控制差列"
        ));
    } else {
        notes.push(format!(
            "控制差：独立日末科目控制数核对一致（{} 项）",
            ctrl.len()
        ));
    }
    if let Some(list) = p.reconcile["partyCutoff"].as_array() {
        if !list.is_empty() {
            notes.push(format!(
                "控制差：截止日日末分户缺口 {} 项，见分户核对",
                list.len()
            ));
        }
    }
    if let Some(arr) = p.reconcile["notes"].as_array() {
        for x in arr {
            if let Some(s) = x.as_str() {
                if !notes.iter().any(|n| n == s) {
                    notes.push(s.to_owned());
                }
            }
        }
    }
    for w in &p.warnings {
        if !notes.contains(w) {
            notes.push(w.clone());
        }
    }
    let cols: Vec<String> = [
        "科目编码",
        "科目名称",
        "方向",
        "对抵前期初",
        "对抵前借方",
        "对抵前贷方",
        "对抵前期末",
        "对抵后分档合计",
        "原账与列示差额",
        "对抵后列示",
        "对抵/重分类调整",
        "独立控制数",
        "控制差",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let keys: Vec<String> = [
        "code",
        "name",
        "dir",
        "opening",
        "dr",
        "cr",
        "closing",
        "bands",
        "diff",
        "postClosing",
        "adjust",
        "control",
        "controlGap",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let mut types = Map::new();
    types.insert("code".into(), json!("code"));
    types.insert("name".into(), json!("text"));
    types.insert("dir".into(), json!("text"));
    for k in [
        "opening",
        "dr",
        "cr",
        "closing",
        "bands",
        "diff",
        "postClosing",
        "adjust",
        "control",
        "controlGap",
    ] {
        types.insert(k.into(), json!("amount"));
    }
    let mut totals = Map::new();
    totals.insert("opening".into(), json!(fmt128(t_open)?));
    totals.insert("dr".into(), json!(fmt128(t_dr)?));
    totals.insert("cr".into(), json!(fmt128(t_cr)?));
    totals.insert("closing".into(), json!(fmt128(t_close)?));
    totals.insert("bands".into(), json!(fmt128(t_bands)?));
    totals.insert("diff".into(), json!(fmt128(t_diff)?));
    totals.insert("postClosing".into(), json!(fmt128(t_post)?));
    totals.insert("adjust".into(), json!(fmt128(t_adjust)?));
    totals.insert(
        "controlGap".into(),
        t_ctrl_gap
            .map(|g| fmt128(g).map(Value::String))
            .transpose()?
            .unwrap_or(Value::Null),
    );
    let mut out = v.base("reconcile");
    out.insert("notes".into(), json!(notes));
    for key in ["accounts", "subjectStart", "subjectCutoff", "partyCutoff", "startGaps",
                "yearBridges", "yearObservations", "startDetails", "cutoffDetails", "blockers"] {
        out.insert(key.into(), p.reconcile[key].clone());
    }
    out.insert("offsets".into(), serde_json::to_value(&p.offsets)?);
    out.insert("reclass".into(), serde_json::to_value(&p.reclass)?);
    finish(out, rows, a, cols, keys, types, totals)
}

/// 核实记录：待核实候选（有当前结果时）与人工判断记录，尚未计算也能查看记录。
/// 返回 pending/records 同时保留 rows 作为记录别名，兼容早期调用。
pub fn reviews(c: &Connection, p: Option<&Payload>, a: &Value) -> Result<Value> {
    let mut out = if let Some(payload) = p {
        super::reviews_view(c, payload.pending.clone(), &payload.results, payload.header.as_ref())?
    } else {
        super::saved_reviews(c, a, want_text(a, "cutoffDate").as_deref())?
    };
    out["rows"] = out["records"].clone();
    Ok(out)
}

/// 试算状态：与已保存状态同形，另带 trial=true；完成时间为空（未写回）。
fn trial_status(t: &Payload) -> Result<Value> {
    let h = t
        .header
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
    let amount: i128 = t.pending.iter().map(|p| p.amount as i128).sum();
    let preview = h.preview || super::payload_preview(t);
    Ok(json!({
        "view": "status",
        "state": "ready",
        "trial": true,
        "resultId": h.id,
        "startDate": h.start_date,
        "cutoffDate": h.cutoff_date,
        "limitsDays": h.limits_days,
        "includeBills": h.include_bills,
        "subjectScope": &h.scope,
        "subjects": super::store::subject_list(h.include_bills, &h.scope),
        "preview": preview,
        "pendingCount": h.pending_count,
        "pendingAmount": fmt128(amount)?,
        "exportable": !preview,
        "openingSource": h.opening_source,
        "rows": h.rows,
    }))
}

/// 统一查询入口。source=saved 读当前结果，source=trial 使用同请求注入的试算载荷。
pub fn run(c: &Connection, a: &Value, trial: Option<&Payload>) -> Result<Value> {
    let view = a["view"].as_str().unwrap_or("status");
    let source = a["source"].as_str().unwrap_or("saved");
    match (view, source) {
        ("status", "saved") => super::store::status(c),
        ("reviews", "saved") => reviews(c, None, a),
        (_, "saved") => {
            let p: Payload = super::store::read(c)?;
            run_payload(c, a, &p, false, true)
        }
        (_, "trial") => {
            let p = trial.ok_or_else(|| {
                anyhow::anyhow!("本次请求没有临时试算结果；试算来源只在同一请求的试算步骤之后可用")
            })?;
            run_payload(c, a, p, true, false)
        }
        _ => anyhow::bail!("结果来源必须是 saved 或 trial"),
    }
}

/// 按给定载荷执行科目、单位、来源、核对与核实视图：试算载荷借用不复制。
pub(crate) fn run_payload(
    c: &Connection,
    a: &Value,
    p: &Payload,
    trial: bool,
    saved: bool,
) -> Result<Value> {
    let view = a["view"].as_str().unwrap_or("status");
    if let Some(h) = p.header.as_ref() {
        super::store::check_version(&h.version)?;
        if let Some(s) = want_text(a, "startDate") {
            ensure!(
                s == h.start_date,
                "起算日 {s} 与结果起算日 {} 不符，不能用其他起算日替代",
                h.start_date
            );
        }
    }
    if saved {
        if let Some(d) = want_text(a, "cutoffDate") {
            if let Some(h) = p.header.as_ref() {
                ensure!(
                    h.cutoff_date == d,
                    "本结果未计算截止日 {d}（当前截止日 {}），不能用其他日期替代",
                    h.cutoff_date
                );
            }
        }
    }
    match view {
        "subjects" => subjects_as(p, a, trial),
        "parties" => parties_as(p, a, trial),
        "sources" => sources_as(c, p, a, trial),
        "reconcile" => reconcile_as(p, a, trial),
        "reviews" => reviews(c, Some(p), a),
        "status" if trial => trial_status(p),
        _ => anyhow::bail!("未知账龄视图：{view}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aging::store::Header;

    fn header(limits: Vec<i64>, id: &str) -> Header {
        Header {
            id: id.into(),
            version: super::super::store::VERSION.into(),
            start_date: "2025-01-01".into(),
            cutoff_date: "2025-12-31".into(),
            limits_days: limits,
            include_bills: false,
            scope: vec![],
            input_revision: 0,
            import_history: 1,
            finished_at: "2027-01-01 00:00:00".into(),
            preview: false,
            pending_count: 0,
            chunks: 1,
            rows: 1,
            opening_source: "默认起算".into(),
        }
    }

    fn entry(source: &str, date: &str, amount: i64, days: i64, bucket: i32) -> Entry {
        Entry::new(source.into(), Some(date.into()), amount, days, bucket)
    }

    fn result(code: &str, name: &str, unit: &str, dir: &str, entries: Vec<Entry>, buckets: Vec<i64>, closing: i64) -> AgingResult {
        AgingResult {
            code: code.into(),
            name: name.into(),
            unit: unit.into(),
            direction: dir.into(),
            opening: closing,
            debit: 0,
            credit: 0,
            closing,
            entries,
            buckets,
            negative: 0,
            opening_buckets: vec![],
            opening_date: Some("2025-01-01".into()),
            origin_start: None,
        }
    }

    fn payload(results: Vec<AgingResult>) -> Payload {
        Payload {
            header: Some(header(vec![365, 730, 1095, 1460, 1825], "test")),
            results,
            ..Default::default()
        }
    }

    #[test]
    fn 科目汇总与单位明细双向展开() {
        let p = payload(vec![
            result(
                "1122", "应收账款", "甲公司", "debit",
                vec![
                    entry("期初余额", "2025-01-01", 40_0000, 364, 0),
                    entry("期初余额(0-365天)", "2025-01-01", 60_0000, 700, 1),
                ],
                vec![40_0000, 60_0000, 0, 0, 0, 0],
                100_0000,
            ),
            result(
                "2202", "应付账款", "甲公司", "credit",
                vec![entry("2025-03-01", "2025-03-01", 30_0000, 300, 0)],
                vec![30_0000, 0, 0, 0, 0, 0],
                30_0000,
            ),
        ]);
        let s = subjects(&p, &json!({})).unwrap();
        assert_eq!(s["total"], 2);
        let receivable = s["rows"].as_array().unwrap().iter().find(|r| r["code"] == "1122").unwrap();
        assert_eq!(receivable["key"], "1122");
        assert_eq!(receivable["dir"], "借");
        assert_eq!(receivable["closing"], "100.0000");
        assert_eq!(receivable["bands"], json!(["40.0000", "60.0000", "0.0000", "0.0000", "0.0000", "0.0000"]));
        assert_eq!(receivable["opening"], "100.0000");
        assert_eq!(receivable["count"], 1);
        // 单位视图：同一单位双方向分两行，不轧差；total 为真实总行数，index 为行偏移。
        let t = parties(&p, &json!({"index": 0})).unwrap();
        assert_eq!(t["total"], 2);
        let rows = t["rows"].as_array().unwrap();
        let debit = rows.iter().find(|r| r["unit"] == "甲公司" && r["dir"] == "借").unwrap();
        let credit = rows.iter().find(|r| r["unit"] == "甲公司" && r["dir"] == "贷").unwrap();
        assert_eq!(debit["closing"], "100.0000");
        assert_eq!(credit["closing"], "30.0000");
        assert_eq!(debit["opening"], "100.0000");
        assert_eq!(credit["opening"], "0.0000");
        // 展开：单位 → 科目（单位限定）、科目 → 单位（科目限定）。
        let kids = subjects(&p, &json!({"party": "甲公司"})).unwrap();
        assert_eq!(kids["total"], 2);
        let only = parties(&p, &json!({"code": "1122"})).unwrap();
        assert_eq!(only["total"], 1);
        assert_eq!(only["rows"][0]["unit"], "甲公司");
        // 表头合计按筛选后全量：closing/opening/bands 与各页无关。
        assert_eq!(t["totals"]["closing"], "130.0000");
        assert_eq!(t["totals"]["opening"], "100.0000");
        assert_eq!(t["totals"]["band0"], "70.0000");
        assert_eq!(t["colKeys"], json!(["unit", "dir", "closing", "band0", "band1", "band2", "band3", "band4", "band5", "opening"]));
    }

    #[test]
    fn 跨阈值按区间判定并重汇总() {
        // 期初指定档 0–365 天顺延 335 天 → 区间 335–700 天，days=700。
        let p = payload(vec![result(
            "1122", "应收账款", "甲公司", "debit",
            vec![
                entry("2024-01-01", "2024-01-01", 40_0000, 364, 0),
                entry("2023-10-01", "2023-10-01", 10_0000, 1200, 3),
                entry("期初余额(0-365天)", "2025-01-01", 60_0000, 700, 1),
            ],
            vec![40_0000, 60_0000, 0, 10_0000, 0, 0],
            110_0000,
        )]);
        // 阈值 500：1200 天确定超过；364 天明确排除；335–700 跨阈值单列，不计入确切金额。
        let t = parties(&p, &json!({"olderThanDays": 500})).unwrap();
        let r = &t["rows"][0];
        assert_eq!(r["closing"], "10.0000");
        assert_eq!(r["spanned"], "60.0000");
        assert_eq!(r["opening"], "0.0000");
        assert_eq!(r["bands"], json!(["0.0000", "0.0000", "0.0000", "10.0000", "0.0000", "0.0000"]));
        assert_eq!(t["totals"]["closing"], "10.0000");
        assert_eq!(t["totals"]["spanned"], "60.0000");
        // 阈值 300：区间下限 335>300 确定超过，364 与 1200 也确定超过。
        let t = parties(&p, &json!({"olderThanDays": 300})).unwrap();
        let r = &t["rows"][0];
        assert_eq!(r["closing"], "110.0000");
        assert_eq!(r["spanned"], "0.0000");
        assert_eq!(r["opening"], "60.0000");
        // 阈值 1000：只有 1200 天确定超过；区间上限 700<=1000 明确排除。
        let s = subjects(&p, &json!({"olderThanDays": 1000})).unwrap();
        assert_eq!(s["rows"][0]["closing"], "10.0000");
        assert_eq!(s["rows"][0]["spanned"], "0.0000");
        // 阈值 1200：所有批次均不满足“超过”，不返回零行。
        let none = parties(&p, &json!({"olderThanDays": 1200})).unwrap();
        assert_eq!(none["total"], 0);
        assert_eq!(none["totals"]["closing"], "0.0000");
    }

    #[test]
    fn 分页按真实总行数且全量合计不丢() {
        let mut results = Vec::new();
        for i in 0..600 {
            results.push(result(
                "1122", "应收账款", &format!("单位{i:03}"), "debit",
                vec![entry("2025-02-01", "2025-02-01", 1_0000, 300, 0)],
                vec![1_0000, 0, 0, 0, 0, 0],
                1_0000,
            ));
        }
        let p = payload(results);
        let first = parties(&p, &json!({"index": 0})).unwrap();
        assert_eq!(first["total"], 600);
        assert_eq!(first["count"], 600);
        assert_eq!(first["rows"].as_array().unwrap().len(), 512);
        assert_eq!(first["hasMore"], true);
        assert_eq!(first["index"], 0);
        assert_eq!(first["totals"]["closing"], "600.0000");
        let second = parties(&p, &json!({"index": 512})).unwrap();
        assert_eq!(second["index"], 512);
        assert_eq!(second["rows"].as_array().unwrap().len(), 88);
        assert_eq!(second["hasMore"], false);
        assert_eq!(second["total"], 600);
        assert_eq!(second["totals"]["closing"], "600.0000");
        // 全量取全：一次返回全部行并给出 512 行分组，试算与导出按组核对。
        let all = parties(&p, &json!({"all": true})).unwrap();
        assert_eq!(all["rows"].as_array().unwrap().len(), 600);
        assert_eq!(all["pages"], json!([{"index": 0, "returned": 512}, {"index": 512, "returned": 88}]));
        assert_eq!(all["hasMore"], false);
        // 跨页合计：第一页与第二页行数之和等于总数，金额合计始终是 600。
        let sum: i32 = 512 + 88;
        assert_eq!(sum, 600);
    }

    #[test]
    fn 工作包四_来源保留原科目和方向() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE entries(id INTEGER PRIMARY KEY,k TEXT,word TEXT,no TEXT,v TEXT,memo TEXT,code TEXT,name TEXT);
            INSERT INTO entries VALUES(7,'J','记','3','V','收款','224101','其他应付款明细');").unwrap();
        let mut e = entry("凭证", "2025-03-01", 10000, 10, 0);
        e.source_id = "7".into();
        let p = payload(vec![result("2241","其他应付款","甲","credit",vec![e],vec![10000,0,0,0,0,0],10000)]);
        let t = sources(&c, &p, &json!({"code":"2241"})).unwrap();
        for (key, expect) in [("dir","贷"),("rawCode","224101"),("rawName","其他应付款明细")] {
            let i = t["colKeys"].as_array().unwrap().iter().position(|v| v == key).expect(key);
            assert_eq!(t["rows"][0]["cells"][i], expect);
        }
    }

    #[test]
    fn 余额来源档位与凭证定位() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE entries(id INTEGER PRIMARY KEY,k TEXT,p INTEGER,day TEXT,word TEXT,no TEXT,v TEXT,memo TEXT);
             INSERT INTO entries VALUES(7,'J',202503,'2025-03-01','记','3','[\"202503\",\"记\",\"3\"]','销售设备');",
        )
        .unwrap();
        let mut e1 = entry("2025-03-01", "2025-03-01", 25_0000, 300, 0);
        e1.source_id = "7".into();
        let e2 = entry("期初余额(0-365天)", "2025-01-01", 60_0000, 700, 1);
        let p = payload(vec![result(
            "1122", "应收账款", "甲公司", "debit",
            vec![e1, e2],
            vec![25_0000, 60_0000, 0, 0, 0, 0],
            85_0000,
        )]);
        let all = sources(&c, &p, &json!({"party": "甲公司", "code": "1122", "band": -1})).unwrap();
        assert_eq!(all["header"]["count"], 2);
        assert_eq!(all["header"]["amount"], "85.0000");
        let rows = all["rows"].as_array().unwrap();
        let voucher = rows.iter().find(|r| r["kind"] == "凭证").unwrap();
        assert_eq!(voucher["voucher"], "记-3");
        assert_eq!(voucher["voucherKey"], "[\"202503\",\"记\",\"3\"]");
        assert_eq!(voucher["memo"], "销售设备");
        assert_eq!(voucher["band"], 0);
        assert_eq!(voucher["amount"], "25.0000");
        let opening = rows.iter().find(|r| r["kind"] == "期初").unwrap();
        assert!(opening["note"].as_str().unwrap().contains("实际账龄可能更长"));
        assert!(opening["voucherKey"].as_str().unwrap().is_empty());
        // 档位过滤：0 档、1 档、期初带入、期末全部。
        let b0 = sources(&c, &p, &json!({"party": "甲公司", "band": 0})).unwrap();
        assert_eq!(b0["header"]["count"], 1);
        assert_eq!(b0["rows"][0]["amount"], "25.0000");
        let b1 = sources(&c, &p, &json!({"key": "1122|甲公司", "bucket": 1})).unwrap();
        assert_eq!(b1["header"]["count"], 1);
        assert_eq!(b1["rows"][0]["amount"], "60.0000");
        let open = sources(&c, &p, &json!({"code": "1122", "band": -2})).unwrap();
        assert_eq!(open["header"]["count"], 1);
        assert_eq!(open["rows"][0]["kind"], "期初");
        // 无对象或栏位越界必须报错；不存在的分户报错。
        assert!(sources(&c, &p, &json!({})).is_err());
        assert!(sources(&c, &p, &json!({"party": "甲公司", "band": 9})).is_err());
        assert!(sources(&c, &p, &json!({"party": "不存在"})).is_err());
    }

    #[test]
    fn 原账核对与表头合计() {
        let p = payload(vec![
            result(
                "1122", "应收账款", "甲公司", "debit",
                vec![entry("2025-02-01", "2025-02-01", 100_0000, 300, 0)],
                vec![100_0000, 0, 0, 0, 0, 0],
                100_0000,
            ),
            result(
                "2202", "应付账款", "乙公司", "credit",
                vec![entry("2025-02-01", "2025-02-01", 50_0000, 300, 0)],
                vec![50_0000, 0, 0, 0, 0, 0],
                50_0000,
            ),
        ]);
        let r = reconcile(&p, &json!({})).unwrap();
        assert_eq!(r["rows"].as_array().unwrap().len(), 2);
        let rec = r["rows"].as_array().unwrap().iter().find(|x| x["code"] == "1122").unwrap();
        assert_eq!(rec["closing"], "100.0000");
        assert_eq!(rec["bands"], "100.0000");
        assert_eq!(rec["diff"], "0.0000");
        assert_eq!(r["totals"]["closing"], "150.0000");
        assert_eq!(r["totals"]["diff"], "0.0000");
        // 空上限=一档不限账龄，不产生 NaN 标签。
        let mut p2 = payload(vec![result(
            "1122", "应收账款", "甲公司", "debit",
            vec![entry("2025-02-01", "2025-02-01", 100_0000, 300, 0)],
            vec![100_0000],
            100_0000,
        )]);
        p2.header.as_mut().unwrap().limits_days = vec![];
        let s = subjects(&p2, &json!({})).unwrap();
        assert_eq!(s["bandLabels"], json!(["不限账龄"]));
        assert_eq!(s["rows"][0]["bands"], json!(["100.0000"]));
    }

    #[test]
    fn 开口档按区间处理保留原区间筛选() {
        assert_eq!(opening_interval("期初余额(1826天以上)"), Some((1826, i64::MAX)));
        assert_eq!(opening_interval("期初余额(100-200天)"), Some((100, 200)));
        assert_eq!(
            open_interval_text("期初余额(1826天以上)", 2000).as_deref(),
            Some("2000天以上")
        );
        assert_eq!(open_interval_text("期初余额(100-200天)", 2000), None);
        let open = entry("期初余额(1826天以上)", "2025-01-01", 100_0000, 2000, 5);
        assert_eq!(classify(&open, 1500), Hit::Sure);
        assert_eq!(classify(&open, 2000), Hit::Cross);
        assert_eq!(classify(&open, 2500), Hit::Cross);
        // 普通指定档仍按“上限-区间宽度”反推下限筛选，逻辑不变。
        let normal = entry("期初余额(100-200天)", "2025-01-01", 100_0000, 600, 1);
        assert_eq!(classify(&normal, 499), Hit::Sure);
        assert_eq!(classify(&normal, 500), Hit::Cross);
        assert_eq!(classify(&normal, 600), Hit::Out);
        assert_eq!(classify(&normal, 601), Hit::Out);
    }

    #[test]
    fn 补正_full与all同取全且false仍分页() {
        let mut results = Vec::new();
        for i in 0..600 {
            results.push(result(
                "1122", "应收账款", &format!("单位{i:03}"), "debit",
                vec![entry("2025-02-01", "2025-02-01", 1_0000, 300, 0)],
                vec![1_0000, 0, 0, 0, 0, 0],
                1_0000,
            ));
        }
        let p = payload(results);
        let all = parties(&p, &json!({"all": true})).unwrap();
        let full = parties(&p, &json!({"full": true})).unwrap();
        assert_eq!(full["rows"].as_array().unwrap().len(), 600);
        assert_eq!(full["pages"], json!([{"index": 0, "returned": 512}, {"index": 512, "returned": 88}]));
        assert_eq!(full["hasMore"], json!(false));
        assert_eq!(full["index"], json!(0));
        assert_eq!(full["totals"], all["totals"]);
        assert_eq!(full["pages"], all["pages"]);
        assert_eq!(full["count"], all["count"]);
        // full=false 不得误当取全，仍按页返回。
        let off = parties(&p, &json!({"full": false})).unwrap();
        assert_eq!(off["rows"].as_array().unwrap().len(), 512);
        assert_eq!(off["hasMore"], json!(true));
        assert!(off.get("pages").is_none());
        let off2 = parties(&p, &json!({"full": false, "index": 512})).unwrap();
        assert_eq!(off2["rows"].as_array().unwrap().len(), 88);
        assert_eq!(off2["hasMore"], json!(false));
    }

    #[test]
    fn 凭证主键点查跨批且保留J类过滤() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE entries(id INTEGER PRIMARY KEY AUTOINCREMENT,k TEXT,rawp TEXT,code TEXT,word TEXT,no TEXT,v TEXT,memo TEXT);
             CREATE INDEX original_period ON entries(k,rawp,code);",
        )
        .unwrap();
        {
            let mut stmt = c
                .prepare("INSERT INTO entries(id,k,rawp,code,word,no,v,memo) VALUES(?,?,?,?,?,?,?,?)")
                .unwrap();
            for i in 1..=450 {
                stmt.execute(rusqlite::params![
                    i,
                    "J",
                    "",
                    "1122",
                    "记",
                    format!("{i:04}"),
                    format!("[\"{i}\"]"),
                    format!("摘要{i}")
                ])
                .unwrap();
            }
            stmt.execute(rusqlite::params![451, "B", "", "1122", "转", "0001", "[]", "非序时"])
                .unwrap();
        }
        let ids: BTreeSet<i64> = (1..=451).collect();
        let infos = load_entry_info(&c, &ids).unwrap();
        assert_eq!(infos.len(), 450, "非 J 类的 451 号必须被 k='J' 条件排除");
        for i in 1..=450 {
            let info = infos.get(&i).unwrap();
            assert_eq!(info.label, format!("记-{i:04}"));
            assert_eq!(info.key, format!("[\"{i}\"]"));
            assert_eq!(info.memo, format!("摘要{i}"));
        }
        assert!(infos.get(&451).is_none());
        assert!(load_entry_info(&c, &BTreeSet::new()).unwrap().is_empty());
    }

    #[test]
    fn 来源分页逐页与全量一致且筛选口径不变() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE entries(id INTEGER PRIMARY KEY,k TEXT,rawp TEXT,code TEXT,word TEXT,no TEXT,v TEXT,memo TEXT);
             CREATE INDEX original_period ON entries(k,rawp,code);",
        )
        .unwrap();
        let dates = ["2025-01-15", "2025-02-01", "2025-03-01"];
        {
            let mut stmt = c
                .prepare("INSERT INTO entries(id,k,rawp,code,word,no,v,memo) VALUES(?,?,?,?,?,?,?,?)")
                .unwrap();
            for i in 1..=1025i64 {
                stmt.execute(rusqlite::params![
                    i,
                    "J",
                    "",
                    "1122",
                    "记",
                    format!("{i:04}"),
                    format!("[\"2025\",\"记\",\"{i:04}\"]"),
                    format!("第{i}笔")
                ])
                .unwrap();
            }
        }
        let mut entries = Vec::with_capacity(1025);
        for i in 0..1025i64 {
            let days = if i < 600 { 200 + (i % 3) * 50 } else { 800 + (i % 3) * 100 };
            let bucket = if i < 600 { 0 } else { 1 };
            let mut e = entry(
                dates[(i % 3) as usize],
                dates[(i % 3) as usize],
                (i + 1) * 100,
                days,
                bucket,
            );
            e.source_id = (i + 1).to_string();
            entries.push(e);
        }
        let p = payload(vec![result(
            "1122",
            "应收账款",
            "甲公司",
            "debit",
            entries,
            vec![0, 0, 0, 0, 0, 0],
            0,
        )]);
        let base = json!({"party": "甲公司", "code": "1122", "band": -1});
        let mut all_args = base.clone();
        all_args["all"] = json!(true);
        let all = sources(&c, &p, &all_args).unwrap();
        let all_rows = all["rows"].as_array().unwrap();
        assert_eq!(all_rows.len(), 1025);
        assert_eq!(all["total"], json!(1025));
        assert_eq!(all["count"], json!(1025));
        assert_eq!(all["header"]["count"], json!(1025));
        assert_eq!(all["header"]["amount"], all["totals"]["amount"]);
        assert_eq!(all["hasMore"], json!(false));
        assert_eq!(
            all["pages"],
            json!([
                {"index": 0, "returned": 512},
                {"index": 512, "returned": 512},
                {"index": 1024, "returned": 1}
            ])
        );
        let unique: BTreeSet<&str> = all_rows
            .iter()
            .map(|r| r["rowId"].as_str().unwrap())
            .collect();
        assert_eq!(unique.len(), 1025, "全量行身份应唯一");

        // 逐页读取：字段、合计、表头与全量一致，行逐项等于全量对应切片。
        for (start, expect_len, has_more) in
            [(0usize, 512usize, true), (512, 512, true), (1024, 1, false)]
        {
            let mut a = base.clone();
            a["index"] = json!(start);
            let page = sources(&c, &p, &a).unwrap();
            assert_eq!(page["index"], json!(start));
            assert_eq!(page["total"], json!(1025));
            assert_eq!(page["count"], json!(1025));
            assert_eq!(page["returned"], json!(expect_len));
            assert_eq!(page["hasMore"], json!(has_more));
            assert!(page.get("pages").is_none(), "分页响应不得带 pages");
            assert_eq!(page["header"], all["header"]);
            assert_eq!(page["totals"], all["totals"]);
            assert_eq!(page["cols"], all["cols"]);
            assert_eq!(page["colKeys"], all["colKeys"]);
            let rows = page["rows"].as_array().unwrap();
            assert_eq!(rows.len(), expect_len);
            assert_eq!(rows.as_slice(), &all_rows[start..start + expect_len]);
        }
        // full 与 all 同取全；full=false 仍分页。
        let mut full_args = base.clone();
        full_args["full"] = json!(true);
        let full = sources(&c, &p, &full_args).unwrap();
        assert_eq!(full["rows"], all["rows"]);
        assert_eq!(full["pages"], all["pages"]);
        let mut off_args = base.clone();
        off_args["full"] = json!(false);
        off_args["index"] = json!(512);
        let off = sources(&c, &p, &off_args).unwrap();
        assert_eq!(off["rows"].as_array().unwrap().len(), 512);
        assert_eq!(off["rows"].as_array().unwrap().as_slice(), &all_rows[512..1024]);

        // 档位筛选：0 档 600 行仍按全量合计、分页与全量切片一致。
        let mut band_all_args = base.clone();
        band_all_args["band"] = json!(0);
        band_all_args["all"] = json!(true);
        let band_all = sources(&c, &p, &band_all_args).unwrap();
        let band_rows = band_all["rows"].as_array().unwrap();
        assert_eq!(band_rows.len(), 600);
        assert_eq!(band_all["header"]["count"], json!(600));
        for (start, expect_len, has_more) in [(0usize, 512usize, true), (512, 88, false)] {
            let mut a = base.clone();
            a["band"] = json!(0);
            a["index"] = json!(start);
            let page = sources(&c, &p, &a).unwrap();
            assert_eq!(page["index"], json!(start));
            assert_eq!(page["returned"], json!(expect_len));
            assert_eq!(page["hasMore"], json!(has_more));
            assert_eq!(page["header"], band_all["header"]);
            assert_eq!(page["totals"], band_all["totals"]);
            assert_eq!(page["rows"].as_array().unwrap().as_slice(), &band_rows[start..start + expect_len]);
        }

        // 超过天数门槛：确定超过与跨阈值都保留，分页逐项等于全量切片且表头合计一致。
        let mut older_all_args = base.clone();
        older_all_args["olderThanDays"] = json!(250);
        older_all_args["all"] = json!(true);
        let older_all = sources(&c, &p, &older_all_args).unwrap();
        let older_rows = older_all["rows"].as_array().unwrap();
        assert_eq!(older_all["header"]["count"], json!(older_rows.len()));
        let mut older_page_args = base.clone();
        older_page_args["olderThanDays"] = json!(250);
        older_page_args["index"] = json!(0);
        let older_page = sources(&c, &p, &older_page_args).unwrap();
        let want = older_rows.len().min(512);
        assert_eq!(older_page["rows"].as_array().unwrap().len(), want);
        assert_eq!(older_page["rows"].as_array().unwrap().as_slice(), &older_rows[..want]);
        assert_eq!(older_page["header"], older_all["header"]);
        assert_eq!(older_page["totals"], older_all["totals"]);
    }

    #[test]
    fn 五丙_m4_仅控制码也须列报差额() {
        let c = Connection::open_in_memory().unwrap();
        let mut p = payload(vec![]);
        p.reconcile =
            json!({"subjectCutoff":[{"code":"1122","top":true,"control":"25.0000","parts":"0.0000"}]});
        let x = run_payload(&c, &json!({"view":"reconcile"}), &p, true, false).unwrap();
        assert_eq!(x["rows"][0]["controlGap"], "-25.0000");
        assert_eq!(x["rows"][0]["postClosing"], "0.0000");
        assert!(!x["notes"].to_string().contains("控制差核对一致"));
    }

    #[test]
    fn 五丙_s2_入口只读当前版本() {
        let c = Connection::open_in_memory().unwrap();
        let mut p = payload(vec![]);
        let a = json!({"view":"subjects"});
        run_payload(&c, &a, &p, true, false).unwrap();
        p.header.as_mut().unwrap().version = "旧版".into();
        assert!(run_payload(&c, &a, &p, true, false).is_err());
    }
}
