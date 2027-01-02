// 账龄输入：设置（起止日、分档、票据开关、科目范围）、期初分配、人工核实判断。
// 人工输入独立于计算结果单独保存；导入原账清空结果但不抹掉人工依据。
// 全部存放在账套内按需建立的 aging_input 表（未使用账龄时不建表、不写 config），
// 行内另存适用条件与原始证据（起算日、档位定义、分户身份、指纹），使用前逐项核对。

use super::classify::ScopeItem;
use anyhow::{ensure, Result};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::hash::{Hash, Hasher};

pub const TABLE: &str = "aging_input";
const SETTINGS_KIND: &str = "settings";
const ALLOC_KIND: &str = "allocation";
const REVIEW_KIND: &str = "review";
const REVISION_KIND: &str = "revision";

/// 计算设置。日期用 YYYY-MM-DD；limitsDays 为各档上限（末档自动不封顶）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(rename = "startDate")]
    pub start_date: String,
    #[serde(rename = "cutoffDate")]
    pub cutoff_date: String,
    #[serde(rename = "limitsDays")]
    pub limits_days: Vec<i64>,
    #[serde(rename = "includeBills", default)]
    pub include_bills: bool,
    #[serde(rename = "subjectScope", default)]
    pub subject_scope: Vec<ScopeItem>,
    /// 起算日 / 截止日是否由用户明确手选。未手选的日期不固化，随后续导入范围自动伸缩。
    #[serde(rename = "startPinned", default)]
    pub start_pinned: bool,
    #[serde(rename = "cutoffPinned", default)]
    pub cutoff_pinned: bool,
}

/// 期初分配（手工单行选档或导入整表），按科目+单位+方向对应到起算日。
/// 适用条件（起算日、档位定义、原始分户身份、指纹）存于 aging_input.meta，见 AllocationMeta。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allocation {
    pub code: String,
    pub unit: String,
    pub direction: String, // debit | credit
    pub buckets: Vec<i64>, // 各档金额（借方口径正数，万分之一元）
    pub source: String,    // 手工 | 导入
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub sheet: String,
    #[serde(default)]
    pub row: i64,
    /// 显式确认的客商编码/原辅助身份；有控制数缺分户的整表分解行必须填写。
    #[serde(default)]
    pub party_key: String,
    /// 用户对期初分解身份的明确确认（保存时对新增分户必须为 true）。
    #[serde(default)]
    pub confirmed: bool,
}

/// 期初分配的适用条件与证据（表内 meta，不进入公开 Allocation 结构体）。
/// 相同金额换起算日或档位定义重新保存会登记新条件；跨档跨日不得照搬。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllocationMeta {
    #[serde(rename = "startDate", default)]
    pub start_date: String,
    #[serde(default)]
    pub limits: Vec<i64>,
    #[serde(default)]
    pub party: String,       // 原始分户身份（保存时的单位原文）
    #[serde(default)]
    pub fingerprint: String, // 内容指纹（核对防窜改）
}

/// 人工核实判断记录。每次保存都保留原记录并追加，可查改，不据此还原旧结果；
/// 同一事项编号仅最新一条有效（effective_reviews），退回待核实即撤销原决定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub id: String,    // 事项编号（候选编号或转户事项编号）
    pub kind: String,  // 转户确认 | 转户排除 | 档位调整
    #[serde(rename = "sourceRow", alias = "source_row")]
    pub source_row: i64, // 转出行 entries.id
    #[serde(rename = "targetRow", alias = "target_row")]
    pub target_row: i64, // 转入行 entries.id
    #[serde(default, deserialize_with = "deserialize_amount")]
    pub amount: i64,      // 万分之一元（对外接受元的十进制字符串或整数）
    pub basis: String,    // 依据
    pub decision: String, // 承接原款 | 按新款计龄 | 排除 | 退回待核实
    #[serde(default)]
    pub batch: String, // 指定原批次（可选）
    /// 冲回原事项编号（承接原款并撤回既有转移时填写，须与原事项方向、分户、金额、时间匹配）。
    #[serde(rename = "reversal", alias = "冲回原事项编号", default)]
    pub reversal: String,
    /// 顺序依据（人工明确确认同日多凭证先后时填写；此字段为空即未确认顺序，不按依据文本猜测）。
    #[serde(rename = "orderBasis", alias = "order_basis", alias = "顺序依据", default)]
    pub order_basis: String,
    /// 原款方向（借方/贷方；可选，用于双方借贷均有额度时明确承接方向）。
    #[serde(rename = "originDirection", alias = "origin_direction", alias = "原款方向", default)]
    pub origin_direction: String,
    #[serde(default)]
    pub time: String, // 保存时间
    #[serde(default)]
    pub prior: String, // 更改前的判断摘要（改判留痕）
    /// 多行候选退回待核实时保留的全部原账行（不默认取前两行；重算按整组恢复待核实）。
    #[serde(rename = "pendingRows", default, skip_serializing_if = "Vec::is_empty")]
    pub pending_rows: Vec<i64>,
}

/// 金额字段：接受整数（万分之一元）或元的十进制字符串。
fn deserialize_amount<'de, D>(d: D) -> std::result::Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Value::deserialize(d)?;
    match v {
        Value::Number(n) => Ok(n.as_i64().unwrap_or(0)),
        Value::String(s) if s.trim().is_empty() => Ok(0),
        Value::String(s) => super::money::parse(&s).map_err(serde::de::Error::custom),
        Value::Null => Ok(0),
        other => Err(serde::de::Error::custom(format!("金额无法识别：{other}"))),
    }
}

