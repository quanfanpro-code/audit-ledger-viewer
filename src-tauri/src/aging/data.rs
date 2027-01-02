// 取数：从账套读取科目、日初余额、分户与序时账，构建账龄计算输入。
// 只读现有账套保存的行，不回写清洗字段；分户按账套已确认的有效归并统一身份。
// 日初：先取能核平的最近一期余额（当月期初、上期期末或月末原表期末，跨年按日历回退），
// 月中起算再加本月起算日前的序时发生；缺月、缺控制数、身份不明都明确列出，不自动当零。

use super::classify::{self, BLANK_DETAIL, JournalRow, OpeningRow};
use anyhow::{ensure, Result};
use chrono::Datelike;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// 客商身份：原始维度与有效归并后的统一身份。
#[derive(Debug, Clone)]
pub struct Identity {
    pub raw: String,  // 原始分户名（未归并）
    pub key: String,  // 年度:维度原貌，用于归并查表；#开头者不参与归并
    pub unit: String, // 归并后单位名（无归并时=raw）
    pub merged: bool,
}

/// 客商维度类别：与导入器 party_kind 一致（另保留分析模块的“单位”），
/// 含“员工/个人/职员/人员档案/职工档案”，避免这类维度落入 `#` 键而永远配不上归并。
const PARTY_KINDS: [&str; 10] = [
    "客户", "供应商", "往来", "客商", "单位", "员工", "个人", "职员", "人员档案", "职工档案",
];

pub(super) fn is_party_kind(kind: &str) -> bool {
    PARTY_KINDS.iter().any(|w| kind.contains(w))
}

/// 同一行唯一的客商是结算对象，部门和项目只作追溯。原账另指定主辅助时保留组合。
pub fn party_of(dims: &str, party: &str, main: &str, year: i64) -> Option<Identity> {
    resolve_party(dims, party, main, year, false)
}

fn resolve_party(dims: &str, party: &str, main: &str, year: i64, separate: bool) -> Option<Identity> {
    let raw_parts: Vec<String> = crate::importer::dims::parts(dims)
        .filter(|p| !p.is_empty() && !p.starts_with("\u{e000}2"))
        .map(|p| crate::importer::dims::decode(p).into_owned())
        .collect();
    // 原表存在但为空的辅助列会以“维度（空）”“占位…”标记保留；它们没有
    // “键:值”冒号，不是真实辅助维度，不能把单客商户挤成组合户或改变原始客商名。
    let real_parts: Vec<String> = raw_parts
        .iter()
        .filter(|p| p.contains(':'))
        .cloned()
        .collect();
    let mut hit: Option<(String, String)> = None; // (对象原文, 完整维度段)
    let mut count = 0usize;
    for part in &real_parts {
        let Some((kind, obj)) = part.split_once(':') else {
            continue;
        };
        if !is_party_kind(kind) {
            continue;
        }
        count += 1;
        if hit.is_none() {
            hit = Some((obj.trim().to_owned(), part.clone()));
        }
    }
    let parallel = !separate && hit.as_ref().is_some_and(|(obj, part)| {
        !obj.is_empty() && [party, main].iter().all(|v| v.trim().is_empty() || v.trim() == obj)
            && real_parts.iter().all(|p| p == part || matches!(p.split_once(':'), Some(("部门" | "项目" | "票据号" | "票据号码" | "票据编号", _))))
    });
    if count == 1 && (real_parts.len() == 1 || parallel) {
        let (raw, part) = hit.expect("count==1 必有命中");
        return Some(Identity {
            unit: raw.clone(),
            raw,
            key: format!("{year}:{part}"),
            merged: false,
        });
    }
    if !real_parts.is_empty() {
        // 多客商或无法确认的组合按真实维度保留独立原户，
        // 空列占位不进入组合名，但组合仍不参与单维归并。
        let raw = real_parts.join("；");
        return Some(Identity {
            unit: raw.clone(),
            key: format!("{year}#{dims}"),
            raw,
            merged: false,
        });
    }
    if !raw_parts.is_empty() {
        let raw = raw_parts.join("；");
        return Some(Identity {
            unit: raw.clone(),
            key: format!("{year}#{dims}"),
            raw,
            merged: false,
        });
    }
    let raw = if !party.trim().is_empty() { party.trim() } else { main.trim() };
    if raw.is_empty() {
        return None;
    }
    Some(Identity {
        unit: raw.to_owned(),
        raw: raw.to_owned(),
        key: format!("{year}#{raw}"),
        merged: false,
    })
}

/// 套用账套已确认的有效归并（只读 active_aliases，不调用会写回的 check_aliases）。
pub fn apply_aliases(
    id: Option<Identity>,
    aliases: &std::collections::HashMap<String, (String, String)>,
) -> Identity {
    match id {
        None => Identity {
            raw: BLANK_DETAIL.to_owned(),
            key: String::new(),
            unit: BLANK_DETAIL.to_owned(),
            merged: false,
        },
        Some(mut id) => {
            if id.unit.is_empty() {
                id.unit = id.raw.clone();
            }
            if let Some((_, label)) = aliases.get(&id.key) {
                id.unit = label.clone();
                id.merged = true;
            }
            id
        }
    }
}

/// 分户单位解析：先套有效归并；未归并的同一原始名若来自不同维度类别
/// （如“客户:甲”与“供应商:甲”），单位名带维度原貌区分，不跨类别合户。
/// 余额表与序时账两侧用同一张同名对照表，保证跨年滚算与当期发生归到同一户。
/// 归并键为“年度:维度原貌”；跨年同户若只在其中一年登记归并，其余年份
/// 在无当年独立归并且同名维度仅对应唯一统一名称时一并套用，避免跨年拆户。
pub struct Units {
    aliases: std::collections::HashMap<String, (String, String)>,
    alias_by_part: BTreeMap<String, BTreeSet<String>>,
    parts_of_raw: BTreeMap<String, BTreeSet<String>>,
    /// 归并后显示名与另一个不同原始分户撞名（含把已归并户并到未归并原户名上）：
    /// 这些身份不得按名称合并，回退到原始维度区分，并明确告警。
    conflicts: BTreeSet<String>,
    conflict_notes: Vec<String>,
    /// 无辅助原码 → 科目名（仅供生成“无辅助 · 原科目”稳定匿名标注，不冒充客商）。
    anonymous_names: BTreeMap<String, String>,
    /// 同一级内有重名或辅助占位时，匿名分支统一附码，避免展示名与原码后缀撞名。
    coded_levels: BTreeSet<String>,
}

impl Units {
    fn with_aliases(
        aliases: std::collections::HashMap<String, (String, String)>,
        parts_of_raw: BTreeMap<String, BTreeSet<String>>,
    ) -> Self {
        let mut alias_by_part: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (key, (_, label)) in &aliases {
            if let Some((year, part)) = key.split_once(':') {
                if year.parse::<i64>().is_ok() {
                    alias_by_part
                        .entry(part.to_owned())
                        .or_default()
                        .insert(label.clone());
                }
            }
        }
        Self {
            aliases,
            alias_by_part,
            parts_of_raw,
            conflicts: BTreeSet::new(),
            conflict_notes: Vec::new(),
            anonymous_names: BTreeMap::new(),
            coded_levels: BTreeSet::new(),
        }
    }

    pub fn load(c: &Connection, aliases: std::collections::HashMap<String, (String, String)>) -> Result<Self> {
        Self::load_cancellable(c, aliases, &[], true, &|| false)
    }