/// 核实判断的原始证据（表内 meta）。重新导入后按双方凭证、日期、方向、金额
/// 与原始客商逐项核对唯一才可继承，不单凭两个行号承接。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewEvidence {
    #[serde(rename = "srcVoucher", default)]
    pub src_voucher: String,
    #[serde(rename = "srcVoucherKey", default)]
    pub src_voucher_key: String,
    #[serde(rename = "srcDate", default)]
    pub src_date: String,
    #[serde(rename = "srcDir", default)]
    pub src_dir: String,
    #[serde(rename = "srcAmount", default)]
    pub src_amount: i64,
    #[serde(rename = "srcParty", default)]
    pub src_party: String,
    #[serde(rename = "srcCode", default)]
    pub src_code: String,
    #[serde(rename = "dstVoucher", default)]
    pub dst_voucher: String,
    #[serde(rename = "dstVoucherKey", default)]
    pub dst_voucher_key: String,
    #[serde(rename = "dstDate", default)]
    pub dst_date: String,
    #[serde(rename = "dstDir", default)]
    pub dst_dir: String,
    #[serde(rename = "dstAmount", default)]
    pub dst_amount: i64,
    #[serde(rename = "dstParty", default)]
    pub dst_party: String,
    #[serde(rename = "dstCode", default)]
    pub dst_code: String,
    /// 原始可承接份额（万分之一元）。首次核实时的原始额度，后续改判仍按此额度核对。
    #[serde(rename = "share", default)]
    pub share: i64,
}

impl ReviewEvidence {
    pub fn has_any(&self) -> bool {
        !(self.src_voucher.is_empty()
            && self.src_voucher_key.is_empty()
            && self.src_date.is_empty()
            && self.src_dir.is_empty()
            && self.src_amount == 0
            && self.src_party.is_empty()
            && self.src_code.is_empty()
            && self.dst_voucher.is_empty()
            && self.dst_voucher_key.is_empty()
            && self.dst_date.is_empty()
            && self.dst_dir.is_empty()
            && self.dst_amount == 0
            && self.dst_party.is_empty()
            && self.dst_code.is_empty())
    }
}

fn now_text() -> String {
    rusqlite::Connection::open_in_memory()
        .and_then(|c| c.query_row("SELECT datetime('now','localtime')", [], |r| r.get::<_, String>(0)))
        .unwrap_or_default()
}

/// 日期完整校验：必须是 YYYY-MM-DD 的真实日历日，不接受半截或越界日期。
pub fn valid_date(text: &str) -> Result<chrono::NaiveDate> {
    ensure!(
        text.len() == 10
            && text.as_bytes()[4] == b'-'
            && text.as_bytes()[7] == b'-'
            && text
                .bytes()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit()),
        "日期 {text} 应为 YYYY-MM-DD"
    );
    chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map_err(|e| anyhow::anyhow!("日期 {text} 无效：{e}"))
}

fn fingerprint(parts: &[&str]) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in parts {
        p.len().hash(&mut h);
        p.hash(&mut h);
    }
    format!("{:016x}", h.finish())
}

fn has_table(c: &Connection) -> Result<bool> {
    Ok(c
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [TABLE],
            |r| r.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// 按需建表：只在首次保存账龄输入时调用，未使用账龄的账套不建表。
fn ensure_table(c: &Connection) -> Result<()> {
    c.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS {TABLE}(
            kind TEXT NOT NULL,
            seq INTEGER NOT NULL,
            value TEXT NOT NULL,
            meta TEXT NOT NULL DEFAULT '',
            PRIMARY KEY(kind,seq)
        );"
    ))?;
    Ok(())
}

/// (seq, value, meta) 列表，按 seq 升序。
fn rows(c: &Connection, kind: &str) -> Result<Vec<(i64, String, String)>> {
    if !has_table(c)? {
        return Ok(Vec::new());
    }
    let mut stmt = c.prepare(&format!("SELECT seq,value,meta FROM {TABLE} WHERE kind=?1 ORDER BY seq"))?;
    let mut out = Vec::new();
    let mut rs = stmt.query([kind])?;
    while let Some(r) = rs.next()? {
        out.push((r.get(0)?, r.get(1)?, r.get(2)?));
    }
    Ok(out)
}

fn next_seq(c: &Connection, kind: &str) -> Result<i64> {
    Ok(rows(c, kind)?.last().map(|(s, _, _)| *s).unwrap_or(0) + 1)
}

fn write_row(c: &Connection, kind: &str, seq: i64, value: &str, meta: &str) -> Result<()> {
    c.execute(
        &format!("INSERT OR REPLACE INTO {TABLE}(kind,seq,value,meta) VALUES(?1,?2,?3,?4)"),
        rusqlite::params![kind, seq, value, meta],
    )?;
    Ok(())
}

fn read_revision(c: &Connection) -> Result<i64> {
    for (_, value, _) in rows(c, REVISION_KIND)? {
        return Ok(value.parse().unwrap_or(0));
    }
    Ok(0)
}

fn bump_revision(c: &Connection) -> Result<i64> {
    let bump = read_revision(c)? + 1;
    write_row(c, REVISION_KIND, 0, &bump.to_string(), "")?;
    Ok(bump)
}

pub fn settings(c: &Connection) -> Result<Option<Settings>> {
    for (_, value, _) in rows(c, SETTINGS_KIND)? {
        let mut s: Settings = serde_json::from_str(&value)?;
        // 未明确手选的日期不固化：读取时按当前账套可用范围取默认起止日。
        if !s.start_pinned || !s.cutoff_pinned {
            if let Ok((ds, dc)) = super::data::default_dates(c) {
                if !s.start_pinned && !ds.is_empty() {
                    s.start_date = ds;
                }
                if !s.cutoff_pinned && !dc.is_empty() {
                    s.cutoff_date = dc;
                }
            }
        }
        return Ok(Some(s));
    }
    Ok(None)
}

/// 保存设置。必须在外层事务内调用：保存成功的同时清空本账套当前账龄结果。
/// 与已存设置完全相同（编辑后取消或重复保存）时不改修订号、不清结果。
pub fn save_settings(c: &Connection, s: &Settings) -> Result<()> {
    valid_date(&s.start_date)?;
    valid_date(&s.cutoff_date)?;
    ensure!(s.start_date <= s.cutoff_date, "起算日 {} 晚于截止日 {}", s.start_date, s.cutoff_date);
    super::buckets::Buckets::from_limits(&s.limits_days)?;
    super::classify::validate_scope(&s.subject_scope)?;
    if settings(c)?.as_ref() == Some(s) {
        return Ok(()); // 相同内容重复保存：不改修订号、不清结果。
    }
    ensure_table(c)?;
    let meta = fingerprint(&[
        &s.start_date,
        &s.cutoff_date,
        &format!("{:?}", s.limits_days),
        &format!("{:?}", s.subject_scope),
    ]);
    write_row(c, SETTINGS_KIND, 0, &serde_json::to_string(s)?, &meta)?;
    bump_revision(c)?;
    super::store::clear(c)?;
    Ok(())
}

/// 原始分配（全部已保存行及其 meta，不核对适用性）。
pub fn allocations_raw(c: &Connection) -> Result<(Vec<Allocation>, Vec<AllocationMeta>)> {
    let pairs = rows(c, ALLOC_KIND)?;
    let list = pairs
        .iter()
        .map(|(_, v, _)| serde_json::from_str(v).map_err(|e| anyhow::anyhow!(e)))
        .collect::<Result<Vec<Allocation>>>()?;
    let metas = pairs
        .iter()
        .map(|(_, _, m)| {
            if m.is_empty() {
                Ok(AllocationMeta::default())
            } else {
                serde_json::from_str(m).map_err(|e| anyhow::anyhow!(e))
            }
        })
        .collect::<Result<Vec<AllocationMeta>>>()?;
    Ok((list, metas))
}

/// 当前可用的期初分配：按当前生效规则（起算日、档位定义）核对适用性，
/// 再与当前账面逐户核平；不适用或不平的行不套用，原因见 allocation_check。
#[cfg(test)]
pub fn allocations(c: &Connection) -> Result<Vec<Allocation>> {
    Ok(allocation_check(c)?.0)
}

/// (可用分配, 未套用原因列表)。原因供页面提示与导出说明。
/// 与预览、保存、计算、导出、期初视图共用 data::check_opening_lines 同一份核平校验。
pub fn allocation_check(c: &Connection) -> Result<(Vec<Allocation>, Vec<String>)> {
    let (list, metas) = allocations_raw(c)?;
    let mut notes = Vec::new();
    let Some(s) = settings(c)? else {
        // 尚无生效规则：期初分配必须带起算日与档位定义，缺规则一律不套用。
        if !list.is_empty() {
            notes.push("尚未保存计算规则（起算日与分档），期初分配暂不套用".to_owned());
        }
        return Ok((Vec::new(), notes));
    };
    let scope = s.subject_scope.clone();
    let (aliases, _) = crate::analysis::active_aliases(c)?;
    let aliases: std::collections::HashMap<_, _> = aliases.into_iter().collect();
    // 与 data::build 使用同一套归集期初（父级/末级码、反向余额、票据开关完全一致），
    // 并按 H 分户真实余额与 B 表控制数核对照。
    let state = super::data::opening_check_state(
        c,
        &s.start_date,
        s.include_bills,
        &scope,
        &aliases,
    )?;
    let band_count = s.limits_days.len() + 1;
    let mut cands: Vec<(Allocation, String, usize)> = Vec::new();
    for (mut a, m) in list.into_iter().zip(metas) {
        let fp = fingerprint(&[
            &a.code,
            &a.unit,
            &a.direction,
            &format!("{:?}", a.buckets),
            &m.start_date,
            &format!("{:?}", m.limits),
        ]);
        let label = format!("{} {}", a.code, a.unit);
        if m.start_date != s.start_date {
            notes.push(format!(
                "期初分配 {label} 属起算日 {}，当前为 {}，未套用",
                if m.start_date.is_empty() { "（未记录）" } else { &m.start_date },
                s.start_date
            ));
            continue;
        }
        if m.limits != s.limits_days {
            notes.push(format!("期初分配 {label} 的档位定义与当前规则不同，未套用"));
            continue;
        }
        if !m.fingerprint.is_empty() && m.fingerprint != fp {
            notes.push(format!("期初分配 {label} 与保存时的证据指纹不符，未套用"));
            continue;
        }
        // 分配可按归集码或原末级码填写：先按原码找分户，找不到再按归集路由找。
        let name = super::data::name_of(c, &a.code).unwrap_or_default();
        let routed = super::data::route(&a.code, &name, &scope, true)
            .map(|x| x.0.to_owned())
            .unwrap_or_else(|| a.code.clone());
        // 旧匿名名只有唯一原码可追溯时才升级；不能按金额或第一条同名记录猜测。
        if a.unit.starts_with(super::classify::NO_AUX_PREFIX)
            && !state.book.contains_key(&(routed.clone(), a.unit.clone()))
        {
            let mut matching = state.identities.iter().filter(|((cat, unit), keys)| {
                cat == &routed && keys.iter().any(|k| k.strip_prefix("无辅助原码:")
                    .is_some_and(|raw| unit == &format!("{}（{raw}）", a.unit)))
            });
            if let Some(((.., unit), _)) = matching.next() {
                if matching.next().is_none() {
                    a.unit = unit.clone();
                }
            }
        }
        let idx = cands.len();
        cands.push((a, routed, idx));
    }
    let lines: Vec<super::data::OpeningCheckLine> = cands
        .iter()
        .map(|(a, routed, _)| {
            let imported = matches!(a.source.trim(), "导入" | "期初导入")
                || !a.file.trim().is_empty()
                || !a.sheet.trim().is_empty();
            super::data::OpeningCheckLine {
                label: format!("期初分配 {} {}", a.code, a.unit),
                raw_code: a.code.clone(),
                code: routed.clone(),
                unit: a.unit.clone(),
                direction: a.direction.clone(),
                buckets: a.buckets.clone(),
                party_key: a.party_key.clone(),
                imported,
                confirmed: a.confirmed,
            }
        })
        .collect();
    let check = super::data::check_opening_lines(&state, band_count, &lines, true, false)?;
    let mut kept: Vec<Allocation> = Vec::new();
    for (i, (a, routed, _)) in cands.into_iter().enumerate() {
        if check.accepted[i] {
            if check.extra[i] {
                let sum: i128 = a.buckets.iter().map(|&v| v as i128).sum();
                let ctrl = state.controls.get(&(routed, a.direction.clone())).copied().unwrap_or(0);
                notes.push(format!(
                    "期初分解 {} {}（显式身份 {}）依据 {}/{} 第{}行，合计 {} 与余额表控制数 {} 核平已套用",
                    a.code,
                    a.unit,
                    a.party_key.trim(),
                    if a.file.is_empty() { "（未记文件）" } else { a.file.as_str() },
                    if a.sheet.is_empty() { "（未记表名）" } else { a.sheet.as_str() },
                    a.row,
                    i64::try_from(sum).map(super::money::fmt).unwrap_or_else(|_| sum.to_string()),
                    super::money::fmt(ctrl)
                ));
            }
            kept.push(a);
        } else if let Some(why) = check.reasons[i].clone() {
            notes.push(why);
        }
    }
    Ok((kept, notes))
}