    pub fn load_cancellable(
        c: &Connection,
        aliases: std::collections::HashMap<String, (String, String)>,
        scope: &[classify::ScopeItem],
        include_bills: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self> {
        ensure!(!cancelled(), "已取消计算");
        let mut parts_of_raw: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut seen: BTreeSet<(i64, String, String, String)> = BTreeSet::new();
        let mut included_keys = BTreeSet::new();
        let mut stmt = c.prepare(
            "SELECT DISTINCT coalesce(dims,''),coalesce(party,''),coalesce(main,''),
             CASE WHEN coalesce(p,0)>0 THEN p/100 ELSE 0 END,code,coalesce(name,'')
             FROM entries WHERE k IN ('H','J')",
        )?;
        let mut rs = stmt.query([])?;
        while let Some(r) = rs.next()? {
            ensure!(!cancelled(), "已取消计算");
            let dims: String = r.get(0)?;
            let party: String = r.get(1)?;
            let main: String = r.get(2)?;
            let year: i64 = r.get(3)?;
            if let Some(id) = party_of(&dims, &party, &main, year) {
                // 单客商维度的键形如 "{年}:维度原貌"；其余键不参与同名对照。
                if let Some(part) = id.key.split_once(':').map(|(_, p)| p) {
                    if !id.key.contains('#') {
                        parts_of_raw
                            .entry(id.raw.clone())
                            .or_default()
                            .insert(part.to_owned());
                    }
                }
                if route(&r.get::<_, String>(4)?, &r.get::<_, String>(5)?, scope, include_bills).is_some() {
                    included_keys.insert(id.key.clone());
                }
                seen.insert((year, id.key, id.raw, id.unit));
            }
        }
        let mut units = Self::with_aliases(aliases, parts_of_raw);
        // 无辅助独立末级按原科目生成稳定可读匿名标识，不使用真实客商名。
        {
            let mut name_stmt = c.prepare(
                "SELECT code, coalesce(name,''), k='H' AND coalesce(dims,'')!='' AND instr(dims,':')=0 FROM entries
                 WHERE k IN ('J','B','H') AND code IS NOT NULL AND trim(code)<>'' AND coalesce(name,'')<>''
                 ORDER BY code, CASE WHEN k='J' THEN 0 ELSE 1 END, p DESC, id DESC",
            )?;
            let mut name_rows = name_stmt.query([])?;
            let mut name_codes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            while let Some(r) = name_rows.next()? {
                ensure!(!cancelled(), "已取消计算");
                let code = classify::code_text(&r.get::<_, String>(0)?);
                let name: String = r.get(1)?;
                let name = name.trim();
                if code.is_empty() || name.is_empty() {
                    continue;
                }
                units
                    .anonymous_names
                    .entry(code.clone())
                    .or_insert_with(|| name.to_owned());
                if r.get::<_, bool>(2)? {
                    units.coded_levels.insert(code.chars().take(4).collect());
                }
                name_codes.entry(name.to_owned()).or_default().insert(code);
            }
            for codes in name_codes.values().filter(|set| set.len() > 1) {
                units.coded_levels.extend(codes.iter().map(|code| code.chars().take(4).collect::<String>()));
            }
        }
        // 逐身份求显示名，发现“不同原始身份被显示成同一个名字”的冲突（按名合并风险）。
        // 同一原始身份跨年度出现是同一户，不算冲突；去掉年度前缀后比较身份本体。
        let rest_of = |key: &str| -> String {
            if let Some((y, r)) = key.split_once(':') {
                if y.parse::<i64>().is_ok() {
                    return r.to_owned();
                }
            }
            if let Some((y, r)) = key.split_once('#') {
                if y.parse::<i64>().is_ok() {
                    return r.to_owned();
                }
            }
            key.to_owned()
        };
        let mut by_label: BTreeMap<String, Vec<(String, String, String, bool, String)>> =
            BTreeMap::new();
        for (year, key, raw, base) in &seen {
            let alias = units.alias_label(*year, key);
            let aliased = alias.is_some();
            let label = if let Some(label) = alias {
                label
            } else if let Some(part) = key.strip_prefix(&format!("{year}:")) {
                if units.parts_of_raw.get(raw).is_some_and(|s| s.len() > 1) {
                    part.to_owned()
                } else {
                    base.clone()
                }
            } else {
                base.clone()
            };
            let alias_id = units
                .aliases
                .get(key)
                .map(|(id, _)| id.clone())
                .or_else(|| {
                    key.strip_prefix(&format!("{year}:")).and_then(|part| {
                        let ids: BTreeSet<&String> = units
                            .aliases
                            .iter()
                            .filter(|(k, (_, l))| {
                                k.split_once(':').is_some_and(|(y, p)| {
                                    y.parse::<i64>().is_ok() && p == part && l == &label
                                })
                            })
                            .map(|(_, (id, _))| id)
                            .collect();
                        if ids.len() == 1 {
                            ids.into_iter().next().cloned()
                        } else {
                            None
                        }
                    })
                })
                .unwrap_or_default();
            by_label.entry(label).or_default().push((
                key.clone(),
                rest_of(key),
                alias_id,
                aliased,
                raw.clone(),
            ));
        }
        for (label, members) in &by_label {
            let rests: BTreeSet<&str> = members.iter().map(|(_, r, _, _, _)| r.as_str()).collect();
            if rests.len() <= 1 {
                continue;
            }
            let alias_ids: BTreeSet<&String> = members
                .iter()
                .filter(|(_, _, _, aliased, _)| *aliased)
                .map(|(_, _, id, _, _)| id)
                .collect();
            let all_aliased = members.iter().all(|(_, _, _, aliased, _)| *aliased);
            // 明确归并到同一个统一对象编号（同 id）是正常合户；其余撞名不得合并。
            if all_aliased && alias_ids.len() == 1 && !alias_ids.contains(&String::new()) {
                continue;
            }
            for (key, _, _, _, _) in members {
                units.conflicts.insert(key.clone());
            }
            // 显示名仍全账一致，纯范围外的冲突不进入本次核查。
            if !members.iter().any(|(key, ..)| included_keys.contains(key)) {
                continue;
            }
            let raws: BTreeSet<&str> = members.iter().map(|(_, _, _, _, r)| r.as_str()).collect();
            units.conflict_notes.push(format!(
                "归并显示名“{label}”对应多个不同原始分户（{}），未按名称合并，已按原始维度分别列示",
                raws.into_iter().collect::<Vec<_>>().join("、")
            ));
        }
        Ok(units)
    }

    #[cfg(test)]
    pub fn empty(aliases: std::collections::HashMap<String, (String, String)>) -> Self {
        Self::with_aliases(aliases, BTreeMap::new())
    }

    pub fn conflict_notes(&self) -> &[String] {
        &self.conflict_notes
    }

    fn alias_label(&self, year: i64, key: &str) -> Option<String> {
        if let Some((_, label)) = self.aliases.get(key) {
            return Some(label.clone());
        }
        if let Some(part) = key.strip_prefix(&format!("{year}:")) {
            if let Some(labels) = self.alias_by_part.get(part) {
                if labels.len() == 1 {
                    return labels.iter().next().cloned();
                }
            }
        }
        None
    }

    fn escape_real_unit(unit: String) -> String {
        if !classify::is_settlement_party(unit.trim_start_matches("实名 · ")) {
            format!("实名 · {unit}")
        } else {
            unit
        }
    }

    fn unit_for_identity(&self, id: &Identity, year: i64) -> String {
        if id.key.contains('#') && classify::non_party_dimensions(&id.raw) {
            return id.raw.clone();
        }
        // 撞名冲突的身份不按归并/同名合并，按原始维度单独列示。
        if self.conflicts.contains(&id.key) {
            let raw = match id.key.strip_prefix(&format!("{year}:")) {
                Some(part) if !id.key.contains('#') => part.to_owned(),
                _ => {
                    if id.unit.is_empty() {
                        id.raw.clone()
                    } else {
                        id.unit.clone()
                    }
                }
            };
            return Self::escape_real_unit(raw);
        }
        if let Some(label) = self.alias_label(year, &id.key) {
            return Self::escape_real_unit(label);
        }
        if let Some(part) = id.key.strip_prefix(&format!("{year}:")) {
            if self.parts_of_raw.get(&id.raw).is_some_and(|s| s.len() > 1) {
                return Self::escape_real_unit(part.to_owned());
            }
        }
        Self::escape_real_unit(if id.unit.is_empty() {
            id.raw.clone()
        } else {
            id.unit.clone()
        })
    }

    /// 无辅助独立末级的稳定匿名标识：按原科目名显示，重名带原码；不带真实客商语义。
    pub fn anonymous_unit(&self, code: &str) -> String {
        let code = classify::code_text(code);
        let name = self
            .anonymous_names
            .get(&code)
            .map(String::as_str)
            .unwrap_or("");
        if name.is_empty() {
            return format!("{}{}", classify::NO_AUX_PREFIX, code);
        }
        let base = format!("{}{}", classify::NO_AUX_PREFIX, name);
        if self.coded_levels.contains(&code.chars().take(4).collect::<String>()) || name.ends_with('）') {
            format!("{base}（{code}）")
        } else {
            base
        }
    }

    #[cfg(test)]
    pub fn unit(&self, dims: &str, party: &str, main: &str, year: i64) -> String {
        let Some(id) = party_of(dims, party, main, year) else {
            return BLANK_DETAIL.to_owned();
        };
        self.unit_for_identity(&id, year)
    }

    /// 与 `unit` 同口径，但无可靠辅助单位时按原科目生成匿名标识，供期初与序时一致取户。
    pub fn unit_of(&self, code: &str, dims: &str, party: &str, main: &str, year: i64) -> String {
        match party_of(dims, party, main, year) {
            Some(id) => self.unit_for_identity(&id, year),
            None => self.anonymous_unit(code),
        }
    }

    /// 核验证据中的客商/单位：认可原始客商、原始主辅助、当年度原貌及归并后名称，
    /// 既兼容归并显示名，也兼容多维度或同名异类的区分名；是否唯一由调用方判定。
    #[cfg(test)]
    pub fn matches_party(
        &self,
        dims: &str,
        party: &str,
        main: &str,
        year: i64,
        expected: &str,
    ) -> bool {
        self.matches_party_code("", dims, party, main, year, expected)
    }

    /// 证据比对带原码：无辅助匿名户按原科目标识核对，不把占位名当成真实客商。
    pub fn matches_party_code(
        &self,
        code: &str,
        dims: &str,
        party: &str,
        main: &str,
        year: i64,
        expected: &str,
    ) -> bool {
        let target = expected.trim();
        if target.is_empty() {
            return true;
        }
        if party.trim() == target || main.trim() == target {
            return true;
        }
        if let Some(id) = party_of(dims, party, main, year) {
            if id.raw == target || id.unit == target {
                return true;
            }
            if apply_aliases(Some(id.clone()), &self.aliases).unit == target {
                return true;
            }
            if self.unit_for_identity(&id, year) == target {
                return true;
            }
        }
        self.unit_of(code, dims, party, main, year) == target
    }
}

/// 可用期间：返回 (最早年度, 最晚期间, 最晚发生日)。最早年份含余额表，
/// 避免只导入更早年度余额表时把默认起点推到序时账年份。
pub fn horizon(c: &Connection) -> Result<(i64, i64, Option<String>)> {
    let (minp, maxp): (i64, i64) = c.query_row(
        "SELECT coalesce(min(p),0),coalesce(max(p),0) FROM entries WHERE k IN ('J','B','H') AND p>0",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let last_day: Option<String> = c
        .query_row("SELECT max(day) FROM entries WHERE k='J'", [], |r| {
            r.get::<_, Option<String>>(0)
        })?
        .filter(|s| !s.is_empty());
    Ok((minp / 100, maxp, last_day))
}

/// 账套可用日期范围（最早年度 1 月 1 日至最晚年度年末）：用于日期边界核对。
/// 最晚年度取序时账、余额表期间与余额表覆盖范围的年度，避免用最后发生日
/// 误拦余额表已覆盖但当年无发生的年末；也不允许把截止日推到更晚年度。
pub fn available_range(c: &Connection) -> Result<Option<(String, String)>> {
    let (min_year, maxp, last_day) = horizon(c)?;
    let max_year_db: i64 = c.query_row(
        "SELECT coalesce(max(p / 100), 0) FROM entries WHERE k IN ('J','B','H') AND p > 0",
        [],
        |r| r.get(0),
    )?;
    let cover_year: i64 = c.query_row(
        "SELECT coalesce(max(cover / 100), 0) FROM entries WHERE k IN ('B','H') AND cover > 0",
        [],
        |r| r.get(0),
    )?;
    let day_year = last_day
        .as_deref()
        .and_then(|d| d.get(..4))
        .and_then(|y| y.parse::<i64>().ok())
        .unwrap_or(0);
    let low_year = if min_year > 0 {
        min_year
    } else if day_year > 0 {
        day_year
    } else {
        return Ok(None);
    };
    let high_year = max_year_db.max(cover_year).max(maxp / 100).max(day_year);
    if high_year <= 0 {
        return Ok(None);
    }
    Ok(Some((format!("{low_year}-01-01"), format!("{high_year}-12-31"))))
}

/// 一条余额依据行（kind：H=辅助分户，B=科目总数）。金额保留 Option：
/// 未提供的发生额或期末数不能当作零参与滚算。
struct BalanceRow {
    source: i64,
    line: i64,
    // 同表汇总前保留票号和原行的期初、期末，取锚点后再选对应一侧。
    tickets: Vec<(String, i64, i64)>,
    code: String,
    dims: String,
    main: String,
    party: String,
    opening: Option<i64>,
    closing: Option<i64>,
    dr: Option<i64>,
    cr: Option<i64>,
    firstp: i64,
    cover: i64,
    year: i64,
    scope_group: String,
    coverage: String,
    ambiguous_subtotal: bool,
}

/// 未拆分/未列明的辅助行不是可归并分户：其金额留给核平缺口，不并进任何单位。
fn unlisted_dims(dims: &str) -> bool {
    crate::importer::dims::parts(dims).any(|p| {
        let p = crate::importer::dims::decode(p);
        p.split_once(':').is_some_and(|(k, _)| k.starts_with("未拆分"))
    })
}

#[cfg(test)]
fn load_balances(c: &Connection, kind: &str) -> Result<Vec<BalanceRow>> {
    load_balances_cancellable(c, kind, &|| false)
}

fn load_balances_cancellable(
    c: &Connection,
    kind: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<BalanceRow>> {
    ensure!(!cancelled(), "已取消计算");
    let aux = kind == "H";
    // 按行级依据取数：B 取控制行（含 handoff 的“科目汇总”），H 取辅助明细行；
    // 合成控制行（按原表辅助明细汇总）与未列明辅助明细不是原表分户依据，不参与。
    let role_cond = if aux {
        "(row_role IS NULL OR row_role='辅助明细')"
    } else {
        "(row_role IS NULL OR row_role='科目汇总')"
    };
    let dims_cond = if aux { "coalesce(dims,'')!=''" } else { "coalesce(dims,'')=''" };
    // 原 2.2.0 辅助小计规则保持不变，这里只把其结果当作“疑似小计”线索：
    // 金额恰好等于下级合计不足以证明该行在原表就是小计，不能据此静默剔除
    // 独立分户；无原表小计角色的命中行照常取数，并在日初提示中要求核实。
    let candidate_subtotals: BTreeSet<i64> = if aux {
        crate::db::balance::aux_subtotals(c, "entries", "p>0 AND cover>=0")?
            .0
            .into_iter()
            .collect()
    } else {
        BTreeSet::new()
    };
    let mut stmt = c.prepare(&format!(
        "SELECT code,coalesce(dims,''),coalesce(main,''),coalesce(party,''),
         opening,closing,dr,cr,
         coalesce(firstp,0),cover,p,coalesce(scope_group,''),coalesce(coverage,''),id,coalesce(src,0),coalesce(line,0)
         FROM entries WHERE k=?1 AND p>0 AND cover>=0 AND {role_cond} AND {dims_cond}
         AND coalesce(memo,'')!='按原表辅助明细汇总'
         ORDER BY code,firstp,p,id"
    ))?;
    let mut rows = stmt.query([kind])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        ensure!(!cancelled(), "已取消计算");
        let dims: String = r.get(1)?;
        if aux && unlisted_dims(&dims) {
            continue;
        }
        let id: i64 = r.get(13)?;
        let ambiguous_subtotal = aux && candidate_subtotals.contains(&id);
        let p: i64 = r.get(10)?;
        let firstp: i64 = r.get::<_, i64>(8)?;
        let firstp = if firstp > 0 { firstp } else { p };
        let cover: i64 = r.get(9)?;
        out.push(BalanceRow {
            source: r.get(14)?,
            line: r.get(15)?,
            tickets: Vec::new(),
            code: r.get(0)?,
            dims,
            main: r.get(2)?,
            party: r.get(3)?,
            opening: r.get(4)?,
            closing: r.get(5)?,
            dr: r.get(6)?,
            cr: r.get(7)?,
            firstp,
            cover: if cover > 0 { cover } else { p },
            year: p / 100,
            scope_group: r.get(11)?,
            coverage: r.get(12)?,
            ambiguous_subtotal,
        });
    }
    Ok(out)
}

/// 同科目同年度按 scope_group 核对辅助明细覆盖：
/// 只有唯一一组且整组覆盖“完整”（普通表无分组标记且无覆盖标记的也视为完整）才采用；
/// 多组时仅当恰有一组完整时采用该组；无法判定或存在“部分”等非完整覆盖的整组退出，
/// 留给控制数核对列缺口，不混算不重复加总。返回保留行及退出口径的科目。
fn filter_scope_conflicts(rows: Vec<BalanceRow>) -> (Vec<BalanceRow>, BTreeSet<(String, i64)>) {
    let mut groups: BTreeMap<(String, i64), BTreeMap<String, Vec<usize>>> = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        groups
            .entry((r.code.clone(), r.year))
            .or_default()
            .entry(r.scope_group.clone())
            .or_default()
            .push(i);
    }
    let mut keep = vec![true; rows.len()];
    let mut dropped = BTreeSet::new();
    for ((code, year), by_group) in groups {
        let complete = |g: &str, idxs: &[usize]| -> bool {
            idxs.iter().all(|&i| {
                let c = rows[i].coverage.as_str();
                if g.is_empty() {
                    c.is_empty() || c == "完整"
                } else {
                    c == "完整"
                }
            })
        };
        if by_group.len() == 1 {
            let (g, idxs) = by_group.iter().next().expect("单一组必有");
            if !complete(g, idxs) {
                for &i in idxs {
                    keep[i] = false;
                }
                dropped.insert((code, year));
            }
        } else {
            let good: Vec<&String> = by_group
                .iter()
                .filter(|(g, idxs)| !g.is_empty() && complete(g, idxs))
                .map(|(g, _)| g)
                .collect();
            if good.len() == 1 {
                let chosen = good[0];
                for (g, idxs) in &by_group {
                    if g != chosen {
                        for &i in idxs {
                            keep[i] = false;
                        }
                    }
                }
            } else {
                for idxs in by_group.values() {
                    for &i in idxs {
                        keep[i] = false;
                    }
                }
                dropped.insert((code, year));
            }
        }
    }
    let out = rows
        .into_iter()
        .enumerate()
        .filter(|(i, _)| keep[*i])
        .map(|(_, r)| r)
        .collect();
    (out, dropped)
}

fn period_of_date(d: chrono::NaiveDate) -> i64 {
    d.year() as i64 * 100 + d.month() as i64
}

fn period_of(date: &str) -> Result<i64> {
    let d = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map_err(|e| anyhow::anyhow!("日期 {date} 无法识别：{e}"))?;
    Ok(period_of_date(d))
}

/// 上一期间：按日历回退一个月，1 月回到上年 12 月，不用 YYYYMM-1 跨年。
#[cfg(test)]
fn prev_period(p: i64) -> i64 {
    let (y, m) = (p / 100, p % 100);
    if m > 1 {
        y * 100 + m - 1
    } else {
        (y - 1) * 100 + 12
    }
}

fn month_first_day(p: i64) -> String {
    format!("{:04}-{:02}-01", p / 100, p % 100)
}

fn end_of_month(p: i64) -> String {
    let (y, m) = (p / 100, p % 100);
    let next = if m == 12 { (y + 1) * 100 + 1 } else { y * 100 + m + 1 };
    (chrono::NaiveDate::parse_from_str(&format!("{next:06}01"), "%Y%m%d")
        .expect("下月一号必然合法")
        - chrono::Duration::days(1))
    .format("%Y-%m-%d")
    .to_string()
}

/// 该期间期末余额：优先原表期末列；缺失时按最近锚点滚算，缺月返回 None。
/// 双口径行（本月与年初累计）期末一致，取其一即可。
#[cfg(test)]
fn close_at(rows: &[&BalanceRow], q: i64) -> Option<i128> {
    if let Some(v) = rows
        .iter()
        .filter(|r| r.cover == q)
        .find_map(|r| r.closing.map(|v| v as i128))
    {
        return Some(v);
    }
    let anchor = rows
        .iter()
        .filter(|r| r.cover < q && r.closing.is_some())
        .max_by_key(|r| (r.cover, r.firstp))?;
    if anchor.firstp == anchor.cover {
        // 月度口径：从锚点期末逐月加当月发生；缺月即不能核平。
        let mut bal = anchor.closing? as i128;
        for p in anchor.cover + 1..=q {
            let r = rows
                .iter()
                .find(|r| r.cover == p && r.firstp == r.cover && r.dr.is_some() && r.cr.is_some())?;
            bal += r.dr.unwrap() as i128 - r.cr.unwrap() as i128;
        }
        Some(bal)
    } else {
        // 累计口径没有覆盖 q 的行时无法推出该期期末，明确缺依据。
        None
    }
}

/// 指定期间月初（零时）余额：当月口径行（firstp==当月）的期初列，或上期期末。
/// 年初累计行的 firstp 恰为 1 月时其期初即年初数，与月表口径一致。
#[cfg(test)]
fn open_at(rows: &[&BalanceRow], t: i64) -> Option<i128> {
    if let Some(v) = rows
        .iter()
        .filter(|r| r.firstp == t)
        .find_map(|r| r.opening)
    {
        return Some(v as i128);
    }
    close_at(rows, prev_period(t))
}

// 分户选余额时，同日多笔会被当成相互矛盾的依据。同表同期间的明细逐笔加总，不叠加不同来源的余额。
fn sum_parallel_balances(rows: Vec<BalanceRow>) -> Result<Vec<BalanceRow>> {
    fn add(a: Option<i64>, b: Option<i64>) -> Result<Option<i64>> {
        a.zip(b).map(|(x, y)| x.checked_add(y).ok_or_else(|| anyhow::anyhow!("辅助余额合计溢出"))).transpose()
    }
    let mut out: Vec<BalanceRow> = Vec::new();
    let mut groups = BTreeMap::<_, usize>::new();
    for row in rows {
        let parallel = row.source > 0 || row.dims.contains('；');
        let Some(id) = party_of(&row.dims, &row.party, &row.main, row.year)
            .filter(|id| parallel && !id.key.contains('#')) else {
            out.push(row);
            continue;
        };
        let key = (row.source, row.code.clone(), id.key, row.firstp, row.cover);
        let i = *groups.entry(key).or_insert(out.len());
        if let Some(total) = out.get_mut(i) {
            total.tickets.extend(row.tickets);
            total.ambiguous_subtotal |= row.ambiguous_subtotal;
            total.opening = add(total.opening, row.opening)?;
            total.closing = add(total.closing, row.closing)?;
            total.dr = add(total.dr, row.dr)?;
            total.cr = add(total.cr, row.cr)?;
        } else {
            out.push(row);
        }
    }
    Ok(out)
}

/// 年界两侧只认原表列，不用滚算回填缺行，也不改动回放中的老批次。
fn year_bridges(
    rows: &[BalanceRow],
    dropped: &BTreeSet<(String, i64)>,
    units: &Units,
    first: i64,
    last: i64,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Value>> {
    #[derive(Default)]
    struct Pair {
        previous: Vec<Option<i64>>,
        opening: Vec<Option<i64>>,
        identity: Option<(String, String)>,
    }
    let mut pairs: BTreeMap<(i64, String, String), Pair> = BTreeMap::new();
    let mut coverage = BTreeSet::new();
    let mut names: BTreeMap<_, BTreeSet<String>> = BTreeMap::new();
    for r in rows {
        ensure!(!cancelled(), "已取消计算");
        for (year, end, amount) in [
            (r.cover / 100 + 1, true, r.closing),
            (r.firstp / 100, false, r.opening),
        ] {
            if year <= first || year > last || (end && r.cover % 100 != 12) || (!end && r.firstp % 100 != 1) {
                continue;
            }
            coverage.insert((year, r.code.clone(), end));
            let unit = units.unit_of(&r.code, &r.dims, &r.party, &r.main, r.year);
            let pair = pairs.entry((year, r.code.clone(), unit.clone())).or_default();
            if end {
                pair.previous.push(amount);
            } else {
                pair.opening.push(amount);
            }
            // 同辅助编码换名、同名换码只提示核实，绝不据此配对冲销。
            let key = party_identity_of(&r.code, &r.dims, &r.party, &r.main, r.year);
            if let Some((kind, code, name)) = key.split_once(':')
                .filter(|(y, _)| y.parse::<i64>().is_ok())
                .and_then(|(_, part)| super::part_identity(part))
            {
                let keys = (format!("{kind}:码:{code}"), format!("{kind}:名:{name}"));
                for id in [&keys.0, &keys.1] {
                    if !id.ends_with(':') {
                        names.entry((year, &r.code, end, id.clone())).or_default().insert(unit.clone());
                    }
                }
                pair.identity = Some(keys);
            }
        }
    }
    let mut out = Vec::new();
    for ((year, raw, unit), pair) in pairs {
        ensure!(!cancelled(), "已取消计算");
        let one = |v: &[Option<i64>]| match v {
            [Some(n)] => Some(*n),
            _ => None,
        };
        let previous = one(&pair.previous);
        let opening = one(&pair.opening);
        let missing = pair.previous.is_empty() || pair.opening.is_empty();
        let partial = dropped.contains(&(raw.clone(), year - 1)) || dropped.contains(&(raw.clone(), year))
            || [true, false].iter().any(|end| !coverage.contains(&(year, raw.clone(), *end)))
            || (!pair.previous.is_empty() && previous.is_none()) || (!pair.opening.is_empty() && opening.is_none());
        let changed = missing && pair.identity.is_some_and(|(a, b)| {
            [a, b].into_iter().any(|id| names.get(&(year, &raw, pair.previous.is_empty(), id))
                .is_some_and(|other| other.iter().any(|x| x != &unit)))
        });
        if !partial && !missing && previous == opening {
            continue;
        }
        let status = if partial { "覆盖不全" } else if changed { "身份变化" }
            else if missing { "缺行" } else if opening == Some(0) { "明确为零" } else { "余额不符" };
        let gap = opening.zip(previous).map(|(b, a)| fmt_i128(b as i128 - a as i128));
        // 只有一侧列出零余额时仍披露缺行，不据此认定存在未衔接金额。
        let blocking = partial || changed || !missing || previous.or(opening) != Some(0);
        out.push(json!({"raw":raw, "unit":unit, "year":year, "status":status, "blocking":blocking,
            "previous":previous.map(super::money::fmt), "opening":opening.map(super::money::fmt), "gap":gap}));
    }
    Ok(out)
}

pub(super) fn code_prefixes(code: &str) -> impl Iterator<Item = &str> {
    code.char_indices().skip(1).map(|(i, _)| &code[..i]).chain(std::iter::once(code))
}

#[derive(Default)]
pub struct Evidence {
    pub rolled: BTreeSet<String>,
    pub details: Vec<String>,
    pub direct: BTreeMap<(String, String), i128>,
    until_year: i64,
    pub bridges: Vec<Value>,
}

/// 日初余额：科目控制数与分户明细，并列出未核平缺口。
#[derive(Debug)]
pub struct DayOpen {
    pub unnumbered_bill: bool,
    pub bills: BTreeMap<(String, String), BTreeMap<String, i128>>,
    /// code → (借方总数, 贷方总数)，来自 B 表（叶级取数，父级行单列展示）。
    pub controls: BTreeMap<String, (i64, i64)>,
    /// (code, unit) → 分户日初净额（借-贷）。
    pub parts: BTreeMap<(String, String), i64>,
    /// 未核平缺口：(code, 分户合计-控制数)；无控制数时为分户合计；
    /// 0 表示该科目连日初余额依据都取不出（缺月、缺期或口径不足），金额未知。
    pub gaps: Vec<(String, i64)>,
    /// (原科目码, 分户显示单位) → 原始辅助身份（`party_of` 的 key；同一显示户对应多个
    /// 原始身份时按序以“ | ”连接）。仅用于模板客商编码列与导入核对定位，不改变金额口径。
    pub identities: BTreeMap<(String, String), String>,
}

/// 原始辅助身份保留完整组合，无辅助时回退原科目编码。
fn party_identity_of(code: &str, dims: &str, party: &str, main: &str, year: i64) -> String {
    resolve_party(dims, party, main, year, true)
        .map(|id| id.key)
        .unwrap_or_else(|| format!("无辅助原码:{code}"))
}

/// 序时账存在未提供日期的分录时明确报错：无法确认是否属于计算区间，不能当零或丢行。
fn ensure_not_dated(c: &Connection, scope: &[classify::ScopeItem], bills: bool) -> Result<()> {
    let mut stmt = c.prepare(
        "SELECT code,coalesce(name,''),count(*),coalesce(min(p),0) FROM entries
         WHERE k='J' AND (day IS NULL OR day='') AND coalesce(enabled,'1')<>'0' GROUP BY code,name",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let code: String = r.get(0)?;
        if route(&code, &r.get::<_, String>(1)?, scope, bills).is_some() {
            anyhow::bail!("科目 {code} 序时账存在 {} 行未提供日期的分录（最早期间 {}），无法确认是否属于计算区间，请先补齐日期",
                r.get::<_, i64>(2)?, r.get::<_, i64>(3)?);
        }
    }
    Ok(())
}

fn has_child(code: &str, rows: &[BalanceRow]) -> bool {
    rows.iter()
        .any(|r| r.code.len() > code.len() && r.code.starts_with(code))
}

/// 原始科目名称（序时账优先，余额表兜底）。
pub fn name_of(c: &Connection, code: &str) -> Result<String> {
    Ok(c.query_row(
        "SELECT coalesce(name,'') FROM entries WHERE code=? AND coalesce(name,'')!=''
         ORDER BY CASE WHEN k='J' THEN 0 ELSE 1 END, id DESC LIMIT 1",
        [code],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()?
    .flatten()
    .unwrap_or_default())
}

/// 科目路由：返回 (归集编码, 类别名, 借方口径)。票据单列；非标一级按声明纳入。
pub fn route(
    code: &str,
    name: &str,
    scope: &[classify::ScopeItem],
    bills: bool,
) -> Option<(&'static str, &'static str, bool)> {
    if classify::is_bill(code, name) {
        return bills.then_some(("1121", "应收票据", true));
    }
    if let Some((cat, _)) = classify::classify(code, name) {
        let hit = classify::CATEGORIES.iter().copied().find(|(n, _, _)| *n == cat)?;
        return Some((hit.1, hit.0, hit.2));
    }
    let level: String = code.chars().take(4).collect();
    if let Some(item) = scope.iter().find(|s| s.level == level) {
        let hit = classify::CATEGORIES.iter().copied().find(|(n, _, _)| *n == item.category)?;
        return Some((hit.1, hit.0, hit.2));
    }
    None
}

/// 日初或日末余额：AtStart 为当日零时（月中加当日前的发生）；AtEnd 为当日日末，
/// 月末优先取本月原表期末，不被下一年年初口径掩盖差异。
#[derive(Clone, Copy, PartialEq)]
enum AtPoint {
    Start,
    End,
}

#[cfg(test)]
fn day_balance(
    c: &Connection,
    date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
    at: AtPoint,
) -> Result<(DayOpen, Vec<String>)> {
    day_balance_cancellable(c, date, aliases, at, &|| false)
}

fn next_day(date: &str) -> String {
    (chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").expect("日期合法")
        + chrono::Duration::days(1))
    .format("%Y-%m-%d")
    .to_string()
}

/// 同一分户组内的余额锚点（按“时点日”归并：月初期初与上月末期末是同一时点）。
#[derive(Default)]
struct Inst {
    values: BTreeSet<i128>,
    open_rows: Vec<usize>,
    close_rows: Vec<usize>,
}

fn build_insts(rows: &[&BalanceRow]) -> BTreeMap<String, Inst> {
    let mut inst: BTreeMap<String, Inst> = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        if let Some(v) = r.opening {
            let e = inst.entry(month_first_day(r.firstp)).or_default();
            e.values.insert(v as i128);
            e.open_rows.push(i);
        }
        if let Some(v) = r.closing {
            let e = inst.entry(next_day(&end_of_month(r.cover))).or_default();
            e.values.insert(v as i128);
            e.close_rows.push(i);
        }
    }
    inst
}

/// 余额取法：Direct 表示锚点就是目标时点（当月期初/上期期末/月末期末列直接可取）；
/// Rolling 表示用较长期表（年表/累计表）期初滚算，需用该表覆盖期的完整序时账与期末核对。
#[derive(Clone)]
enum PickKind {
    Direct,
    Rolling(Vec<(String, String, i128, i128)>), // (覆盖期初日, 覆盖期后一日, 期初, 期末)
}

#[derive(Clone)]
struct Pick {
    instant: String,
    value: i128,
    kind: PickKind,
}

fn fmt_i128(v: i128) -> String {
    i64::try_from(v)
        .map(super::money::fmt)
        .unwrap_or_else(|_| v.to_string())
}

/// 选最近可核实锚点。缺依据、同口径多值冲突返回 None 并写入明确原因。
fn pick_anchor(
    rows: &[&BalanceRow],
    inst: &BTreeMap<String, Inst>,
    sp: i64,
    date: &str,
    at: AtPoint,
    prefer_close: bool,
    notes: &mut Vec<String>,
) -> Option<Pick> {
    let inv0 = month_first_day(sp);
    // 月末日末：优先本期期末列（不被下一年年初口径掩盖）。
    if prefer_close {
        let vals: BTreeSet<i128> = rows
            .iter()
            .filter(|r| r.cover == sp)
            .filter_map(|r| r.closing.map(|v| v as i128))
            .collect();
        if vals.len() > 1 {
            notes.push(format!(
                "科目余额在期间 {sp} 有多个不一致的期末数，无法确定 {date} 日末余额"
            ));
            return None;
        }
        if let Some(v) = vals.into_iter().next() {
            let key = next_day(date);
            if let Some(x) = inst.get(&key) {
                if x.values.len() > 1 {
                    notes.push(format!(
                        "{key} 年初/期初数与上期期末数不一致（{}），已按本期期末 {} 列示，请核对",
                        x.values
                            .iter()
                            .map(|n| fmt_i128(*n))
                            .collect::<Vec<_>>()
                            .join("、"),
                        fmt_i128(v)
                    ));
                }
            }
            // 原表期末列本身已含截止日当天发生；instant 取次日零时（与 upper_excl
            // 同一时点），避免再把截止日序时发生重复加计一次。
            return Some(Pick {
                instant: key,
                value: v,
                kind: PickKind::Direct,
            });
        }
    }
    let bound = if at == AtPoint::Start {
        date.to_owned()
    } else {
        next_day(date)
    };
    let (latest, state) = inst.range(..=bound.clone()).next_back()?;
    let conflicted = state.values.len() > 1;
    let vals_text = |s: &Inst| {
        s.values
            .iter()
            .map(|n| fmt_i128(*n))
            .collect::<Vec<_>>()
            .join("、")
    };
    let open_vals: BTreeSet<i128> = state
        .open_rows
        .iter()
        .map(|&i| rows[i].opening.expect("期初锚点必有期初") as i128)
        .collect();
    let close_vals: BTreeSet<i128> = state
        .close_rows
        .iter()
        .map(|&i| rows[i].closing.expect("期末锚点必有期末") as i128)
        .collect();
    // 目标月月初（当月期初列或上期期末）：直接取该时点余额，不再叠加此前序时账。
    if latest == &inv0 {
        if open_vals.len() == 1 {
            let value = *open_vals.iter().next().unwrap();
            if conflicted {
                notes.push(format!(
                    "{latest} 期初余额与上期期末不一致（{}），已按本期期初 {} 列示，请核对",
                    vals_text(state),
                    fmt_i128(value)
                ));
            }
            return Some(Pick {
                instant: latest.clone(),
                value,
                kind: PickKind::Direct,
            });
        }
        if open_vals.is_empty() && close_vals.len() == 1 {
            let value = *close_vals.iter().next().unwrap();
            return Some(Pick {
                instant: latest.clone(),
                value,
                kind: PickKind::Direct,
            });
        }
        notes.push(format!(
            "{latest} 余额口径冲突（{}），无法确定 {date} 期初余额",
            vals_text(state)
        ));
        return None;
    }
    // 月末日末：本期期末列缺失时可用次月初/次年期初（同一时点）。
    if at == AtPoint::End && latest == &next_day(date) && end_of_month(sp) == date {
        if close_vals.len() == 1 || (close_vals.is_empty() && open_vals.len() == 1) {
            let value = if close_vals.len() == 1 {
                *close_vals.iter().next().unwrap()
            } else {
                *open_vals.iter().next().unwrap()
            };
            if conflicted {
                notes.push(format!(
                    "{latest} 期末余额与年初数不一致（{}），已按 {} 列示，请核对",
                    vals_text(state),
                    fmt_i128(value)
                ));
            }
            return Some(Pick {
                instant: latest.clone(),
                value,
                kind: PickKind::Direct,
            });
        }
        notes.push(format!(
            "{latest} 余额口径冲突或缺失（{}），无法确定 {date} 日末余额",
            vals_text(state)
        ));
        return None;
    }
    // 较远锚点：取不超过目标时点、带期初列且能覆盖目标期间的最近锚点。
    // 最近时点可能只是上月表的期末列（无期初列），不能据此滚算到更远月份；
    // 此时向前找带期初的锚点（如年表年初），仍须用覆盖目标期间的表行和完整序时账核验。
    let mut anchor_key: &String = latest;
    let mut anchor_state: &Inst = state;
    if anchor_state.open_rows.is_empty() {
        match inst
            .range(..=bound)
            .rev()
            .find(|(_, s)| !s.open_rows.is_empty())
        {
            Some((k, s)) => {
                anchor_key = k;
                anchor_state = s;
            }
            None => {
                notes.push(format!(
                    "最近余额锚点 {latest} 只有期末余额，缺少可滚算的期初锚点，无法确定 {date} 期初余额"
                ));
                return None;
            }
        }
    }
    let open_vals: BTreeSet<i128> = anchor_state
        .open_rows
        .iter()
        .map(|&i| rows[i].opening.expect("期初锚点必有期初") as i128)
        .collect();
    if open_vals.len() != 1 {
        notes.push(format!(
            "{anchor_key} 存在多个不一致的期初余额（{}），不能滚算 {date}",
            vals_text(anchor_state)
        ));
        return None;
    }
    let value = *open_vals.iter().next().unwrap();
    let mut checks = Vec::new();
    for &i in &anchor_state.open_rows {
        let r = rows[i];
        if r.firstp <= sp && sp <= r.cover {
            let (Some(op), Some(cl)) = (r.opening, r.closing) else {
                continue;
            };
            let close_key = next_day(&end_of_month(r.cover));
            if inst.get(&close_key).is_some_and(|x| x.values.len() > 1) {
                notes.push(format!(
                    "期间 {} 期末余额存在多个不一致数值，不能用于滚算 {date}",
                    r.cover
                ));
                continue;
            }
            checks.push((anchor_key.clone(), close_key, op as i128, cl as i128));
        }
    }
    if checks.is_empty() {
        notes.push(format!(
            "最近余额锚点 {anchor_key} 的余额依据不覆盖 {date} 所在期间（缺当月期初/上期期末，或年表/累计表缺期末数），无法滚算"
        ));
        return None;
    }
    Some(Pick {
        instant: anchor_key.clone(),
        value,
        kind: PickKind::Rolling(checks),
    })
}

fn sum_window(vals: &[(String, i128)], lo: &str, hi_excl: &str) -> i128 {
    vals.iter()
        .filter(|(d, _)| d.as_str() >= lo && d.as_str() < hi_excl)
        .map(|(_, net)| *net)
        .sum()
}

fn has_window(vals: &[(String, i128)], lo: &str, hi_excl: &str) -> bool {
    vals.iter()
        .any(|(d, _)| d.as_str() >= lo && d.as_str() < hi_excl)
}

/// 采用锚点：滚算锚点必须用覆盖期完整序时账核对期末（且该期确有发生记录），否则不采用。
fn finish_pick(
    p: &Pick,
    vals: &[(String, i128)],
    label: &str,
    date: &str,
    notes: &mut Vec<String>,
) -> Option<i128> {
    match &p.kind {
        PickKind::Direct => Some(p.value),
        PickKind::Rolling(checks) => {
            let ok = checks.iter().any(|(lo, hi, op, cl)| {
                has_window(vals, lo, hi) && sum_window(vals, lo, hi) == cl - op
            });
            if ok {
                Some(p.value)
            } else {
                notes.push(format!(
                    "{label} 从 {} 滚算到 {date} 缺完整序时账或与年表/累计表期末不符，未采用，已列缺口不计入日初",
                    p.instant
                ));
                None
            }
        }
    }
}

#[cfg(test)]
fn day_balance_cancellable(
    c: &Connection,
    date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
    at: AtPoint,
    cancelled: &dyn Fn() -> bool,
) -> Result<(DayOpen, Vec<String>)> {
    day_balance_scoped(c, date, aliases, at, &[], false, &mut Evidence::default(), cancelled)
}

/// 与上同口径，但按本次科目范围与票据开关决定无辅助末级是否纳入及是否单列票据，
/// 保证期初、期间、期末与预览的科目范围一致。
fn day_balance_scoped(
    c: &Connection,
    date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
    at: AtPoint,
    scope: &[classify::ScopeItem],
    include_bills: bool,
    evidence: &mut Evidence,
    cancelled: &dyn Fn() -> bool,
) -> Result<(DayOpen, Vec<String>)> {
    ensure!(!cancelled(), "已取消计算");
    let d = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map_err(|e| anyhow::anyhow!("日期 {date} 无法识别：{e}"))?;
    let sp = period_of_date(d);
    ensure_not_dated(c, scope, include_bills)?;
    let units = Units::load_cancellable(c, aliases.clone(), scope, include_bills, cancelled)?;
    let included = |code: &str| {
        let name = units.anonymous_names.get(code).map(String::as_str).unwrap_or("");
        route(code, name, scope, include_bills).is_some()
    };
    let mut b_rows = load_balances_cancellable(c, "B", cancelled)?;
    let mut aux = load_balances_cancellable(c, "H", cancelled)?;
    b_rows.retain(|r| included(&r.code));
    aux.retain(|r| included(&r.code));
    let (mut h_rows, dropped) = filter_scope_conflicts(aux);
    let mut bill_sources = BTreeMap::new();
    let is_ticket = |code: &str| include_bills && at == AtPoint::Start
        && classify::is_bill(code, units.anonymous_names.get(code).map(String::as_str).unwrap_or(""));
    for r in &mut h_rows {
        if is_ticket(&r.code) {
            let (_, number) = ticket_fields(c, &mut bill_sources, r.source, r.line, &r.dims)?;
            r.tickets.push((number, r.opening.unwrap_or(0), r.closing.unwrap_or(0)));
        }
    }
    // 汇总前登记各项目、部门原户，避免只剩首行或只剩客户名。
    let mut id_sets: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for r in &h_rows {
        ensure!(!cancelled(), "已取消计算");
        let unit = units.unit_of(&r.code, &r.dims, &r.party, &r.main, r.year);
        id_sets.entry((r.code.clone(), unit)).or_default()
            .insert(party_identity_of(&r.code, &r.dims, &r.party, &r.main, r.year));
    }
    let h_rows = sum_parallel_balances(h_rows)?;
    if evidence.until_year > sp / 100 {
        evidence.bridges = year_bridges(&h_rows, &dropped, &units, sp / 100, evidence.until_year, cancelled)?;
    }
    let dropped_scope: BTreeSet<String> = dropped.into_iter()
        .filter(|(_, year)| *year == sp / 100)
        .map(|(code, _)| code).collect();
    ensure!(!cancelled(), "已取消计算");
    let is_month_end = end_of_month(sp) == date;
    let prefer_close = at == AtPoint::End && is_month_end;
    let inv0 = month_first_day(sp);
    let upper_excl = if at == AtPoint::Start {
        date.to_owned()
    } else {
        next_day(date)
    };
    let seal = |v: i128| -> Result<i64> {
        i64::try_from(v).map_err(|_| anyhow::anyhow!("日初余额滚算超出金额上限"))
    };
    let mut notes: Vec<String> = Vec::new();
    notes.extend(units.conflict_notes().iter().cloned());
    for r in &h_rows {
        if r.ambiguous_subtotal && r.firstp <= sp && sp <= r.cover {
            let unit = units.unit_of(&r.code, &r.dims, &r.party, &r.main, r.year);
            let text = format!(
                "科目 {} 分户 {} 的辅助行金额与下级明细合计相等，但缺少原表小计角色依据，无法唯一判定是否为辅助小计；已保留该行金额并请核实原表行性质",
                r.code, unit
            );
            if !notes.contains(&text) {
                notes.push(text);
            }
        }
    }

    // 归并分组：科目控制数按原码；分户按 (原码, 归并后单位)。
    let mut code_rows: BTreeMap<String, Vec<&BalanceRow>> = BTreeMap::new();
    for r in &b_rows {
        ensure!(!cancelled(), "已取消计算");
        code_rows.entry(r.code.clone()).or_default().push(r);
    }
    let mut unit_rows: BTreeMap<(String, String), Vec<&BalanceRow>> = BTreeMap::new();
    for r in &h_rows {
        ensure!(!cancelled(), "已取消计算");
        let unit = units.unit_of(&r.code, &r.dims, &r.party, &r.main, r.year);
        unit_rows
            .entry((r.code.clone(), unit))
            .or_default()
            .push(r);
    }

    // 第一遍：为每组选锚点（尚未核验滚算的序时账）。
    let mut code_picks: Vec<(String, Pick)> = Vec::new();
    let mut unresolved: BTreeSet<String> = BTreeSet::new();
    for (code, rows) in &code_rows {
        ensure!(!cancelled(), "已取消计算");
        let inst = build_insts(rows);
        match pick_anchor(rows, &inst, sp, date, at, prefer_close, &mut notes) {
            Some(p) => code_picks.push((code.clone(), p)),
            None => {
                unresolved.insert(code.clone());
                evidence.details.push(format!("科目 {code} 在 {date} 缺少可核实的余额依据"));
            }
        }
    }
    let mut part_picks: Vec<(String, String, Pick)> = Vec::new();
    let mut unresolved_units: Vec<(String, String)> = Vec::new();
    for ((code, unit), rows) in &unit_rows {
        ensure!(!cancelled(), "已取消计算");
        let inst = build_insts(rows);
        match pick_anchor(rows, &inst, sp, date, at, prefer_close, &mut notes) {
            Some(p) => part_picks.push((code.clone(), unit.clone(), p)),
            None => {
                unresolved_units.push((code.clone(), unit.clone()));
                evidence.details.push(format!("分户 {code} {unit} 在 {date} 缺少可核实的余额依据"));
            }
        }
    }

    // 序时账读取范围：至少覆盖本月目标窗口；有滚算核对时延伸到覆盖期末。
    let mut lo = inv0.clone();
    let mut hi = upper_excl.clone();
    let mut each_pick = |p: &Pick| {
        if p.instant.as_str() < lo.as_str() {
            lo = p.instant.clone();
        }
        if upper_excl.as_str() > hi.as_str() {
            hi = upper_excl.clone();
        }
        if let PickKind::Rolling(checks) = &p.kind {
            for (start, end, _, _) in checks {
                if start.as_str() < lo.as_str() {
                    lo = start.clone();
                }
                if end.as_str() > hi.as_str() {
                    hi = end.clone();
                }
            }
        }
    };
    for (_, p) in &code_picks {
        each_pick(p);
    }
    for (_, _, p) in &part_picks {
        each_pick(p);
    }
    // 保障本月新户检测所需的当前月窗口也在读取范围内。
    if inv0.as_str() < lo.as_str() {
        lo = inv0.clone();
    }
    if upper_excl.as_str() > hi.as_str() {
        hi = upper_excl.clone();
    }
    let mut by_code: BTreeMap<String, Vec<(String, i128)>> = BTreeMap::new();
    let mut movements = BTreeMap::<_, Vec<(String, String, i128)>>::new();
    let mut by_unit: BTreeMap<(String, String), Vec<(String, i128)>> = BTreeMap::new();
    {
        let mut stmt = c.prepare(
            "SELECT code,coalesce(dr,0),coalesce(cr,0),coalesce(dims,''),coalesce(main,''),
             coalesce(party,''),coalesce(p,0),day,coalesce(src,0),coalesce(line,0) FROM entries
             WHERE k='J' AND day>=?1 AND day<?2 AND (coalesce(enabled,'1')<>'0')
             ORDER BY day,id",
        )?;
        let mut rs = stmt.query(rusqlite::params![lo, hi])?;
        while let Some(r) = rs.next()? {
            ensure!(!cancelled(), "已取消计算");
            let code = classify::code_text(&r.get::<_, String>(0)?);
            if !included(&code) {
                continue;
            }
            let dr: i64 = r.get(1)?;
            let cr: i64 = r.get(2)?;
            let dims: String = r.get(3)?;
            let main: String = r.get(4)?;
            let party: String = r.get(5)?;
            let p: i64 = r.get(6)?;
            let day: String = r.get(7)?;
            let unit = units.unit_of(&code, &dims, &party, &main, p / 100);
            id_sets
                .entry((code.clone(), unit.clone()))
                .or_default()
                .insert(party_identity_of(&code, &dims, &party, &main, p / 100));
            let net = dr as i128 - cr as i128;
            // 直接从分录分给各层原码，不再把已汇总的中间层向上加一次。
            for prefix in code_prefixes(&code) {
                if code_rows.contains_key(prefix) {
                    by_code.entry(prefix.to_owned()).or_default().push((day.clone(), net));
                }
            }
            if is_ticket(&code) {
                let (_, number) = ticket_fields(c, &mut bill_sources, r.get(8)?, r.get(9)?, &dims)?;
                movements.entry((code.clone(), unit.clone())).or_default().push((day.clone(), number, net));
            }
            by_unit
                .entry((code, unit))
                .or_default()
                .push((day, net));
        }
    }

    // 科目控制数。
    let mut controls: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for (code, p) in &code_picks {
        ensure!(!cancelled(), "已取消计算");
        let vals = by_code.get(code).map(Vec::as_slice).unwrap_or(&[]);
        let label = format!("科目 {code}");
        let Some(base) = finish_pick(p, vals, &label, date, &mut notes) else {
            unresolved.insert(code.clone());
            continue;
        };
        let v = base + sum_window(vals, &p.instant, &upper_excl);
        let v = seal(v)?;
        if p.instant < upper_excl {
            evidence.rolled.insert(code.clone());
        }
        let e = controls.entry(code.clone()).or_default();
        if v > 0 {
            e.0 = v;
        } else if v < 0 {
            e.1 = seal(-(v as i128))?;
        }
    }

    // 分户余额。
    let mut parts: BTreeMap<(String, String), i64> = BTreeMap::new();
    let mut bills = BTreeMap::new();
    let mut unnumbered_bill = false;
    let mut unknown_basis: BTreeSet<String> = dropped_scope.clone();
    for (code, unit, p) in &part_picks {
        ensure!(!cancelled(), "已取消计算");
        let key = (code.clone(), unit.clone());
        let vals = by_unit.get(&key).map(Vec::as_slice).unwrap_or(&[]);
        let label = format!("分户 {code} {unit}");
        let Some(base) = finish_pick(p, vals, &label, date, &mut notes) else {
            unknown_basis.insert(code.clone());
            continue;
        };
        let v = base + sum_window(vals, &p.instant, &upper_excl);
        let v = seal(v)?;
        if is_ticket(code) {
            let mut queue = Vec::new();
            // 同一时点可能兼有上期期末与本期期初，优先本期期初，不能重复带入。
            let rows = &unit_rows[&key];
            let anchor = rows.iter().find(|r| month_first_day(r.firstp) == p.instant && r.opening.map(i128::from) == Some(base))
                .map(|r| (r, true)).or_else(|| rows.iter().find(|r| next_day(&end_of_month(r.cover)) == p.instant
                    && r.closing.map(i128::from) == Some(base)).map(|r| (r, false)));
            if let Some((r, opening)) = anchor {
                for (number, op, cl) in &r.tickets {
                    queue.push((number.clone(), i128::from(if opening { *op } else { *cl })));
                }
            } else {
                queue.push((String::new(), base));
            }
            for (day, number, net) in movements.get(&key).into_iter().flatten() {
                if day < &p.instant || day >= &upper_excl {
                    continue;
                }
                // 锚点到起算日之间也要按号扣票，无号按原表顺序先进先出。
                let mut left = *net;
                if left < 0 {
                    unnumbered_bill |= number.is_empty();
                    for (id, balance) in &mut queue {
                        if *balance > 0 && (number.is_empty() || number == id) {
                            let used = (*balance).min(-left);
                            *balance -= used;
                            left += used;
                            if left == 0 {
                                break;
                            }
                        }
                    }
                    ensure!(left == 0 || number.is_empty(), "{unit}/{number} 指定票据余额不足，无法核销");
                }
                if left != 0 {
                    queue.push((number.clone(), left));
                }
            }
            let mut layers = BTreeMap::<String, i128>::new();
            for (id, amount) in queue {
                *layers.entry(id).or_default() += amount;
            }
            ensure!(layers.values().sum::<i128>() == i128::from(v), "期初票据与分户余额不符");
            bills.insert(key.clone(), layers);
        }
        *parts.entry(key).or_default() += v;
    }
    for (code, _unit) in &unresolved_units {
        unknown_basis.insert(code.clone());
    }

    // 只有没有本级辅助明细时才补本级直记。完整月末的控制数已含这些分录，
    // 但下级余额表不含本级直记，不能用父子差额倒推出本级发生。
    if at == AtPoint::End {
        for (key, net) in &evidence.direct {
            if !unit_rows.contains_key(key) && controls.contains_key(&key.0) && has_child(&key.0, &b_rows) {
                parts.insert(key.clone(), seal(*net)?);
            }
        }
    } else {
        for (key, vals) in &by_unit {
            if !has_child(&key.0, &b_rows) || unit_rows.contains_key(key) {
                continue;
            }
            if let Some((_, pick)) = code_picks.iter().find(|(c, _)| c == &key.0) {
                let net = sum_window(vals, &pick.instant, &upper_excl);
                if net != 0 && controls.contains_key(&key.0) {
                    parts.insert(key.clone(), seal(net)?);
                }
            }
        }
    }

    // 无辅助末级按原科目保留期初余额，截止核对另外从期初和分录还原。
    for (code, _rows) in &code_rows {
        ensure!(!cancelled(), "已取消计算");
        let covered = parts.keys().any(|(c, _)| {
            c == code || (c.len() > code.len() && c.starts_with(code.as_str()))
        });
        if covered || has_child(code, &b_rows) {
            continue;
        }
        if let Some((d, k)) = controls.get(code) {
            let net = (*d as i128) - (*k as i128);
            if net != 0 {
                let unit = units.unit_of(code, "", "", "", 0);
                parts.insert((code.clone(), unit.clone()), seal(net)?);
                id_sets
                    .entry((code.clone(), unit))
                    .or_default()
                    .insert(format!("无辅助原码:{code}"));
            }
        }
    }

    // 核平：自上而下按控制层级对照一次（顶层控制数对全部下级分户合计），
    // 不逐叶重复比对制造假缺口；缺口不摊到任何单位；
    // 没有可靠控制数时分户合计单列；取不出日初依据的科目明确列缺口（金额未知记 0）。
    let signed_of = |code: &str| -> Option<i128> {
        controls.get(code).map(|(d, k)| (*d as i128) - (*k as i128))
    };
    let is_controlled = |code: &str| -> bool {
        controls.keys().any(|k| {
            code == k.as_str() || (code.len() > k.len() && code.starts_with(k.as_str()))
        })
    };
    let mut top_codes: Vec<&String> = controls
        .keys()
        .filter(|k| {
            !controls.keys().any(|p| {
                k.len() > p.len() && k.starts_with(p.as_str())
            })
        })
        .collect();
    top_codes.sort();
    let pbc = part_by_code(&parts);
    let mut gaps: Vec<(String, i64)> = Vec::new();
    let mut reported: BTreeSet<String> = BTreeSet::new();
    for top in top_codes {
        ensure!(!cancelled(), "已取消计算");
        let sum: i128 = parts
            .iter()
            .filter(|((c, _), _)| {
                c == top.as_str() || (c.len() > top.len() && c.starts_with(top.as_str()))
            })
            .map(|(_, v)| *v as i128)
            .sum();
        if let Some(ctrl) = signed_of(top) {
            if sum != ctrl {
                gaps.push((top.clone(), seal(sum - ctrl)?));
                reported.insert(top.clone());
            }
        }
    }
    for (code, sum) in &pbc {
        if !is_controlled(code) && !reported.contains(code) {
            gaps.push((code.clone(), seal(*sum)?));
            reported.insert(code.clone());
        }
    }
    for code in &unresolved {
        if !controls.contains_key(code) && !pbc.contains_key(code) && !reported.contains(code) {
            gaps.push((code.clone(), 0));
            reported.insert(code.clone());
        }
    }
    // 月中新户：本月起算日前有发生但无余额依据，金额未知，明确列缺口（记 0）。
    if at == AtPoint::Start {
        for ((code, unit), vals) in &by_unit {
            if !has_window(vals, &inv0, &upper_excl) {
                continue;
            }
            if !parts.contains_key(&(code.clone(), unit.clone()))
                && !unit_rows.contains_key(&(code.clone(), unit.clone()))
            {
                unknown_basis.insert(code.clone());
                let net = sum_window(vals, &inv0, &upper_excl);
                notes.push(format!(
                    "分户 {code} {unit} 在 {date} 无余额依据，期初无法确定（此前发生净额 {}），已列缺口不计入日初",
                    fmt_i128(net)
                ));
            }
        }
    }
    for code in &dropped_scope {
        notes.push(format!(
            "科目 {code} 的辅助明细存在多组口径或未完整覆盖，整组未作为分户依据"
        ));
    }
    for code in &unknown_basis {
        if !reported.contains(code) {
            gaps.push((code.clone(), 0));
            reported.insert(code.clone());
        }
    }
    let identities = id_sets
        .into_iter()
        .map(|(k, set)| {
            let joined = set
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" | ");
            (k, joined)
        })
        .collect();
    if evidence.until_year == 0 {
        notes.extend(evidence.details.iter().cloned());
    }
    let day = DayOpen { controls, parts, gaps, identities, bills, unnumbered_bill };
    Ok((day, notes))
}

fn part_by_code(parts: &BTreeMap<(String, String), i64>) -> BTreeMap<String, i128> {
    let mut out: BTreeMap<String, i128> = BTreeMap::new();
    for ((code, _), v) in parts {
        *out.entry(code.clone()).or_default() += *v as i128;
    }
    out
}

/// 起算日零时的科目与分户余额。aliases 为账套有效归并（只读）。
#[cfg(test)]
pub fn day_open(
    c: &Connection,
    start_date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
) -> Result<DayOpen> {
    day_open_cancellable(c, start_date, aliases, &|| false)
}

#[cfg(test)]
pub fn day_open_cancellable(
    c: &Connection,
    start_date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
    cancelled: &dyn Fn() -> bool,
) -> Result<DayOpen> {
    Ok(day_balance_cancellable(c, start_date, aliases, AtPoint::Start, cancelled)?.0)
}

/// 日初余额与取数提示（月中新户无余额依据等缺口说明）。
#[cfg(test)]
pub fn day_open_notes(
    c: &Connection,
    start_date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
) -> Result<(DayOpen, Vec<String>)> {
    day_balance(c, start_date, aliases, AtPoint::Start)
}

#[cfg(test)]
pub fn day_open_notes_cancellable(
    c: &Connection,
    start_date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(DayOpen, Vec<String>)> {
    day_balance_cancellable(c, start_date, aliases, AtPoint::Start, cancelled)
}

pub fn day_open_notes_scoped(
    c: &Connection,
    start_date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
    scope: &[classify::ScopeItem],
    include_bills: bool,
) -> Result<(DayOpen, Vec<String>)> {
    day_balance_scoped(c, start_date, aliases, AtPoint::Start, scope, include_bills, &mut Evidence::default(), &|| false)
}

pub fn day_open_notes_scoped_cancellable(
    c: &Connection,
    start_date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
    scope: &[classify::ScopeItem],
    include_bills: bool,
    evidence: &mut Evidence,
    cancelled: &dyn Fn() -> bool,
) -> Result<(DayOpen, Vec<String>)> {
    day_balance_scoped(c, start_date, aliases, AtPoint::Start, scope, include_bills, evidence, cancelled)
}

/// 截止日收盘（当日全部分录后）的科目与分户余额；月末优先本月期末，
/// 不被下一年年初口径掩盖差异，供截止日控制数核对。
#[cfg(test)]
pub fn day_close(
    c: &Connection,
    date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
) -> Result<DayOpen> {
    Ok(day_balance(c, date, aliases, AtPoint::End)?.0)
}

#[cfg(test)]
pub fn day_close_cancellable(
    c: &Connection,
    date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
    cancelled: &dyn Fn() -> bool,
) -> Result<DayOpen> {
    Ok(day_balance_cancellable(c, date, aliases, AtPoint::End, cancelled)?.0)
}

/// 截止日收盘余额与取数提示（余额多值冲突、滚算不符、缺依据原因等独立说明）。
#[cfg(test)]
pub fn day_close_notes_cancellable(
    c: &Connection,
    date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(DayOpen, Vec<String>)> {
    day_balance_cancellable(c, date, aliases, AtPoint::End, cancelled)
}

pub fn day_close_notes_scoped_cancellable(
    c: &Connection,
    date: &str,
    aliases: &std::collections::HashMap<String, (String, String)>,
    scope: &[classify::ScopeItem],
    include_bills: bool,
    evidence: &mut Evidence,
    cancelled: &dyn Fn() -> bool,
) -> Result<(DayOpen, Vec<String>)> {
    day_balance_scoped(c, date, aliases, AtPoint::End, scope, include_bills, evidence, cancelled)
}

/// 账龄计算输入：日初分户 + 期间发生 + 设置。
pub struct Input {
    pub opening: Vec<OpeningRow>,
    pub journal: Vec<JournalRow>,
    pub evidence: Evidence,
    pub raw_movements: BTreeMap<(String, String), i128>,
    pub day_open: DayOpen,
    pub journal_names: BTreeMap<String, String>, // code → 最近出现的科目名
    /// 已接受并套用的受控期初分解（真实方向正金额），供期末勾稽区分原账与用户确认分解。
    pub decompositions: Vec<OpeningDecompApplied>,
    /// 取数与期初分配核对提示（不适用、未套用、月中新户缺口等）。
    pub notes: Vec<String>,
}

#[cfg(test)]
const CREDIT_CODES: [&str; 4] = ["2202", "2203", "2241", "2204"];

/// 默认起止日：最早年度 1 月 1 日日初，截止日为最后可用日。
pub fn default_dates(c: &Connection) -> Result<(String, String)> {
    let (min_year, maxp, last_day) = horizon(c)?;
    ensure!(min_year > 0, "账套尚未导入可用账表，无法确定起止日");
    let end = last_day.unwrap_or_else(|| end_of_month(maxp));
    Ok((format!("{min_year}-01-01"), end))
}

#[cfg(test)]
fn code_name(c: &Connection, code: &str) -> Result<String> {
    Ok(c.query_row(
        "SELECT coalesce(name,'') FROM entries WHERE k='J' AND code=? ORDER BY p DESC,id DESC LIMIT 1",
        [code],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()?
    .flatten()
    .unwrap_or_default())
}

/// 日初分户按八类归集为期初行；金额以 i128 累加后再收敛回 i64，避免中途截断。
fn opening_rows(
    c: &Connection,
    open: &DayOpen,
    include_bills: bool,
    scope: &[classify::ScopeItem],
    year: i64,
) -> Result<Vec<OpeningRow>> {
    opening_rows_cancellable(c, open, include_bills, scope, year, &|| false)
}

fn opening_rows_cancellable(
    c: &Connection,
    open: &DayOpen,
    include_bills: bool,
    scope: &[classify::ScopeItem],
    year: i64,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<OpeningRow>> {
    ensure!(!cancelled(), "已取消计算");
    let mut out = Vec::new();
    // 分户按原科目有序，同一科目只查一次名称。
    let mut last_code = None;
    let mut name = String::new();
    for ((code, unit), net) in &open.parts {
        ensure!(!cancelled(), "已取消计算");
        if last_code != Some(code) {
            name = name_of(c, code)?;
            last_code = Some(code);
        }
        let Some((cat, category, debit_side)) = route(code, &name, scope, include_bills) else {
            continue;
        };
        let temporary = !classify::temporary_name(&name, code).is_empty();
        let mut push = |bill: &str, amount: i128| -> Result<()> {
            let signed = if debit_side { amount } else { -amount };
            out.push(OpeningRow {
                original_code: code.clone(),
                original_name: name.clone(),
                code: cat.into(),
                category: category.into(),
                unit: unit.clone(),
                debit: super::money::seal(signed.max(0))?,
                credit: super::money::seal((-signed).max(0))?,
                buckets: vec![],
                temporary,
                bill: bill.into(),
                year,
            });
            Ok(())
        };
        if let Some(layers) = open.bills.get(&(code.clone(), unit.clone())) {
            for (bill, amount) in layers {
                if *amount != 0 {
                    push(bill, *amount)?;
                }
            }
        } else {
            push("", *net as i128)?;
        }
    }
    Ok(out)
}

/// 期初行的真实借贷方向金额 (借方正数, 贷方正数)。
/// OpeningRow 的 debit/credit 列按科目正常方向正数保存（进入核销时 flow 再折回一次）；
/// 对外核对、期初界面、期初分配与 Excel 统一使用本函数换算出的真实方向。
pub fn real_side(row: &OpeningRow) -> (i64, i64) {
    let debit_side = super::classify::CATEGORIES
        .iter()
        .find(|(name, code, _)| *code == row.code || *name == row.category)
        .map(|(_, _, d)| *d)
        .unwrap_or(true);
    let net: i128 = if debit_side {
        row.debit as i128 - row.credit as i128
    } else {
        row.credit as i128 - row.debit as i128
    };
    let abs = net.abs();
    let amt = i64::try_from(abs).unwrap_or(i64::MAX);
    if net > 0 {
        (amt, 0)
    } else if net < 0 {
        (0, amt)
    } else {
        (0, 0)
    }
}

/// 期初核对基准：H 表真实方向分户余额与 B 表按归集科目、真实方向汇总的控制数。
/// 缺口科目只说明分户合计与控制数不平，不自动补齐分户；补充分解须显式身份并核平控制数。
#[derive(Debug, Clone, Default)]
pub struct OpeningCheckState {
    /// (归集 code, 单位) → (借方余额, 贷方余额)
    pub book: BTreeMap<(String, String), (i64, i64)>,
    /// (归集 code, "debit"/"credit") → 余额表控制数
    pub controls: BTreeMap<(String, String), i64>,
    /// (归集 code, 单位) → 原账辅助身份（代码列可识别的原始身份）
    pub identities: BTreeMap<(String, String), Vec<String>>,
    /// 仅用于同一单位名对应多个原始分户（如手工构造的导入核对依据）：
    /// (归集 code, 单位, 原身份键) → (真实方向, 该身份余额)；真实账套按单位汇总时不拆分。
    pub identity_balances: BTreeMap<(String, String, String), (String, i64)>,
}

/// 用已取的归集期初行与底层日初（含控制数）构建核对基准；与模板、导入、分配、导出共用。
pub fn opening_check_state_of(
    c: &Connection,
    rows: &[OpeningRow],
    open: &DayOpen,
    include_bills: bool,
    scope: &[classify::ScopeItem],
) -> Result<OpeningCheckState> {
    let mut book = BTreeMap::new();
    let mut book_sides: BTreeMap<(String, String), i128> = BTreeMap::new();
    for r in rows {
        let (debit, credit) = real_side(r);
        if debit > 0 {
            *book_sides
                .entry((r.code.clone(), "debit".to_owned()))
                .or_default() += debit as i128;
        }
        if credit > 0 {
            *book_sides
                .entry((r.code.clone(), "credit".to_owned()))
                .or_default() += credit as i128;
        }
        let totals = book.entry((r.code.clone(), r.unit.clone())).or_insert((0i64, 0i64));
        totals.0 = super::money::seal(totals.0 as i128 + debit as i128)?;
        totals.1 = super::money::seal(totals.1 as i128 + credit as i128)?;
    }
    // 顶层控制数只取一次（父子科目同时存在不重复计），路由到归集科目后得到科目净额控制数。
    let mut top_codes: Vec<&String> = open
        .controls
        .keys()
        .filter(|k| !open.controls.keys().any(|p| k.len() > p.len() && k.starts_with(p.as_str())))
        .collect();
    top_codes.sort();
    let mut ctrl_net: BTreeMap<String, i128> = BTreeMap::new();
    for code in top_codes {
        let name = name_of(c, code)?;
        if classify::is_bill(code, &name) && !include_bills {
            continue;
        }
        let Some((cat, _, _)) = route(code, &name, scope, include_bills) else {
            continue;
        };
        let (d, k) = open.controls[code];
        *ctrl_net.entry(cat.to_owned()).or_default() += d as i128 - k as i128;
    }
    // 方向控制数：净额与控制数一致时按真实方向分户汇总（甲借乙贷各自方向）；
    // 净额有缺口时，把缺口按余额表净额方向落到该方向控制数（已知户不变），
    // 供显式身份分解行核平；不能凭空凑差额，也不能把反方向已知户的单边净额当方向合计。
    let mut codes: BTreeSet<String> = BTreeSet::new();
    codes.extend(book_sides.keys().map(|(code, _)| code.clone()));
    codes.extend(ctrl_net.keys().cloned());
    let mut controls = BTreeMap::new();
    for code in codes {
        let bd = book_sides
            .get(&(code.clone(), "debit".to_owned()))
            .copied()
            .unwrap_or(0);
        let bc = book_sides
            .get(&(code.clone(), "credit".to_owned()))
            .copied()
            .unwrap_or(0);
        let Some(&net_ctrl) = ctrl_net.get(&code) else {
            continue;
        };
        let net_book = bd - bc;
        let (cd, cc) = if net_book == net_ctrl {
            (bd, bc)
        } else if net_ctrl >= 0 {
            (net_ctrl + bc, bc)
        } else {
            (bd, -net_ctrl + bd)
        };
        if cd > 0 {
            controls.insert((code.clone(), "debit".to_owned()), super::money::seal(cd)?);
        }
        if cc > 0 {
            controls.insert((code, "credit".to_owned()), super::money::seal(cc)?);
        }
    }
    // 原账辅助身份：映射到归集科目，供保存/预览核验编码归属，不允许把户名、伪码或别户编码当身份。
    let mut ident_sets: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    let mut route_names: BTreeMap<String, String> = BTreeMap::new();
    for ((raw_code, unit), keys) in &open.identities {
        let raw_name = match route_names.get(raw_code) {
            Some(n) => n.clone(),
            None => {
                let n = name_of(c, raw_code)?;
                route_names.insert(raw_code.clone(), n.clone());
                n
            }
        };
        if classify::is_bill(raw_code, &raw_name) && !include_bills {
            continue;
        }
        let Some((cat, _, _)) = route(raw_code, &raw_name, scope, include_bills) else {
            continue;
        };
        let set = ident_sets.entry((cat.to_owned(), unit.clone())).or_default();
        for k in keys.split(" | ").map(str::trim).filter(|s| !s.is_empty()) {
            set.insert(k.to_owned());
        }
    }
    let identities = ident_sets
        .into_iter()
        .map(|(k, set)| (k, set.into_iter().collect::<Vec<_>>()))
        .collect();
    Ok(OpeningCheckState { book, controls, identities, identity_balances: BTreeMap::new() })
}

pub fn opening_check_state(
    c: &Connection,
    start_date: &str,
    include_bills: bool,
    scope: &[classify::ScopeItem],
    aliases: &std::collections::HashMap<String, (String, String)>,
) -> Result<OpeningCheckState> {
    let (rows, open) = opening_rows_and_open(c, start_date, include_bills, scope, aliases)?;
    opening_check_state_of(c, &rows, &open, include_bills, scope)
}

/// 原始辅助身份可接受的等价写法：完整“年度:维度原貌”、去掉年度前缀的“维度原貌”、
/// 去掉维度类别前缀的对象名，以及“年度#组合原貌”。只用于导入核对与分解判重，不另造身份。
pub fn identity_key_forms(key: &str) -> Vec<String> {
    let k = key.trim();
    let mut out = vec![k.to_owned()];
    if let Some((y, rest)) = k.split_once(':') {
        if !y.is_empty() && y.chars().all(|c| c.is_ascii_digit()) {
            out.push(rest.to_owned());
            if let Some((_, obj)) = rest.split_once(':') {
                out.push(obj.to_owned());
            }
        }
    }
    if let Some((y, rest)) = k.split_once('#') {
        if !y.is_empty() && y.chars().all(|c| c.is_ascii_digit()) {
            out.push(rest.to_owned());
        }
    }
    out
}

/// 两个客商身份写法是否等价：完整写法、去年份前缀、去维度类别后的对象名、
/// “年度#组合原貌”之间任一具体形式相同即同一身份；仅对象名相同但双方另有不同维度不算。
pub fn key_form_equiv(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if a == b {
        return true;
    }
    let fa = identity_key_forms(a);
    let fb = identity_key_forms(b);
    fa.iter().any(|x| {
        fb.iter().any(|y| {
            x == y && (x == a || x == b || x.contains(':') || x.contains('#'))
        })
    })
}

/// 客商编码可能以“ | ”并列多个原始身份，逐个比较等价写法。
pub fn party_keys_equivalent(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let sa: Vec<&str> = a.split(" | ").map(str::trim).filter(|x| !x.is_empty()).collect();
    let sb: Vec<&str> = b.split(" | ").map(str::trim).filter(|x| !x.is_empty()).collect();
    sa.iter().any(|x| sb.iter().any(|y| key_form_equiv(x, y)))
}

/// 受控期初分解候选行（归集科目、真实方向）。预览、保存、重算、期初视图与导出共用。
#[derive(Debug, Clone)]
pub struct OpeningCheckLine {
    pub label: String,
    pub raw_code: String,
    pub code: String,
    pub unit: String,
    pub direction: String,
    pub buckets: Vec<i64>,
    pub party_key: String,
    pub imported: bool,
    pub confirmed: bool,
}

#[derive(Debug, Clone, Default)]
pub struct OpeningCheckResult {
    pub accepted: Vec<bool>,
    pub reasons: Vec<Option<String>>,
    pub extra: Vec<bool>,
    pub extra_indices: Vec<usize>,
    pub decomposed_amounts: Vec<OpeningDecompApplied>,
}

/// 已接受并套用的受控期初分解（仅真实方向正金额，用于核平口径与期末勾稽）。
#[derive(Debug, Clone)]
pub struct OpeningDecompApplied {
    pub code: String,
    pub unit: String,
    pub direction: String,
    pub amount: i64,
}

/// 统一的期初分配与受控分解校验：逐行核对账面方向/分档合计，新增分户须明确填写
/// 客商编码（不得以户名代替）、用户明确确认、期初导入来源且有控制数；同一归集科目
/// 方向下新增分解须同码同户、同户同码，整组覆盖已知户并与控制数全部核平。
/// require_confirm=false 仅用于导入预览阶段（此时只校验编码填写、来源、判重与核平，
/// 保存时仍须用户明确确认）；其余调用一律 require_confirm=true。
pub fn check_opening_lines(
    state: &OpeningCheckState,
    bucket_count: usize,
    lines: &[OpeningCheckLine],
    require_confirm: bool,
    full_table: bool,
) -> Result<OpeningCheckResult> {
    let n = lines.len();
    let mut result = OpeningCheckResult {
        accepted: vec![false; n],
        reasons: vec![None; n],
        extra: vec![false; n],
        extra_indices: Vec::new(),
        decomposed_amounts: Vec::new(),
    };
    let mut sums: Vec<i128> = Vec::with_capacity(n);
    // 同一账面临界户可能由多张原始末级行汇总：先按账面目标汇总，再与账面余额核对。
    struct TargetInfo {
        balance: i64,
        lines: Vec<usize>,
        total: i128,
    }
    let mut target_map: BTreeMap<(String, String, String), TargetInfo> = BTreeMap::new();
    // 每行命中的原账身份键（同名多户时按身份区分，不误判重复）。
    let mut resolved: Vec<Option<String>> = vec![None; n];
    for (i, l) in lines.iter().enumerate() {
        let sum: i128 = l.buckets.iter().map(|&v| v as i128).sum();
        sums.push(sum);
        if l.direction != "debit" && l.direction != "credit" {
            result.reasons[i] = Some(format!("{}：方向“{}”无效（应为借或贷）", l.label, l.direction));
            continue;
        }
        if l.buckets.len() != bucket_count {
            result.reasons[i] = Some(format!(
                "{}：期初分配 {} {} 的分档列数（{}）与当前档位定义（{} 档）不符",
                l.label,
                l.code,
                l.unit,
                l.buckets.len(),
                bucket_count
            ));
            continue;
        }
        if l.buckets.iter().any(|v| *v < 0) {
            result.reasons[i] = Some(format!("{}：期初分配 {} {} 各档金额不能为负", l.label, l.code, l.unit));
            continue;
        }
        let book = state.book.get(&(l.code.clone(), l.unit.clone())).copied();
        if book.is_some_and(|(d, k)| d > 0 || k > 0) {
            // 已知分户：核对方向、原账身份归属与账面余额（同户多末级按组合计）。
            let keys: Vec<&String> = state
                .identity_balances
                .keys()
                .filter(|(c, u, _)| c == &l.code && u == &l.unit)
                .map(|(_, _, k)| k)
                .collect();
            let key = l.party_key.trim();
            let ib_hit = if !keys.is_empty() {
                if !key.is_empty() {
                    keys.iter().copied().find(|k| party_keys_equivalent(k, key))
                } else if keys.len() == 1 {
                    Some(keys[0])
                } else {
                    None
                }
            } else {
                None
            };
            let (bdir, bal, tkey) = match ib_hit {
                Some(k) => {
                    let (d, v) = state.identity_balances[&(l.code.clone(), l.unit.clone(), k.clone())].clone();
                    (d, v, k.clone())
                }
                None => {
                    let (d, k) = book.unwrap_or((0, 0));
                    let (dir, bal) = if d > 0 { ("debit", d) } else { ("credit", k) };
                    (dir.to_owned(), bal, String::new())
                }
            };
            if l.direction != bdir {
                result.reasons[i] = Some(format!(
                    "{}：期初分配 {} {} 方向为{}，与当前账面余额方向{}不符",
                    l.label,
                    l.code,
                    l.unit,
                    if l.direction == "debit" { "借" } else { "贷" },
                    if bdir == "debit" { "借" } else { "贷" }
                ));
            }
            // 原账身份可查时，明确填写的编码必须归属该户；别户编码或户名冒充定位拒绝。
            if result.reasons[i].is_none() && !key.is_empty() {
                let orig = state.identities.get(&(l.code.clone(), l.unit.clone()));
                let own_ok = orig.is_some_and(|ks| ks.iter().any(|k| party_keys_equivalent(k, key)));
                if !own_ok {
                    let other_unit = state
                        .identities
                        .iter()
                        .find(|((c, u), ks)| {
                            c == &l.code
                                && u != &l.unit
                                && ks.iter().any(|k| party_keys_equivalent(k, key))
                        })
                        .map(|((_, u), _)| u.clone());
                    if let Some(ou) = other_unit {
                        result.reasons[i] = Some(format!(
                            "{}：客商编码 {} 对应往来单位 {}，与填写的往来单位 {} 不一致（户名与编码交叉），定位拒绝",
                            l.label, key, ou, l.unit
                        ));
                    } else if key == l.unit.trim() {
                        result.reasons[i] = Some(format!(
                            "{}：{} {} 补充分户编码不能以户名“{}”代替身份编码",
                            l.label, l.code, l.unit, key
                        ));
                    } else if orig.is_some_and(|ks| !ks.is_empty()) {
                        result.reasons[i] = Some(format!(
                            "{}：客商编码 {} 与科目 {} 单位 {} 的原账身份不一致，定位拒绝",
                            l.label, key, l.code, l.unit
                        ));
                    }
                }
            }
            if result.reasons[i].is_none() {
                resolved[i] = Some(tkey.clone());
                let tk = (l.code.clone(), l.unit.clone(), tkey);
                let e = target_map.entry(tk.clone()).or_insert_with(|| TargetInfo {
                    balance: bal,
                    lines: Vec::new(),
                    total: 0,
                });
                e.total += sum;
                e.lines.push(i);
            }
        } else if book.is_some() {
            result.reasons[i] = Some(format!(
                "{}：期初分配 {} {} 当前账面余额为零，未套用",
                l.label, l.code, l.unit
            ));
        } else {
            result.extra[i] = true;
            let key = l.party_key.trim();
            if key.is_empty() {
                result.reasons[i] = Some(format!(
                    "{}：{} {} 日初余额中无对应分户，补充分解行须显式确认身份（客商编码或原辅助身份）",
                    l.label, l.code, l.unit
                ));
            } else if key == l.unit.trim() {
                result.reasons[i] = Some(format!(
                    "{}：{} {} 补充分解行须明确填写客商编码，不能以户名“{}”代替身份编码",
                    l.label, l.code, l.unit, l.unit
                ));
            } else if !l.imported {
                result.reasons[i] = Some(format!(
                    "{}：{} {} 非期初导入整表分解不得新增分户",
                    l.label, l.code, l.unit
                ));
            } else if sum <= 0 {
                result.reasons[i] = Some(format!(
                    "{}：{} {} 期初分解金额无效（须为正数）",
                    l.label, l.code, l.unit
                ));
            } else if !state.controls.contains_key(&(l.code.clone(), l.direction.clone())) {
                result.reasons[i] = Some(format!(
                    "{}：{} {} 缺少余额表控制数，不能用导入表补充分户，不能自动凑差额",
                    l.label, l.code, l.unit
                ));
            } else if require_confirm && !l.confirmed {
                result.reasons[i] = Some(format!(
                    "{}：{} {} 补充分解行须用户明确确认身份（confirmed=true）",
                    l.label, l.code, l.unit
                ));
            } else if let Some(ou) = state
                .identities
                .iter()
                .find(|((c, u), ks)| {
                    c == &l.code
                        && u != &l.unit
                        && ks.iter().any(|k| party_keys_equivalent(k, key))
                })
                .map(|((_, u), _)| u.clone())
            {
                result.reasons[i] = Some(format!(
                    "{}：同码不同户：补充分户编码 {} 已被原账分户 {} 使用，不能用于新户 {}",
                    l.label, key, ou, l.unit
                ));
            }
        }
    }
    for info in target_map.values() {
        if info.total != info.balance as i128 {
            for &i in &info.lines {
                if result.reasons[i].is_none() {
                    result.reasons[i] = Some(format!(
                        "{}：期初分配 {} {} 分档合计 {} 与当前账面余额 {} 不平（不符）",
                        lines[i].label,
                        lines[i].code,
                        lines[i].unit,
                        fmt_i128(info.total),
                        fmt_i128(info.balance as i128)
                    ));
                }
            }
        }
    }
    let mut groups: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (i, l) in lines.iter().enumerate() {
        groups.entry((l.code.clone(), l.direction.clone())).or_default().push(i);
    }
    for ((code, dir), idxs) in &groups {
        let dir_text = if dir == "debit" { "借" } else { "贷" };
        let extras: Vec<usize> = idxs.iter().copied().filter(|&i| result.extra[i]).collect();
        let non_extras: Vec<usize> = idxs.iter().copied().filter(|&i| !result.extra[i]).collect();
        // 同户同原码重复提交（预览多末级不同原码允许归并）。
        for a in 0..non_extras.len() {
            for b in (a + 1)..non_extras.len() {
                let (i, j) = (non_extras[a], non_extras[b]);
                if lines[i].unit == lines[j].unit
                    && lines[i].raw_code == lines[j].raw_code
                    && resolved[i] == resolved[j]
                    && result.reasons[i].is_none()
                    && result.reasons[j].is_none()
                {
                    let msg = format!(
                        "{} 与 {} 重复（同科目、单位、方向、原始科目码）",
                        lines[i].label, lines[j].label
                    );
                    result.reasons[i] = Some(msg.clone());
                    result.reasons[j] = Some(msg);
                }
            }
        }
        if extras.is_empty() {
            if full_table {
                let control = state.controls.get(&(code.clone(), dir.clone())).copied();
                let mut group_err: Option<String> = if control.is_none() {
                    Some(format!("科目 {code} 方向 {dir_text} 缺少余额表控制数，无法核对总额"))
                } else {
                    None
                };
                if group_err.is_none() {
                    for ((bcode, unit), (d, k)) in &state.book {
                        if bcode != code {
                            continue;
                        }
                        let side = if *d > 0 {
                            "debit"
                        } else if *k > 0 {
                            "credit"
                        } else {
                            continue;
                        };
                        if side == dir && !idxs.iter().any(|&i| lines[i].unit == *unit) {
                            group_err = Some(format!(
                                "漏户：日初分户缺少导入行，科目 {code} 单位 {unit}，不能只导入一部分"
                            ));
                            break;
                        }
                    }
                }
                if group_err.is_none() {
                    let total: i128 = idxs.iter().map(|&i| sums[i]).sum();
                    let ctrl = control.unwrap_or(0) as i128;
                    if total != ctrl {
                        group_err = Some(format!(
                            "科目 {code} 方向 {dir_text} 导入合计 {} 与余额表控制数 {} 不一致（差 {}）",
                            fmt_i128(total),
                            fmt_i128(ctrl),
                            fmt_i128(total - ctrl)
                        ));
                    }
                }
                if let Some(err) = group_err {
                    // 已有行级差异时保留具体行证据，不用整组汇总覆盖其他行。
                    if idxs.iter().all(|&i| result.reasons[i].is_none()) {
                        for &i in idxs {
                            result.reasons[i] = Some(format!("{}：{err}", lines[i].label));
                        }
                    }
                }
            }
            for &i in &non_extras {
                if result.reasons[i].is_none() {
                    result.accepted[i] = true;
                }
            }
            continue;
        }
        // 同一归集科目方向下新增分解：同码不同户或同户不同码都定位拒绝。
        for a in 0..extras.len() {
            for b in (a + 1)..extras.len() {
                let (i, j) = (extras[a], extras[b]);
                let (li, lj) = (&lines[i], &lines[j]);
                let (ki, kj) = (li.party_key.trim(), lj.party_key.trim());
                if ki.is_empty() || kj.is_empty() {
                    continue;
                }
                if party_keys_equivalent(ki, kj) {
                    if li.unit == lj.unit {
                        if li.raw_code == lj.raw_code {
                            let msg = format!(
                                "{} 与 {} 重复（同科目、单位、方向、客商编码）",
                                li.label, lj.label
                            );
                            result.reasons[i] = Some(msg.clone());
                            result.reasons[j] = Some(msg);
                        }
                    } else {
                        let msg = format!(
                            "同码不同户：补充分户编码 {} 同时对应往来单位 {}（{}）与 {}（{}），不能共用同一身份编码",
                            ki, li.unit, li.label, lj.unit, lj.label
                        );
                        result.reasons[i] = Some(msg.clone());
                        result.reasons[j] = Some(msg);
                    }
                } else if li.unit == lj.unit {
                    let msg = format!(
                        "同户不同码：补充分户 {} 在科目 {} 方向 {} 填写了不同客商编码 {}（{}）与 {}（{}），须核对",
                        li.unit,
                        code,
                        dir_text,
                        ki,
                        li.label,
                        kj,
                        lj.label
                    );
                    result.reasons[i] = Some(msg.clone());
                    result.reasons[j] = Some(msg);
                }
            }
        }
        let control = state.controls.get(&(code.clone(), dir.clone())).copied();
        let mut group_err: Option<String> = if control.is_none() {
            Some(format!(
                "科目 {code} 方向 {dir_text} 缺少余额表控制数，不能用导入表补充分户，不能自动凑差额"
            ))
        } else {
            None
        };
        if group_err.is_none() {
            if let Some(bad) = idxs.iter().find(|&&i| result.reasons[i].is_some()) {
                group_err = Some(format!(
                    "同组期初分解未通过：{}",
                    result.reasons[*bad].as_deref().unwrap_or("")
                ));
            }
        }
        if group_err.is_none() {
            for ((bcode, unit), (d, k)) in &state.book {
                if bcode != code {
                    continue;
                }
                let side = if *d > 0 {
                    "debit"
                } else if *k > 0 {
                    "credit"
                } else {
                    continue;
                };
                if side == dir && !idxs.iter().any(|&i| lines[i].unit == *unit) {
                    group_err = Some(format!("漏户：缺少已知分户 科目 {code} 单位 {unit}"));
                    break;
                }
            }
        }
        if group_err.is_none() {
            let total: i128 = idxs.iter().map(|&i| sums[i]).sum();
            let ctrl = control.unwrap_or(0) as i128;
            if total != ctrl {
                group_err = Some(format!(
                    "导入合计 {} 与余额表控制数 {} 不一致（差 {}）",
                    fmt_i128(total),
                    fmt_i128(ctrl),
                    fmt_i128(total - ctrl)
                ));
            }
        }
        if let Some(err) = group_err {
            for &i in &extras {
                if result.reasons[i].is_none() {
                    result.reasons[i] = Some(format!("{}：{err}", lines[i].label));
                }
            }
        } else {
            for &i in &extras {
                result.accepted[i] = true;
                result.extra_indices.push(i);
                let sum = super::money::seal(sums[i])?;
                result.decomposed_amounts.push(OpeningDecompApplied {
                    code: code.clone(),
                    unit: lines[i].unit.clone(),
                    direction: dir.clone(),
                    amount: sum,
                });
            }
        }
        for &i in &non_extras {
            if result.reasons[i].is_none() {
                result.accepted[i] = true;
            }
        }
    }
    Ok(result)
}

/// 期初分户合计（含已接受并套用的受控分解行）与余额表控制数，按（归集科目、真实方向）
/// 统一给出；调用方据此判断缺口与是否必须预览，不把分解当原账。
pub fn opening_effective_sides(
    state: &OpeningCheckState,
    decomposed: &[OpeningDecompApplied],
) -> Result<BTreeMap<(String, String), (i64, i64)>> {
    let mut book: BTreeMap<(String, String), i128> = BTreeMap::new();
    for ((code, _unit), (d, k)) in &state.book {
        if *d > 0 {
            *book.entry((code.clone(), "debit".to_owned())).or_default() += *d as i128;
        }
        if *k > 0 {
            *book.entry((code.clone(), "credit".to_owned())).or_default() += *k as i128;
        }
    }
    for x in decomposed {
        *book
            .entry((x.code.clone(), x.direction.clone()))
            .or_default() += x.amount as i128;
    }
    let mut keys: BTreeSet<(String, String)> = BTreeSet::new();
    keys.extend(book.keys().cloned());
    keys.extend(state.controls.keys().cloned());
    let mut out = BTreeMap::new();
    for key in keys {
        let b = super::money::seal(book.get(&key).copied().unwrap_or(0))?;
        let ctrl = state.controls.get(&key).copied().unwrap_or(0);
        out.insert(key, (b, ctrl));
    }
    Ok(out)
}

/// 当前起算日按八类归集后的日初分户行与底层日初（含控制数、缺口）。
/// 模板预填、导入核对、结果导出来源与期初分配核对共用这一份口径。
pub fn opening_rows_and_open(
    c: &Connection,
    start_date: &str,
    include_bills: bool,
    scope: &[classify::ScopeItem],
    aliases: &std::collections::HashMap<String, (String, String)>,
) -> Result<(Vec<OpeningRow>, DayOpen)> {
    let (open, _) = day_open_notes_scoped(c, start_date, aliases, scope, include_bills)?;
    let year = period_of(start_date)? / 100;
    let rows = opening_rows(c, &open, include_bills, scope, year)?;
    // 期初设置与模板仍按归集科目、客商汇总，分层只用于核销。
    let mut grouped = BTreeMap::new();
    for r in rows {
        let total = grouped.entry((r.code.clone(), r.unit.clone())).or_insert_with(|| {
            OpeningRow { debit: 0, credit: 0, ..r.clone() }
        });
        total.debit = super::money::seal(total.debit as i128 + r.debit as i128)?;
        total.credit = super::money::seal(total.credit as i128 + r.credit as i128)?;
    }
    Ok((grouped.into_values().collect(), open))
}

/// 当前起算日的归集期初余额（归集 code, 单位）→ (借方余额, 贷方余额)，供期初分配核对。
/// 借贷为真实方向：应收贷余、应付借余都列在相反方向，供界面/导入按方向提交、按方向核平。
#[cfg(test)]
pub fn opening_balances(
    c: &Connection,
    start_date: &str,
    include_bills: bool,
    scope: &[classify::ScopeItem],
    aliases: &std::collections::HashMap<String, (String, String)>,
) -> Result<BTreeMap<(String, String), (i64, i64)>> {
    let (rows, _) = opening_rows_and_open(c, start_date, include_bills, scope, aliases)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let side = real_side(&r);
            ((r.code, r.unit), side)
        })
        .collect())
}

/// 构建完整输入。allocations 为用户期初分配（按归集 code+unit+账面方向匹配指定档）。
#[cfg(test)]
pub fn build(
    c: &Connection,
    start_date: &str,
    cutoff_date: &str,
    limits: &[i64],
    include_bills: bool,
    scope: &[classify::ScopeItem],
    allocations: &[super::input::Allocation],
) -> Result<Input> {
    build_cancellable(
        c,
        start_date,
        cutoff_date,
        limits,
        include_bills,
        scope,
        allocations,
        &|| false,
    )
}

// 票据列不在标准分录中。每张涉及票据的原表只解压一次，仅保留明确且唯一的两列。
fn bill_columns(c: &Connection, src: i64) -> Result<Vec<(String, String)>> {
    let (sheet, card) = crate::importer::raw(c, src)?;
    let column = |names: &[&str]| {
        let mut cols = card.labels.iter().enumerate().filter(|(_, v)| names.contains(&v.trim()));
        let index = cols.next()?.0;
        cols.next().is_none().then_some(index)
    };
    let kind = column(&["票据类型", "票据种类"]);
    let number = column(&["票据号", "票据号码", "票据编号"]);
    if kind.is_none() && number.is_none() {
        return Ok(Vec::new());
    }
    Ok(sheet.rows.iter().map(|row| {
        let cell = |i: Option<usize>| i.and_then(|j| row.get(j)).map(|s| s.trim().to_owned()).unwrap_or_default();
        (cell(kind), cell(number))
    }).collect())
}

fn ticket_fields(
    c: &Connection,
    cache: &mut BTreeMap<i64, Vec<(String, String)>>,
    src: i64,
    line: i64,
    dims: &str,
) -> Result<(String, String)> {
    let (kind, mut number) = if src > 0 && line > 0 {
        if let std::collections::btree_map::Entry::Vacant(e) = cache.entry(src) {
            e.insert(bill_columns(c, src)?);
        }
        cache[&src].get(line as usize - 1).cloned().unwrap_or_default()
    } else {
        Default::default()
    };
    for part in crate::importer::dims::parts(dims) {
        let part = crate::importer::dims::decode(part);
        if let Some(("票据号" | "票据号码" | "票据编号", id)) = part.split_once(':') {
            let id = id.trim();
            if !id.is_empty() {
                ensure!(number.is_empty() || number == id, "票据号与辅助维度不一致，请核实原表");
                number = id.to_owned();
            }
        }
    }
    Ok((kind, number))
}

pub fn build_cancellable(
    c: &Connection,
    start_date: &str,
    cutoff_date: &str,
    limits: &[i64],
    include_bills: bool,
    scope: &[classify::ScopeItem],
    allocations: &[super::input::Allocation],
    cancelled: &dyn Fn() -> bool,
) -> Result<Input> {
    ensure!(!cancelled(), "已取消计算");
    super::input::valid_date(start_date)?;
    super::input::valid_date(cutoff_date)?;
    ensure!(start_date <= cutoff_date, "起算日晚于截止日");
    let band_count = limits.len() + 1;
    let (aliases, invalid_aliases) = crate::analysis::active_aliases(c)?;
    let aliases: std::collections::HashMap<_, _> = aliases.into_iter().collect();
    let sp = period_of(start_date)?;
    let mut evidence = Evidence { until_year: period_of(cutoff_date)? / 100, ..Default::default() };
    let (open, mut notes) =
        day_open_notes_scoped_cancellable(c, start_date, &aliases, scope, include_bills, &mut evidence, cancelled)?;
    if !invalid_aliases.is_empty() {
        let deps = super::BasisDeps::collect_checked(c, include_bills, scope, cancelled)?;
        let raw = super::raw_alias_rows(c)?;
        let count = invalid_aliases.iter().filter(|&&index| {
            raw.get(index - 1).is_some_and(|row| deps.aliases.contains(row))
        }).count();
        if count > 0 {
            notes.insert(0, format!("有 {count} 条客商归并规则无效或相互冲突，未套用，相关分户保留原始维度"));
        }
    }
    let units = Units::load_cancellable(c, aliases.clone(), scope, include_bills, cancelled)?;

    // 日初分户 → OpeningRow（按八类归集；金额按借正贷负与科目方向核对）。
    // 票据开关同样控制期初：未纳入票据时票据分户不建期初层。
    let mut opening = opening_rows_cancellable(c, &open, include_bills, scope, sp / 100, cancelled)?;

    // 期初分配统一校验：已知户按账面方向/分档合计，新增分解户须显式编码、用户确认、
    // 期初导入来源、有控制数且整组覆盖已知户并与控制数核平；与预览/保存/导出共用同一校验。
    let fmt128 = |v: i128| -> String {
        i64::try_from(v)
            .map(super::money::fmt)
            .unwrap_or_else(|_| v.to_string())
    };
    let state = opening_check_state_of(c, &opening, &open, include_bills, scope)?;
    let mut routed_of: Vec<String> = Vec::with_capacity(allocations.len());
    let mut lines: Vec<OpeningCheckLine> = Vec::with_capacity(allocations.len());
    for a in allocations {
        ensure!(!cancelled(), "已取消计算");
        let name = name_of(c, &a.code).unwrap_or_default();
        let routed = route(&a.code, &name, scope, include_bills)
            .map(|x| x.0.to_owned())
            .unwrap_or_else(|| a.code.clone());
        routed_of.push(routed.clone());
        let imported = matches!(a.source.trim(), "导入" | "期初导入")
            || !a.file.trim().is_empty()
            || !a.sheet.trim().is_empty();
        lines.push(OpeningCheckLine {
            label: format!("期初分配 {} {}", a.code, a.unit),
            raw_code: a.code.clone(),
            code: routed,
            unit: a.unit.clone(),
            direction: a.direction.clone(),
            buckets: a.buckets.clone(),
            party_key: a.party_key.clone(),
            imported,
            confirmed: a.confirmed,
        });
    }
    let check = check_opening_lines(&state, band_count, &lines, true, false)?;
    let mut extra_rows: Vec<OpeningRow> = Vec::new();
    let mut decompositions: Vec<OpeningDecompApplied> = Vec::new();
    for (i, a) in allocations.iter().enumerate() {
        ensure!(!cancelled(), "已取消计算");
        if !check.accepted[i] {
            if let Some(why) = &check.reasons[i] {
                if check.extra[i] {
                    notes.push(format!(
                        "期初分配 {} {} 在起算日 {} 无对应分户余额，未套用：{}",
                        a.code, a.unit, start_date, why
                    ));
                } else {
                    notes.push(why.clone());
                }
            }
            continue;
        }
        if !check.extra[i] {
            // 同户分末级指定时只分给对应原码；整户指定时按原码、票号顺序分用各档。
            let separate = allocations.iter().enumerate().any(|(j, other)| {
                i != j && check.accepted[j] && !check.extra[j] && routed_of[i] == routed_of[j]
                    && a.unit == other.unit && a.direction == other.direction
            });
            let mut remaining = a.buckets.clone();
            for row in opening.iter_mut().filter(|r| {
                r.code == routed_of[i] && r.unit == a.unit && (!separate || r.original_code == a.code)
            }) {
                let (d, k) = real_side(row);
                let mut left = if a.direction == "debit" { d } else { k };
                if left == 0 {
                    continue;
                }
                row.buckets = remaining.iter_mut().map(|available| {
                    let used = left.min(*available);
                    left -= used;
                    *available -= used;
                    used
                }).collect();
                ensure!(left == 0, "期初分配与原科目余额不符");
            }
            ensure!(remaining.iter().all(|v| *v == 0), "期初分配存在未匹配余额");
            continue;
        }
        // 受控分解行转为期初行（按科目正常方向折算一次，进入核销后还原真实方向）。
        let a_name = name_of(c, &a.code).unwrap_or_default();
        let (cat_name, debit_side) = route(&a.code, &a_name, scope, include_bills)
            .map(|x| (x.1.to_owned(), x.2))
            .unwrap_or((String::new(), true));
        let sum = super::money::seal(a.buckets.iter().map(|&v| v as i128).sum())?;
        let normal_side = (a.direction.as_str() == "debit") == debit_side;
        let (debit, credit) = if normal_side { (sum, 0) } else { (0, sum) };
        extra_rows.push(OpeningRow {
            original_code: a.code.clone(),
            original_name: a_name.clone(),
            code: routed_of[i].clone(),
            category: cat_name,
            unit: a.unit.clone(),
            debit,
            credit,
            buckets: a.buckets.clone(),
            temporary: !classify::temporary_name(&a_name, &a.code).is_empty(),
            bill: String::new(),
            year: sp / 100,
        });
        let ctrl = state
            .controls
            .get(&(routed_of[i].clone(), a.direction.clone()))
            .copied()
            .unwrap_or(0);
        notes.push(format!(
            "期初分解 {} {}（显式身份 {}）依据 {}/{} 第{}行，合计 {} 与余额表控制数 {} 核平已套用",
            a.code,
            a.unit,
            a.party_key.trim(),
            if a.file.is_empty() { "（未记文件）" } else { a.file.as_str() },
            if a.sheet.is_empty() { "（未记表名）" } else { a.sheet.as_str() },
            a.row,
            fmt128(sum as i128),
            super::money::fmt(ctrl)
        ));
        decompositions.push(OpeningDecompApplied {
            code: routed_of[i].clone(),
            unit: a.unit.clone(),
            direction: a.direction.clone(),
            amount: sum,
        });
    }
    opening.extend(extra_rows);
    // 已接受并经控制数核平的受控期初分解户：起算缺辅助依据已由用户确认分解补足，
    // 不再按“缺少可核实期初依据”永久阻断；其他缺依据分户仍保留提示。
    for d in &decompositions {
        let prefix = format!(
            "分户 {} {} 在 {} 缺少可核实的余额依据",
            d.code, d.unit, start_date
        );
        evidence.details.retain(|n| !n.starts_with(&prefix));
    }

    // 序时账：装入日初余额后，处理起算日至截止日两端在内的有效分录。
    // 未提供日期的分录已在日初前置报错，不会静默丢行。
    let mut journal = Vec::new();
    let mut raw_movements = BTreeMap::new();
    let mut bill_sources = BTreeMap::new();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut stmt = c.prepare(
        "SELECT id,day,coalesce(word,''),coalesce(no,''),coalesce(v,''),code,coalesce(name,''),
         coalesce(memo,''),coalesce(dr,0),coalesce(cr,0),coalesce(dims,''),coalesce(main,''),
         coalesce(party,''),p,coalesce(src,0),coalesce(line,0)
         FROM entries WHERE k='J' AND day>=?1 AND day<=?2 AND (coalesce(enabled,'1')<>'0')
         ORDER BY day,id",
    )?;
    let mut rows = stmt.query(rusqlite::params![start_date, cutoff_date])?;
    while let Some(r) = rows.next()? {
        ensure!(!cancelled(), "已取消计算");
        let id: i64 = r.get(0)?;
        let day: String = r.get(1)?;
        let word: String = r.get(2)?;
        let no: String = r.get(3)?;
        let v: String = r.get(4)?;
        let code = classify::code_text(&r.get::<_, String>(5)?);
        let name: String = r.get(6)?;
        let memo: String = r.get(7)?;
        let dr: i64 = r.get(8)?;
        let cr: i64 = r.get(9)?;
        let dims: String = r.get(10)?;
        let main: String = r.get(11)?;
        let party: String = r.get(12)?;
        let p: i64 = r.get(13)?;
        let src: i64 = r.get(14)?;
        names.insert(code.clone(), name.clone());
        if classify::is_bill(&code, &name) && !include_bills {
            continue;
        }
        let Some((cat_code, cat, _debit_side)) = route(&code, &name, scope, include_bills) else {
            continue;
        };
        let unit = units.unit_of(&code, &dims, &party, &main, p / 100);
        *raw_movements.entry((code.clone(), unit.clone())).or_default() += dr as i128 - cr as i128;
        let line: i64 = r.get(15)?;
        let (bill_type, bill) = if cat_code == classify::BILL_CODE {
            ticket_fields(c, &mut bill_sources, src, line, &dims)?
        } else {
            Default::default()
        };
        journal.push(JournalRow {
            original_code: code.clone(),
            original_name: name.clone(),
            code: cat_code.to_owned(),
            category: cat.to_owned(),
            unit,
            date: day,
            debit: dr,
            credit: cr,
            memo,
            voucher: v,
            word,
            no,
            src,
            line: id,
            id,
            temporary: !classify::temporary_name(&name, &code).is_empty(),
            bill_type,
            bill,
            year: p / 100,
        });
    }
    Ok(Input { opening, journal, evidence, raw_movements, day_open: open, journal_names: names, decompositions, notes })
}

/// 对外日初预览 JSON（不落库、不计算核销）。
#[cfg(test)]
pub fn preview_json(c: &Connection, start_date: &str) -> Result<Value> {
    preview_json_scoped(c, start_date, &[], false)
}

/// 按本次科目范围与票据开关预览日初，与计算期初保持同一口径。
#[cfg(test)]
pub fn preview_json_scoped(
    c: &Connection,
    start_date: &str,
    scope: &[classify::ScopeItem],
    include_bills: bool,
) -> Result<Value> {
    let (aliases, invalid_aliases) = crate::analysis::active_aliases(c)?;
    let aliases: std::collections::HashMap<_, _> = aliases.into_iter().collect();
    let (open, mut notes) =
        day_balance_scoped(c, start_date, &aliases, AtPoint::Start, scope, include_bills, &mut Evidence::default(), &|| false)?;
    if !invalid_aliases.is_empty() {
        notes.insert(
            0,
            format!(
                "有 {} 条客商归并规则无效或相互冲突，未套用，相关分户保留原始维度",
                invalid_aliases.len()
            ),
        );
    }
    let parts: Vec<Value> = open
        .parts
        .iter()
        .map(|((code, unit), v)| json!({"code": code, "unit": unit, "net": super::money::fmt(*v)}))
        .collect();
    let controls: Vec<Value> = open
        .controls
        .iter()
        .map(|(code, (d, k))| {
            json!({"code": code, "debit": super::money::fmt(*d), "credit": super::money::fmt(*k)})
        })
        .collect();
    // 缺口注明性质：金额未知为缺日初依据；无控制数的分户合计待核实。
    let gaps: Vec<Value> = open
        .gaps
        .iter()
        .map(|(code, g)| {
            let has_ctrl = open.controls.contains_key(code)
                || open
                    .controls
                    .keys()
                    .any(|k| code.len() > k.len() && code.starts_with(k.as_str()));
            let note = if *g == 0 {
                "有分户或科目缺日初余额依据（缺月、缺期、多组或未完整覆盖），金额未知"
            } else if has_ctrl {
                ""
            } else {
                "无科目控制数，分户合计待核实"
            };
            json!({"code": code, "gap": super::money::fmt(*g), "note": note})
        })
        .collect();
    Ok(json!({
        "startDate": start_date,
        "parts": parts,
        "controls": controls,
        "gaps": gaps,
        "notes": notes,
    }))
}

#[cfg(test)]
#[path = "取数测试.rs"]
mod 取数测试;