fn allocation_meta_with(a: &Allocation, start: &str, limits: &[i64]) -> AllocationMeta {
    AllocationMeta {
        start_date: start.to_owned(),
        limits: limits.to_vec(),
        party: a.unit.clone(),
        fingerprint: fingerprint(&[
            &a.code,
            &a.unit,
            &a.direction,
            &format!("{:?}", a.buckets),
            start,
            &format!("{:?}", limits),
        ]),
    }
}

/// 当前设置下某条分配登记的适用条件与证据指纹。
pub fn allocation_meta(a: &Allocation, s: &Settings) -> AllocationMeta {
    allocation_meta_with(a, &s.start_date, &s.limits_days)
}

fn validate_allocations(list: &[Allocation]) -> Result<()> {
    for a in list {
        ensure!(!a.code.is_empty() && !a.unit.is_empty(), "期初分配缺少科目或单位");
        ensure!(a.direction == "debit" || a.direction == "credit", "期初分配方向有误");
        ensure!(a.buckets.iter().all(|v| *v >= 0), "期初分配各档金额不能为负");
        ensure!(a.buckets.iter().any(|v| *v > 0), "期初分配各档金额不能全为零");
    }
    Ok(())
}

#[cfg(test)]
pub fn save_allocations(c: &Connection, list: &[Allocation]) -> Result<()> {
    validate_allocations(list)?;
    let (start, limits) = match settings(c)? {
        Some(s) => (s.start_date.clone(), s.limits_days.clone()),
        None => {
            // 期初分配必须带起算日与档位定义：无生效规则时不得录入（清空不受限）。
            ensure!(
                list.is_empty(),
                "请先在计算规则中保存起算日与分档，再录入期初分配"
            );
            (String::new(), Vec::new())
        }
    };
    let pairs: Vec<(Allocation, AllocationMeta)> = list
        .iter()
        .map(|a| (a.clone(), allocation_meta_with(a, &start, &limits)))
        .collect();
    save_allocations_with_metas(c, &pairs)
}

/// 按各自登记的适用条件保存期初分配：其他条件（起算日或档位定义不同）的旧分配
/// 由调用方原样带入并保留，切回原条件时仍可复用；仅完全相同的整体内容不改修订号。
pub fn save_allocations_with_metas(
    c: &Connection,
    list: &[(Allocation, AllocationMeta)],
) -> Result<()> {
    let allocs: Vec<Allocation> = list.iter().map(|(a, _)| a.clone()).collect();
    validate_allocations(&allocs)?;
    let metas: Vec<AllocationMeta> = list.iter().map(|(_, m)| m.clone()).collect();
    let (old, old_metas) = allocations_raw(c)?;
    // 相同内容换了起算日或档位定义再保存属于登记新条件，不能因金额相同跳过。
    if old == allocs && old_metas == metas {
        return Ok(()); // 内容与条件都相同：不改修订号、不清结果。
    }
    ensure_table(c)?;
    c.execute(&format!("DELETE FROM {TABLE} WHERE kind=?1"), [ALLOC_KIND])?;
    for (i, a) in allocs.iter().enumerate() {
        let m = &metas[i];
        write_row(
            c,
            ALLOC_KIND,
            (i + 1) as i64,
            &serde_json::to_string(a)?,
            &serde_json::to_string(m)?,
        )?;
    }
    bump_revision(c)?;
    super::store::clear(c)?;
    Ok(())
}

/// 核实记录与原始证据（含历史改判，按保存顺序）。
pub fn reviews_with_evidence(c: &Connection) -> Result<Vec<(Review, ReviewEvidence)>> {
    let pairs = rows(c, REVIEW_KIND)?;
    pairs
        .iter()
        .map(|(_, v, m)| {
            let r: Review = serde_json::from_str(v).map_err(|e| anyhow::anyhow!(e))?;
            let e: ReviewEvidence = if m.is_empty() {
                ReviewEvidence::default()
            } else {
                serde_json::from_str(m).map_err(|e| anyhow::anyhow!(e))?
            };
            Ok((r, e))
        })
        .collect()
}

/// 全部核实记录（含历史改判，按保存顺序）。
pub fn reviews(c: &Connection) -> Result<Vec<Review>> {
    Ok(reviews_with_evidence(c)?.into_iter().map(|(r, _)| r).collect())
}

/// 按证据在当前账套中唯一定位原账行：凭证（唯一键 v 或“凭证字-号”标签）优先，
/// 缺凭证按日期＋方向＋金额＋原始客商核对；命中不唯一或全部落空都返回 None，
/// 由调用方转待核实。客商比对兼容归并显示名与多维度区分名。
fn locate_row(
    c: &Connection,
    units: Option<&super::data::Units>,
    voucher: &str,
    voucher_key: &str,
    date: &str,
    dir: &str,
    amount: i64,
    party: &str,
    code: &str,
) -> Result<Option<i64>> {
    // 金额/方向缺失（如早期红字证据保存为空方向 0 金额）不能仅凭凭证日期客商定位，
    // 一律不沿用，交调用方转待核实。
    if amount <= 0 {
        return Ok(None);
    }
    let mut cond = String::from("k='J'");
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if !voucher_key.trim().is_empty() {
        // 凭证唯一键 v（含期间、凭证字、号）：优先并严格匹配。
        cond.push_str(" AND v=?");
        params.push(Box::new(voucher_key.trim().to_owned()));
    } else if !voucher.trim().is_empty() {
        cond.push_str(
            " AND (v=? OR (coalesce(word,'') || CASE WHEN coalesce(word,'')<>'' AND coalesce(no,'')<>'' THEN '-' ELSE '' END || coalesce(no,''))=?)",
        );
        let v = voucher.trim().to_owned();
        params.push(Box::new(v.clone()));
        params.push(Box::new(v));
    }
    if !date.trim().is_empty() {
        cond.push_str(" AND day=?");
        params.push(Box::new(date.trim().to_owned()));
    }
    let dir_side = match dir.trim() {
        "借" | "借方" | "debit" | "dr" | "D" | "d" => 1,
        "贷" | "贷方" | "credit" | "cr" | "C" | "c" => -1,
        _ => 0,
    };
    // 红字归一化：与 flow::postings 同口径，真实借方 = 正借 + 负贷，真实贷方 = 正贷 + 负借。
    const DEBIT_EXPR: &str = "(max(coalesce(dr,0),0)+max(-coalesce(cr,0),0))";
    const CREDIT_EXPR: &str = "(max(coalesce(cr,0),0)+max(-coalesce(dr,0),0))";
    match dir_side {
        1 => {
            cond.push_str(&format!(
                " AND {DEBIT_EXPR}=? AND {CREDIT_EXPR}=0"
            ));
            params.push(Box::new(amount));
        }
        -1 => {
            cond.push_str(&format!(
                " AND {CREDIT_EXPR}=? AND {DEBIT_EXPR}=0"
            ));
            params.push(Box::new(amount));
        }
        _ => {
            cond.push_str(&format!(
                " AND ({DEBIT_EXPR}=? OR {CREDIT_EXPR}=?)"
            ));
            params.push(Box::new(amount));
            params.push(Box::new(amount));
        }
    }
    if params.is_empty() {
        return Ok(None); // 没有任何证据可定位。
    }
    let sql = format!(
        "SELECT id,coalesce(dims,''),coalesce(main,''),coalesce(party,''),p,coalesce(code,'') FROM entries WHERE {cond}"
    );
    let mut stmt = c.prepare(&sql)?;
    let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|b| b.as_ref()).collect();
    let mut found = stmt.query(refs.as_slice())?;
    let mut hit: Option<i64> = None;
    while let Some(r) = found.next()? {
        let id: i64 = r.get(0)?;
        let raw_code: String = r.get(5)?;
        let row_code = super::classify::code_text(&raw_code);
        if !code.trim().is_empty()
            && row_code != super::classify::code_text(code)
        {
            continue;
        }
        if !party.trim().is_empty() {
            let dims: String = r.get(1)?;
            let main: String = r.get(2)?;
            let raw_party: String = r.get(3)?;
            let p: i64 = r.get(4)?;
            let ok = match units {
                Some(u) => u.matches_party_code(&row_code, &dims, &raw_party, &main, p / 100, party),
                None => raw_party.trim() == party.trim() || main.trim() == party.trim(),
            };
            if !ok {
                continue;
            }
        }
        if hit.is_some() {
            return Ok(None); // 命中不唯一，不能自动沿用。
        }
        hit = Some(id);
    }
    Ok(hit)
}

/// 同批待办快照：首个核实判断清空结果后，仍保留该批原始凭证待办供连续处置。
/// 仅登记在 aging_input 的扩展行（不新建表），并记录当时的输入修订号与生效条件；
/// 重导、变账、改设置或保存分配使修订号/条件变化后不再沿用，也不按旧行号提交。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingSnapshotItem {
    pub pending: super::flow::Pending,
    pub evidence: ReviewEvidence,
    /// 多行候选（三行及以上）逐行保留的原始凭证证据，用于当前账套复核与整组展示。
    #[serde(default)]
    pub row_evidence: Vec<ReviewEvidence>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingSnapshot {
    pub settings: Option<Settings>,
    pub revision: i64,
    /// 保存快照时的导入历史编号（旧快照缺省为 0）：重导后立即失效，剩余待办不复活。
    #[serde(default)]
    pub history: i64,
    pub items: Vec<PendingSnapshotItem>,
}

const PENDING_KIND: &str = "pending";

/// 读取当前有效的同批待办快照：修订号、导入历史或生效条件（起止日、分档、票据、科目范围）不符即失效。
pub fn pending_snapshot(c: &Connection) -> Result<Option<PendingSnapshot>> {
    for (_, value, _) in rows(c, PENDING_KIND)? {
        let snap: PendingSnapshot = serde_json::from_str(&value)?;
        if snap.revision != read_revision(c)?
            || snap.history != super::history_of(c)?
            || snap.settings != settings(c)?
        {
            return Ok(None);
        }
        return Ok(Some(snap));
    }
    Ok(None)
}

/// 是否存在含该事项、仅因导入历史变化而失效的同批快照（修订号与生效条件仍一致）：
/// 重导后旧行号不得当作“已处理”或直接提交，须明确提示无法唯一核对、重新计算后核实。
pub fn snapshot_stale_by_history(c: &Connection, id: &str) -> Result<bool> {
    let revision = read_revision(c)?;
    let settings = settings(c)?;
    let history = super::history_of(c)?;
    for (_, value, _) in rows(c, PENDING_KIND)? {
        let snap: PendingSnapshot = serde_json::from_str(&value)?;
        if snap.revision == revision
            && snap.settings == settings
            && snap.history != history
            && snap.items.iter().any(|it| it.pending.id == id)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 清空同批待办快照（结果被清除/重算或导入等使旧批次不再适用）；不建表、不动人工核实记录。
pub fn clear_pending_snapshot(c: &Connection) -> Result<()> {
    if has_table(c)? {
        c.execute(&format!("DELETE FROM {TABLE} WHERE kind=?1"), [PENDING_KIND])?;
    }
    Ok(())
}

/// 保存同批待办快照（辅助数据，不递增修订号、不清结果）。
pub fn save_pending_snapshot(c: &Connection, snap: &PendingSnapshot) -> Result<()> {
    ensure_table(c)?;
    write_row(
        c,
        PENDING_KIND,
        1,
        &serde_json::to_string(snap)?,
        "",
    )?;
    Ok(())
}

fn units_for_evidence(
    c: &Connection,
    evs: &[&ReviewEvidence],
) -> Result<Option<super::data::Units>> {
    let need_units = evs.iter().any(|ev| {
        ev.has_any() && (!ev.src_party.trim().is_empty() || !ev.dst_party.trim().is_empty())
    });
    if !need_units {
        return Ok(None);
    }
    let (aliases, _) = crate::analysis::active_aliases(c)?;
    Ok(Some(super::data::Units::load(
        c,
        aliases.into_iter().collect(),
    )?))
}

/// 按原始票面证据在当前账套唯一定位双方原账行；任一落空或不唯一返回 None。
pub fn locate_evidence(c: &Connection, ev: &ReviewEvidence) -> Result<Option<(i64, i64)>> {
    if !ev.has_any() {
        return Ok(None);
    }
    let units = units_for_evidence(c, &[ev])?;
    let src = locate_row(
        c,
        units.as_ref(),
        &ev.src_voucher,
        &ev.src_voucher_key,
        &ev.src_date,
        &ev.src_dir,
        ev.src_amount,
        &ev.src_party,
        &ev.src_code,
    )?;
    let Some(src) = src else {
        return Ok(None);
    };
    let dst = locate_row(
        c,
        units.as_ref(),
        &ev.dst_voucher,
        &ev.dst_voucher_key,
        &ev.dst_date,
        &ev.dst_dir,
        ev.dst_amount,
        &ev.dst_party,
        &ev.dst_code,
    )?;
    Ok(dst.map(|d| (src, d)))
}

/// 待核实待办的原始证据与当前账套逐项复核：必须与记录的唯一行号完全一致、同源。
pub fn verify_pending_evidence(
    c: &Connection,
    p: &super::flow::Pending,
    ev: &ReviewEvidence,
) -> Result<bool> {
    if !ev.has_any() || p.rows.is_empty() || p.rows.len() > 2 {
        return Ok(false);
    }
    let units = units_for_evidence(c, &[ev])?;
    let src = locate_row(
        c,
        units.as_ref(),
        &ev.src_voucher,
        &ev.src_voucher_key,
        &ev.src_date,
        &ev.src_dir,
        ev.src_amount,
        &ev.src_party,
        &ev.src_code,
    )?;
    if src != Some(p.rows[0]) {
        return Ok(false);
    }
    if p.rows.len() > 1 {
        let dst = locate_row(
            c,
            units.as_ref(),
            &ev.dst_voucher,
            &ev.dst_voucher_key,
            &ev.dst_date,
            &ev.dst_dir,
            ev.dst_amount,
            &ev.dst_party,
            &ev.dst_code,
        )?;
        if dst != Some(p.rows[1]) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// 同批快照条目的当前账套复核：两行及以内按双方原始证据逐项定位；
/// 三行及以上逐行核对每行原始凭证证据仍唯一对应当前同一原账行，不按前两行推断。
pub fn verify_snapshot_item(
    c: &Connection,
    it: &PendingSnapshotItem,
) -> Result<bool> {
    let p = &it.pending;
    if p.rows.len() <= 2 {
        return verify_pending_evidence(c, p, &it.evidence);
    }
    if p.rows.is_empty() || it.row_evidence.len() != p.rows.len() {
        return Ok(false);
    }
    let evs: Vec<&ReviewEvidence> = it.row_evidence.iter().collect();
    let units = units_for_evidence(c, &evs)?;
    for (idx, ev) in it.row_evidence.iter().enumerate() {
        if !ev.has_any() {
            return Ok(false);
        }
        let hit = locate_row(
            c,
            units.as_ref(),
            &ev.src_voucher,
            &ev.src_voucher_key,
            &ev.src_date,
            &ev.src_dir,
            ev.src_amount,
            &ev.src_party,
            &ev.src_code,
        )?;
        if hit != Some(p.rows[idx]) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// 当期可用的核实决定（带证据核验）：同一事项仅最新一条有效；有证据的按
/// 凭证、日期、方向、金额与原始客商在当前账套重新唯一定位双方行号，定位不到
/// 或不唯一时转待核实，不按旧行号自动沿用；“退回待核实”撤销原决定。
/// 返回 (有效决定, 转待核实原因列表)。
pub fn effective_reviews_checked(c: &Connection) -> Result<(Vec<Review>, Vec<String>)> {
    let mut latest: Vec<(String, Review, ReviewEvidence)> = Vec::new();
    for (r, ev) in reviews_with_evidence(c)? {
        if let Some(slot) = latest.iter_mut().find(|(id, _, _)| *id == r.id) {
            slot.1 = r.clone();
            slot.2 = ev;
        } else {
            latest.push((r.id.clone(), r.clone(), ev));
        }
    }
    let need_units = latest.iter().any(|(_, _, ev)| {
        ev.has_any() && (!ev.src_party.trim().is_empty() || !ev.dst_party.trim().is_empty())
    });
    let units = if need_units {
        let (aliases, _) = crate::analysis::active_aliases(c)?;
        Some(super::data::Units::load(c, aliases.into_iter().collect())?)
    } else {
        None
    };
    let mut out = Vec::new();
    let mut notes = Vec::new();
    for (id, r, ev) in latest {
        if r.decision == "退回待核实" {
            continue;
        }
        if ev.has_any() {
            let src = locate_row(
                c,
                units.as_ref(),
                &ev.src_voucher,
                &ev.src_voucher_key,
                &ev.src_date,
                &ev.src_dir,
                ev.src_amount,
                &ev.src_party,
                &ev.src_code,
            )?;
            let dst = locate_row(
                c,
                units.as_ref(),
                &ev.dst_voucher,
                &ev.dst_voucher_key,
                &ev.dst_date,
                &ev.dst_dir,
                ev.dst_amount,
                &ev.dst_party,
                &ev.dst_code,
            )?;
            match (src, dst) {
                (Some(s), Some(t)) => {
                    let mut d = r;
                    d.source_row = s;
                    d.target_row = t;
                    out.push(d);
                }
                _ => notes.push(format!(
                    "核实「{id}」的原账行按凭证/日期/方向/金额/客商无法唯一定位，转待核实，不自动沿用"
                )),
            }
        } else {
            // 无原始票面证据的旧记录不能凭旧行号继续沿用，也不能把旧行号现在
            // 指向的新内容改绑成证据；一律转待核实并明确标示需重新核实。
            notes.push(format!(
                "核实「{id}」缺少原始票面证据，不能按旧行号自动沿用或改绑，需重新核实"
            ));
        }
    }
    Ok((out, notes))
}

/// 核实记录相对当前起止期间的状态：完整在期外（双方都在期前或都在期后）
/// 与一方在期外错配分开标识；未定位到双方行按需重新核实处理。
pub fn review_period_status(
    c: &Connection,
    r: &Review,
    start: &str,
    cutoff: &str,
) -> Result<&'static str> {
    let day_of = |id: i64| -> Result<Option<String>> {
        Ok(c.query_row(
            "SELECT day FROM entries WHERE k='J' AND id=?",
            [id],
            |row| row.get::<_, String>(0),
        )
        .optional()?)
    };
    let (Some(s), Some(t)) = (day_of(r.source_row)?, day_of(r.target_row)?) else {
        return Ok("需重新核实");
    };
    let inside = |d: &str| d >= start && d <= cutoff;
    if inside(&s) && inside(&t) {
        return Ok("有效");
    }
    if (s.as_str() < start && t.as_str() < start)
        || (s.as_str() > cutoff && t.as_str() > cutoff)
    {
        Ok("期外未参与")
    } else {
        Ok("需重新核实")
    }
}

/// 当期可用的核实决定。
#[cfg(test)]
pub fn effective_reviews(c: &Connection) -> Result<Vec<Review>> {
    Ok(effective_reviews_checked(c)?.0)
}

fn validate_review(r: &Review) -> Result<()> {
    ensure!(!r.id.is_empty(), "核实记录缺少事项编号");
    ensure!(
        matches!(r.decision.as_str(), "承接原款" | "按新款计龄" | "排除" | "退回待核实"),
        "核实决定必须是承接原款、按新款计龄、排除或退回待核实"
    );
    if r.decision != "退回待核实" {
        ensure!(
            r.source_row > 0 && r.target_row > 0,
            "核实「{}」缺少双方原账行，资料不足不能{}",
            r.id,
            r.decision
        );
        ensure!(r.amount > 0, "核实「{}」缺少金额，资料不足不能{}", r.id, r.decision);
        ensure!(!r.basis.trim().is_empty(), "核实「{}」缺少依据", r.id);
    }
    Ok(())
}

/// 追加一条核实判断（不带额外证据）。同一事项仅最新决定有效，同时清空当前结果；
/// 与现行决定完全相同则不重复保存、不清结果。
#[cfg(test)]
pub fn save_review(c: &Connection, r: &Review) -> Result<()> {
    save_review_with_evidence(c, r, &ReviewEvidence::default())
}

/// 追加一条核实判断并保存双方凭证、日期、方向、金额与原始客商证据。
pub fn save_review_with_evidence(c: &Connection, r: &Review, ev: &ReviewEvidence) -> Result<()> {
    validate_review(r)?;
    // 去重对照“最近一条已保存的原始记录及证据”，不能用重核定位后的有效记录：
    // 有效记录携带按票面重新定位的新行号，与旧行号占位/原记录的相同内容比较会误判为改动。
    let all = reviews_with_evidence(c)?;
    let latest_stored = all.iter().rev().find(|(x, _)| x.id == r.id);
    if let Some((last, prev_ev)) = latest_stored {
        let mut same = r.clone();
        same.prior.clear();
        same.time.clear();
        let mut cur = last.clone();
        cur.prior.clear();
        cur.time.clear();
        if cur == same && *prev_ev == *ev {
            return Ok(()); // 与最近保存的决定及证据都相同：不改修订号、不清结果。
        }
    }
    let mut row = r.clone();
    if row.time.trim().is_empty() {
        row.time = now_text();
    }
    if let Some(prior) = reviews(c)?.iter().rev().find(|x| x.id == r.id) {
        row.prior = format!("{}｜{}", prior.decision, prior.basis);
    }
    ensure_table(c)?;
    let seq = next_seq(c, REVIEW_KIND)?;
    write_row(c, REVIEW_KIND, seq, &serde_json::to_string(&row)?, &serde_json::to_string(ev)?)?;
    bump_revision(c)?;
    super::store::clear(c)?;
    Ok(())
}

/// 输入修订号：设置、期初分配或判断每次实际保存都递增，用于防止晚到任务回写。
pub fn revision(c: &Connection) -> Result<i64> {
    read_revision(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn mem() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE config(key TEXT PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE analysis_results(kind TEXT,request TEXT,until INTEGER,history INTEGER,basis TEXT,data BLOB,PRIMARY KEY(kind,request));CREATE TABLE entries(id INTEGER PRIMARY KEY,k TEXT,p INTEGER,day TEXT,word TEXT,no TEXT,v TEXT,code TEXT,name TEXT,dr INTEGER,cr INTEGER,dims TEXT,party TEXT,main TEXT);INSERT INTO entries VALUES(1,'J',202501,'2025-01-05','记','1','[\"记\",\"1\"]','1122','应收账款',0,300000,'客户:甲','甲','甲'),(2,'J',202501,'2025-01-05','记','2','[\"记\",\"2\"]','1221','其他应收款',300000,0,'客户:乙','乙','乙');")
            .unwrap();
        c
    }
    fn base() -> Settings {
        Settings {
            start_date: "2025-01-01".into(),
            cutoff_date: "2025-12-31".into(),
            limits_days: super::super::buckets::DEFAULT_LIMITS.to_vec(),
            include_bills: false,
            subject_scope: vec![],
            start_pinned: true,
            cutoff_pinned: true,
        }
    }
    fn review(id: &str, decision: &str, amount: i64) -> Review {
        Review {
            id: id.into(),
            kind: "转户确认".into(),
            source_row: 1,
            target_row: 2,
            amount,
            basis: "三方协议".into(),
            decision: decision.into(),
            batch: String::new(),
            reversal: String::new(),
            order_basis: String::new(),
            origin_direction: String::new(),
            time: String::new(),
            prior: String::new(),
            pending_rows: Vec::new(),
        }
    }
    #[test]
    fn 设置保存读取与清空结果() {
        let c = mem();
        c.execute("INSERT INTO analysis_results VALUES('账龄','k',202512,1,'b',x'00')", [])
            .unwrap();
        let s = base();
        save_settings(&c, &s).unwrap();
        assert_eq!(settings(&c).unwrap().unwrap().start_date, "2025-01-01");
        assert_eq!(revision(&c).unwrap(), 1);
        let n: i64 = c
            .query_row("SELECT count(*) FROM analysis_results WHERE kind='账龄'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        // 相同内容重复保存：修订号不变、不清结果。
        save_settings(&c, &s).unwrap();
        assert_eq!(revision(&c).unwrap(), 1);
        assert!(save_settings(&c, &Settings { start_date: "2026-01-01".into(), ..base() }).is_err());
        // 无效日历日被拒绝。
        assert!(valid_date("2025-02-30").is_err());
        assert!(valid_date("2025-1-1").is_err());
        assert!(valid_date("2025-01-01").is_ok());
    }
    #[test]
    fn 期初分配与核实记录() {
        let c = mem();
        // 无生效规则时不得录入分配。
        assert!(save_allocations(&c, &[Allocation {
            code: "1122".into(), unit: "甲".into(), direction: "debit".into(),
            buckets: vec![60_0000, 40_0000, 0, 0, 0, 0], source: "手工".into(),
            file: String::new(), sheet: String::new(), row: 0, party_key: String::new(),
            confirmed: false,
        }])
        .is_err());
        save_settings(&c, &base()).unwrap();
        let alloc = || Allocation {
            code: "1122".into(),
            unit: "甲".into(),
            direction: "debit".into(),
            buckets: vec![60_0000, 40_0000, 0, 0, 0, 0],
            source: "手工".into(),
            file: String::new(),
            sheet: String::new(),
            row: 0,
            party_key: String::new(),
            confirmed: false,
        };
        save_allocations(&c, &[alloc()]).unwrap();
        assert_eq!(revision(&c).unwrap(), 2);
        // 相同内容重复保存不改修订号。
        let rev = revision(&c).unwrap();
        save_allocations(&c, &[alloc()]).unwrap();
        assert_eq!(revision(&c).unwrap(), rev);
        save_review(&c, &review("往来:1:2:1", "承接原款", 30_0000)).unwrap();
        // 完全相同的判断重复保存：不改修订号、不追加记录。
        let rev2 = revision(&c).unwrap();
        save_review(&c, &review("往来:1:2:1", "承接原款", 30_0000)).unwrap();
        assert_eq!(revision(&c).unwrap(), rev2);
        assert_eq!(reviews(&c).unwrap().len(), 1);
        // 空证据旧记录不能凭旧行号自动生效：必须重新核实（改判入口在 mod 层拒绝绑定旧行号）。
        let (eff, notes) = effective_reviews_checked(&c).unwrap();
        assert!(eff.is_empty(), "空证据旧决定不得自动沿用");
        assert!(
            notes.iter().any(|n| n.contains("缺少原始票面证据") && n.contains("重新核实")),
            "{notes:?}"
        );
        // 空证据记录只允许退回待核实；旧记录保留可查。
        save_review(&c, &review("往来:1:2:1", "退回待核实", 0)).unwrap();
        let rs = reviews(&c).unwrap();
        assert_eq!(rs.len(), 2);
        assert!(rs[1].prior.contains("承接原款"));
        assert!(rs[1].time.contains('-'), "保存时间自动补齐：{}", rs[1].time);
        let eff = effective_reviews(&c).unwrap();
        assert!(eff.is_empty(), "退回待核实撤销原决定");
        // 资料不足不能承接：缺行、缺金额、缺依据均拒绝。
        let mut bad = review("x", "承接原款", 30_0000);
        bad.source_row = 0;
        assert!(save_review(&c, &bad).is_err());
        assert!(save_review(&c, &review("x", "承接原款", 0)).is_err());
        let mut no_basis = review("x", "承接原款", 30_0000);
        no_basis.basis = String::new();
        assert!(save_review(&c, &no_basis).is_err());
        assert!(save_review(&c, &review("x", "自行销毁", 30_0000)).is_err());
        // 证据随记录保存并可取回。
        let ev = ReviewEvidence {
            src_voucher: "[202501,记,001]".into(),
            src_voucher_key: "v1".into(),
            src_date: "2025-01-05".into(),
            src_dir: "debit".into(),
            src_amount: 30_0000,
            src_party: "甲".into(),
            src_code: "1122".into(),
            dst_voucher: "[202501,记,002]".into(),
            dst_voucher_key: "v2".into(),
            dst_date: "2025-01-05".into(),
            dst_dir: "credit".into(),
            dst_amount: 30_0000,
            dst_party: "乙".into(),
            dst_code: "1221".into(),
            share: 30_0000,
        };
        save_review_with_evidence(&c, &review("往来:3:4:1", "承接原款", 30_0000), &ev).unwrap();
        let back = reviews_with_evidence(&c).unwrap().pop().unwrap().1;
        assert_eq!(back, ev);
    }
    #[test]
    fn 旧配置键不再读取且不删原数据() {
        let c = mem();
        c.execute(
            "INSERT INTO config VALUES('aging:settings', ?)",
            [serde_json::to_string(&base()).unwrap()],
        )
        .unwrap();
        c.execute("INSERT INTO config VALUES('aging:revision','7')", []).unwrap();
        c.execute("INSERT INTO config VALUES('aging:allocations','[]')", []).unwrap();
        c.execute("INSERT INTO config VALUES('aging:reviews','[]')", []).unwrap();
        // 早期开发稿键不再作为输入读取，也不删除账面原有 config 数据。
        assert!(settings(&c).unwrap().is_none());
        assert_eq!(revision(&c).unwrap(), 0);
        assert!(allocations_raw(&c).unwrap().0.is_empty());
        assert!(reviews(&c).unwrap().is_empty());
        let n: i64 = c
            .query_row("SELECT count(*) FROM config WHERE key LIKE 'aging:%'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 4, "停用兼容读取不得删除原有键");
    }
    #[test]
    fn json结构说明字段() {
        // 对外 JSON 结构：serde rename 后的键名与规格一致。
        let s = serde_json::to_value(base()).unwrap();
        assert!(s.get("startDate").is_some());
        assert!(s.get("cutoffDate").is_some());
        assert!(s.get("limitsDays").is_some());
        // 核实判断按前端契约接受 camelCase 与元的十进制字符串金额，允许省略还原字段。
        let r: Review = serde_json::from_value(json!({
            "id": "往来:1:2:1", "kind": "转户确认", "sourceRow": 9, "targetRow": 10,
            "amount": "100.00", "basis": "测试", "decision": "承接原款"
        }))
        .unwrap();
        assert_eq!(r.source_row, 9);
        assert_eq!(r.target_row, 10);
        assert_eq!(r.amount, 100_0000);
        // 兼容早期 snake_case 存储。
        let legacy: Review = serde_json::from_value(json!({
            "id": "x", "kind": "转户确认", "source_row": 1, "target_row": 2,
            "amount": 5, "basis": "b", "decision": "排除"
        }))
        .unwrap();
        assert_eq!(legacy.source_row, 1);
        assert_eq!(json!({}), json!({}));
    }
}
