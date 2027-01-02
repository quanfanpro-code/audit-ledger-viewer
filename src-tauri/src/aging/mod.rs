// 账龄分析模块 — 超级小账套 2.2.0。
//
// 一套 Rust 计算引擎，桌面与 CLI 共用：calculate 只读试算与 publish_calculated 发布保存分离；
// 人工输入（设置、期初分配、核实判断）独立保存，导入原账只清结果不抹人工依据。
//
// ## 对外接口（供 workspace 与后台 CLI 调用）
//
// * `aging::calculate(c:&Connection, a:&Value) -> Result<Value>`
//   只读试算，不写任何表。a 可带 startDate/cutoffDate（YYYY-MM-DD）、cutoffDates（多个
//   截止日数组，各自排除未来证据，单日字段与列表二选一）、limitsDays（分档上限数组，
//   末档自动不封顶）、includeBills（应收票据开关）、subjectScope（非标一级科目纳入声明）。
//   缺省时读已保存设置，再缺省用默认起止日。返回完整载荷（header/results/records/
//   pending/reclass/offsets/reconcile/warnings），带 header、resultId 与 trial=true 标识，
//   可在同组步骤内经 aging::query 的 source=trial 查询；多个截止日时另有 sections 数组。
// * `aging::publish_calculated(c:&mut Connection, a:&Value, out:&Value) -> Result<Value>`
//   桌面“计算账龄”的第二步：先在主锁外 calculate，再带 out 进本函数，仅复核提交，
//   不重算。事务内复查输入修订、导入历史、依据摘要与启动时结果编号，替换保存整份
//   当前结果；失败不产生半份结果。
// * `aging::publish(c:&Connection…) -> Result<Value>`
//   calculate + publish_calculated 的组合入口（联调与测试便捷路径）。
// * `aging::query(c:&Connection, a:&Value) -> Result<Value>`
//   全部视图分派：status（默认起止日、规则、已存设置、完成时间、预览与待核实）、
//   reviews（候选＋人工记录）、opening（当前起算日期初）在 mod.rs 实现；
//   subjects/parties/sources/reconcile 由 query 模块提供。a["source"] ∈ saved（默认）/
//   trial（需同请求 a["trial"] 载荷）；已保存结果含多个截止日时按 a["cutoffDate"] 取段。
//   保存读核对 a["resultId"]，旧编号、跨账编号一律拒绝。明细分页 index 从 0 起、
//   每页 512 行，金额一律精确十进制字符串，科目编码保留前导零。
// * `aging::clear(c:&Connection) -> Result<()>`
//   仅清 kind='账龄' 的全部结果，供导入事务在共用提交点调用；人工输入不受影响。
// * `aging::save_settings(c,&Value)` / `aging::save_review(c,&Value)` / `aging::save_allocations(c,&Value)`
//   保存设置（含期初分配，适配前端部分字段，元的十进制字符串与借/贷方向）、人工判断
//   （从当前候选或最近判断还原证据）或分配：同一事务内清空当前账龄结果并递增输入
//   修订号，防止晚到任务回写；任何字段无效时整体不生效。
// * `aging::day_open_preview(c,&Value)`：日初余额预览（含科目控制数与分户缺口）。
//
// ## 结果 JSON 结构（results 数组元素）
//
// `{code,name,unit,direction,opening,debit,credit,closing,entries,buckets,negative,
//   opening_buckets,opening_date,origin_start}`，金额为万分之一元整数（serde 外层 JSON
// 传输时统一转十进制字符串由查询层处理）。entries 元素：`{source,source_date,amount,days,
//   bucket,reclassified_from,reclassification_total,bill_note,continuity_parts,
//   continuity_origin,continuity_pending}`；bucket=-1 表示负余额单列。
//
// ## 模块划分
//
// money 金额精度 · buckets 分档 · engine FIFO 内核 · classify 科目识别 ·
// data 取数与日初 · flow 暂估/转科目/转户识别与承接链 · bills 应收与票据互转计划 ·
// offset 重分类与对抵 · input 人工输入 · store 结果存储 · query 查询视图 ·
// excel 期初模板/导入预览/工作簿导出（Excel 分工提供）。

pub mod bills;
pub mod buckets;
pub mod classify;
pub mod data;
pub mod engine;
pub mod excel;
pub mod flow;
pub mod input;
pub mod money;
pub mod offset;
pub mod query;
pub mod store;

use anyhow::{ensure, Result};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

// 输入修订号与分配可用性核对经 mod 层暴露，供联调测试与查账通道读取。
#[cfg(test)]
pub use input::{allocation_check, revision};

/// 某科目在本次计算条件下是否实际纳入账龄取数：内置八类按名称/编码识别；
/// 票据仅在票据开关开启时参与（与 data::build 跳过票据一致）；非标一级按声明范围纳入。
pub(crate) fn is_aging_code_for(
    code: &str,
    name: &str,
    scope: &[classify::ScopeItem],
    include_bills: bool,
) -> bool {
    route_code(code, name, scope, include_bills).is_some()
}

/// 科目是否属于账龄纳入范围（含已声明纳入的非标一级科目与票据）。
#[cfg(test)]
pub(crate) fn is_aging_code(code: &str, name: &str, scope: &[classify::ScopeItem]) -> bool {
    is_aging_code_for(code, name, scope, true)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct BasisObject {
    year: i64,
    kind: String,
    code: String,
    name: String,
}

/// 结果发布时固定的计算依据依赖快照：结果实际涉及的科目规则取值、实际参与的分户
/// 对象与相关归并原始规则。读取、状态与设置保存只校验这份快照，不重扫明细表。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct BasisDeps {
    rules: Vec<(String, String)>,
    objects: Vec<BasisObject>,
    aliases: Vec<Value>,
    book: String,
}

fn config_rule(c: &Connection, code: &str) -> Result<String> {
    Ok(c.query_row(
        "SELECT value FROM config WHERE key=?",
        [format!("rule:{code}")],
        |r| r.get::<_, String>(0),
    )
    .optional()?
    .unwrap_or_default())
}

fn raw_alias_rows(c: &Connection) -> Result<Vec<Value>> {
    let raw = crate::db::setting(c, "财务分析")?;
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let prefs: Value = serde_json::from_str(&raw)?;
    Ok(prefs["aliases"].as_array().cloned().unwrap_or_default())
}

fn part_identity(part: &str) -> Option<(String, String, String)> {
    let (kind, obj) = part.split_once(':')?;
    if !["客户", "供应商", "往来", "客商", "单位"]
        .iter()
        .any(|w| kind.contains(w))
    {
        return None;
    }
    let (code, name) = obj
        .split_once(' ')
        .or_else(|| obj.split_once(['|', '_', '-']))
        .filter(|(s, _)| s.is_ascii() && !s.is_empty())
        .unwrap_or(("", obj));
    Some((kind.to_owned(), code.to_owned(), name.trim().to_owned()))
}

fn alias_row_applies(row: &Value, obj: &BasisObject) -> bool {
    let code = row["code"].as_str().unwrap_or("");
    let name = row["name"].as_str().unwrap_or("");
    let key_match = if !code.is_empty() {
        code == obj.code
    } else if !name.is_empty() {
        name == obj.name
    } else {
        false
    };
    if !key_match {
        return false;
    }
    let year = row["year"].as_i64().unwrap_or(0);
    let kind = row["type"].as_str().unwrap_or("");
    (year == 0 || year == obj.year) && (kind.is_empty() || kind == obj.kind)
}

fn alias_dependency_rows(rows: &[Value], objects: &[BasisObject]) -> Vec<Value> {
    let mut ids = std::collections::BTreeSet::new();
    for row in rows {
        if objects.iter().any(|obj| alias_row_applies(row, obj)) {
            if let Some(id) = row["id"].as_str() {
                ids.insert(id.to_owned());
            }
        }
    }
    let mut out: Vec<Value> = rows
        .iter()
        .filter(|row| {
            row["id"].as_str().is_some_and(|id| ids.contains(id))
                || objects.iter().any(|obj| alias_row_applies(row, obj))
        })
        .cloned()
        .collect();
    out.sort_by_key(|v| v.to_string());
    out
}

impl BasisDeps {
    /// 只在发起计算/发布保存时收集一次：按结果实际票据开关与科目范围过滤，
    /// 不把未参与计算的票据行、范围外科目规则或仅存于这些行的客商纳入依据。
    #[cfg(test)]
    pub(crate) fn collect(
        c: &Connection,
        include_bills: bool,
        scope: &[classify::ScopeItem],
    ) -> Result<Self> {
        Self::collect_checked(c, include_bills, scope, &|| false)
    }

    pub(crate) fn collect_checked(
        c: &Connection,
        include_bills: bool,
        scope: &[classify::ScopeItem],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self> {
        ensure!(!cancelled(), "已取消计算");
        let mut objects: std::collections::BTreeSet<BasisObject> =
            std::collections::BTreeSet::new();
        let mut codes: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        if c.table_exists(None, "entries")? {
            let mut stmt = c.prepare(
                "SELECT DISTINCT p/100,code,coalesce(name,''),coalesce(dims,''),
                 coalesce(party,''),coalesce(main,'')
                 FROM entries WHERE k IN ('J','H','B','A') AND dims!=''",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                ensure!(!cancelled(), "已取消计算");
                let year: i64 = r.get(0)?;
                let code: String = r.get(1)?;
                let name: String = r.get(2)?;
                if !is_aging_code_for(&code, &name, scope, include_bills) {
                    continue;
                }
                codes.insert(code.clone(), name.clone());
                let dims: String = r.get(3)?;
                let party: String = r.get(4)?;
                let main: String = r.get(5)?;
                let Some(id) = data::party_of(&dims, &party, &main, year) else {
                    continue;
                };
                let Some((year_text, part)) = id.key.split_once(':') else {
                    continue;
                };
                if year_text.parse::<i64>().is_err() {
                    continue;
                }
                let Some((kind, obj_code, obj_name)) = part_identity(part) else {
                    continue;
                };
                objects.insert(BasisObject {
                    year,
                    kind,
                    code: obj_code,
                    name: obj_name,
                });
            }
        }
        let mut rules = Vec::with_capacity(codes.len());
        for code in codes.keys() {
            rules.push((code.clone(), config_rule(c, code)?));
        }
        let objects: Vec<BasisObject> = objects.into_iter().collect();
        let aliases = if objects.is_empty() {
            Vec::new()
        } else {
            alias_dependency_rows(&raw_alias_rows(c)?, &objects)
        };
        Ok(Self {
            rules,
            objects,
            book: if aliases.is_empty() {
                String::new()
            } else {
                crate::db::setting(c, "账簿")?
            },
            aliases,
        })
    }

    pub(crate) fn digest_with(&self, history: i64, revision: i64) -> Result<String> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let text = serde_json::to_string(&(store::VERSION, history, revision, self))?;
        text.len().hash(&mut h);
        text.hash(&mut h);
        Ok(format!("{:016x}", h.finish()))
    }

    /// 校验这份快照对应当前库内配置：只读依赖到的规则键与相关归并原始规则，
    /// 不扫描明细表、不调用全表 DISTINCT 归并目录。
    pub(crate) fn validate(&self, c: &Connection) -> Result<bool> {
        for (code, expected) in &self.rules {
            if config_rule(c, code)? != *expected {
                return Ok(false);
            }
        }
        if !self.objects.is_empty() {
            let rows = alias_dependency_rows(&raw_alias_rows(c)?, &self.objects);
            if rows != self.aliases {
                return Ok(false);
            }
        }
        if !self.aliases.is_empty() && crate::db::setting(c, "账簿")? != self.book {
            return Ok(false);
        }
        Ok(true)
    }
}

/// 按结果实际条件（票据开关与科目范围）汇总依据依赖并计算摘要。
#[cfg(test)]
pub(crate) fn basis_digest_for(
    c: &Connection,
    include_bills: bool,
    scope: &[classify::ScopeItem],
) -> Result<String> {
    let deps = BasisDeps::collect(c, include_bills, scope)?;
    deps.digest_with(history_of(c)?, input::revision(c)?)
}

/// 兼容入口：按当前保存设置的条件计算依据摘要（试算/发布主路径使用明确条件重载）。
#[cfg(test)]
pub fn basis_digest(c: &Connection) -> Result<String> {
    let saved = input::settings(c)?;
    let bills = saved.as_ref().map(|s| s.include_bills).unwrap_or(false);
    let scope = saved
        .as_ref()
        .map(|s| s.subject_scope.clone())
        .unwrap_or_default();
    basis_digest_for(c, bills, &scope)
}

/// 保存原设置前记录账龄结果是否存在；从未保存过账龄结果时直接跳过，不建表、不扫账。
pub(crate) fn basis_before_change(
    c: &Connection,
) -> Result<Option<std::result::Result<String, String>>> {
    if !crate::db::saved::aging_present(c)? {
        return Ok(None);
    }
    Ok(Some(Ok("present".to_owned())))
}

/// 保存设置/归并后的账龄同步：只按当前结果的依赖快照校验实际依据是否变化，
/// 变化才清结果；清理异常单独返回错误供报警，不影响原设置保存本身；
/// 清理失败的残留因历史/输入/依赖不符始终不可读。
pub(crate) fn sync_after_setting_change(
    c: &Connection,
    before: Option<std::result::Result<String, String>>,
) -> Result<bool> {
    let Some(before) = before else {
        return Ok(false);
    };
    match before {
        Ok(_) => match store::stale(c) {
            Ok(false) => Ok(false),
            Ok(true) => {
                crate::db::saved::aging_clear_isolated(c)?;
                input::clear_pending_snapshot(c)?;
                Ok(true)
            }
            Err(e) => {
                let _ = crate::db::saved::aging_clear_isolated(c);
                anyhow::bail!("账龄计算依据无法核对，旧结果已停用：{e:#}");
            }
        },
        Err(e) => {
            let _ = crate::db::saved::aging_clear_isolated(c);
            anyhow::bail!("原账龄依据无法核对，旧结果已清空：{e}");
        }
    }
}

pub(crate) fn history_of(c: &Connection) -> Result<i64> {
    Ok(c.query_row("SELECT coalesce(max(id),0) FROM history", [], |r| r.get(0))?)
}

fn parse_date(text: &str) -> Result<()> {
    input::valid_date(text).map(|_| ())
}

/// 4.2.3 日期边界：起算日不得早于账套最早年度年初，截止日不得晚于最晚可用年度年末。
fn ensure_available_range(c: &Connection, start: &str, cutoffs: &[String]) -> Result<()> {
    let Some((low, high)) = data::available_range(c)? else {
        return Ok(());
    };
    ensure!(
        start >= low.as_str(),
        "起算日 {start} 超出可用范围（{low} 至 {high}），最早可用日 {low}"
    );
    ensure!(
        start <= high.as_str(),
        "起算日 {start} 超出可用范围（{low} 至 {high}），最晚可用日 {high}"
    );
    for d in cutoffs {
        ensure!(
            d.as_str() <= high.as_str(),
            "截止日 {d} 超出可用范围（{low} 至 {high}），最晚可用日 {high}"
        );
    }
    Ok(())
}

/// 起算日与截止日列表：显式传入 > 已存设置 > 默认；单日字段与列表二选一且不得矛盾。
fn resolve_dates(
    c: &Connection,
    a: &Value,
    saved: Option<&input::Settings>,
) -> Result<(String, Vec<String>)> {
    let defaults = data::default_dates(c).ok();
    let start = a["startDate"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| saved.map(|s| s.start_date.clone()))
        .or_else(|| defaults.as_ref().map(|d| d.0.clone()))
        .unwrap_or_default();
    ensure!(!start.is_empty(), "账套尚未导入序时账，无法确定起算日");
    parse_date(&start)?;
    let has_single = matches!(a.get("cutoffDate"), Some(v) if !v.is_null());
    let has_list = matches!(a.get("cutoffDates"), Some(v) if !v.is_null());
    ensure!(
        !(has_single && has_list),
        "cutoffDate 与 cutoffDates 只能二选一"
    );
    let single = match a.get("cutoffDate") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let s = s.trim();
            (!s.is_empty()).then(|| s.to_owned())
        }
        Some(_) => anyhow::bail!("cutoffDate 须为 YYYY-MM-DD 日期"),
    };
    let list: Option<Vec<String>> = match a.get("cutoffDates") {
        None | Some(Value::Null) => None,
        Some(Value::Array(v)) => {
            ensure!(!v.is_empty(), "cutoffDates 不能为空");
            Some(
                v.iter()
                    .map(|x| {
                        x.as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .ok_or_else(|| anyhow::anyhow!("cutoffDates 须为 YYYY-MM-DD 日期数组"))
                    })
                    .collect::<Result<Vec<String>>>()?,
            )
        }
        Some(_) => anyhow::bail!("cutoffDates 须为 YYYY-MM-DD 日期数组"),
    };
    let cutoffs = match (single, list) {
        (Some(d), None) => vec![d],
        (None, Some(l)) => l,
        (None, None) => saved
            .map(|s| vec![s.cutoff_date.clone()])
            .or_else(|| defaults.map(|d| vec![d.1]))
            .unwrap_or_default(),
        (Some(_), Some(_)) => anyhow::bail!("cutoffDate 与 cutoffDates 只能二选一"),
    };
    ensure!(!cutoffs.is_empty(), "账套尚未导入序时账，无法确定截止日");
    for d in &cutoffs {
        parse_date(d)?;
        ensure!(*d >= start, "起算日 {start} 晚于截止日 {d}");
    }
    let mut seen = std::collections::BTreeSet::new();
    for d in &cutoffs {
        ensure!(seen.insert(d.as_str()), "cutoffDates 不得重复（{d}）");
    }
    ensure_available_range(c, &start, &cutoffs)?;
    Ok((start, cutoffs))
}

fn resolve_limits(a: &Value, saved: Option<&input::Settings>) -> Result<Vec<i64>> {
    Ok(a["limitsDays"]
        .as_array()
        .map(|v| {
            v.iter()
                .map(|x| x.as_i64().ok_or_else(|| anyhow::anyhow!("分档上限必须是天数")))
                .collect::<Result<Vec<i64>>>()
        })
        .transpose()?
        .unwrap_or_else(|| {
            saved
                .map(|s| s.limits_days.clone())
                .unwrap_or_else(|| buckets::DEFAULT_LIMITS.to_vec())
        }))
}

fn resolve_scope(a: &Value, saved: Option<&input::Settings>) -> Result<Vec<classify::ScopeItem>> {
    Ok(a["subjectScope"]
        .as_array()
        .map(|v| {
            v.iter()
                .map(|x| serde_json::from_value::<classify::ScopeItem>(x.clone()))
                .collect::<std::result::Result<Vec<_>, _>>()
        })
        .transpose()?
        .unwrap_or_else(|| saved.map(|s| s.subject_scope.clone()).unwrap_or_default()))
}

fn opening_source(start: &str, saved: Option<&input::Settings>) -> String {
    let has_alloc = start.len() == 10;
    match saved {
        Some(_) if has_alloc => "指定日期".to_owned(),
        _ => "默认起算".to_owned(),
    }
}

/// 载荷阻塞项（期初未套用、证据失效、勾稽缺口等）：存在阻塞项时结果为预览，
/// 不得作为正式结果导出；待核实候选另按 pending 判断。
pub(crate) fn payload_blockers(p: &store::Payload) -> Vec<String> {
    p.reconcile["blockers"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn payload_preview(p: &store::Payload) -> bool {
    !p.pending.is_empty() || !payload_blockers(p).is_empty()
}

/// 按本次试算条件核对期初分配：起算日、分档定义、纳入范围均与已保存规则一致时，
/// 复用 input::allocation_check 的逐户核平结果；试算条件不同或尚未保存规则时一律
/// 不套用并列出原因，随结果警告与预览拦截，不能悄悄按默认 0 天重算。
fn resolve_allocations(
    c: &Connection,
    start: &str,
    limits: &[i64],
    scope: &[classify::ScopeItem],
    saved: Option<&input::Settings>,
) -> Result<(Vec<input::Allocation>, Vec<String>)> {
    let (raw, _) = input::allocations_raw(c)?;
    if raw.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let Some(s) = saved else {
        let (_, notes) = input::allocation_check(c)?;
        return Ok((Vec::new(), notes));
    };
    let mut changed = Vec::new();
    if s.start_date != start {
        changed.push(format!("起算日由 {} 改为 {}", s.start_date, start));
    }
    if s.limits_days != limits {
        changed.push("分档定义与已保存规则不同".to_owned());
    }
    if serde_json::to_value(&s.subject_scope)? != serde_json::to_value(scope)? {
        changed.push("纳入科目范围与已保存规则不同".to_owned());
    }
    if !changed.is_empty() {
        return Ok((
            Vec::new(),
            vec![format!(
                "本次计算条件（{}）与期初分档保存时不同，期初分配未套用",
                changed.join("，")
            )],
        ));
    }
    // 期初分配保存后原账余额可能变化（重导、改科目归属等），逐户核平后才套用。
    input::allocation_check(c)
}

/// 试算（只读）：不建表、不写结果、不更新完成时间与核实记录。
/// 载荷带 header、resultId 与 trial 标识，可在同组步骤内查询；多个截止日逐个
/// 排除未来证据分别计算，返回 sections 数组，仍只是一次试算。
#[cfg(test)]
pub fn calculate(c: &Connection, a: &Value) -> Result<Value> {
    calculate_cancellable(c, a, &|| false)
}

/// 试算结果：真实类型载荷与发布、查询所需附加信息。
/// 桌面计算直接交给发布，查询直接取用，不再整包转 JSON 再解析。
#[derive(Clone)]
pub struct Calculated {
    pub(crate) start_date: String,
    pub(crate) cutoff_dates: Vec<String>,
    pub(crate) limits_days: Vec<i64>,
    pub(crate) include_bills: bool,
    pub(crate) scope: Vec<classify::ScopeItem>,
    pub(crate) opening_source: String,
    pub(crate) result_id: String,
    pub(crate) basis: String,
    pub(crate) base_result_id: Option<String>,
    pub(crate) allocations: Vec<input::Allocation>,
    pub(crate) deps: BasisDeps,
    pub(crate) sections: Vec<store::Payload>,
}

impl Calculated {
    #[cfg(test)]
    fn section_json(&self, p: &store::Payload) -> Result<Value> {
        let h = p
            .header
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
        let pending_amount: i64 =
            money::seal(p.pending.iter().map(|d| d.amount as i128).sum())?;
        let preview = payload_preview(p);
        let mut out = serde_json::to_value(p)?;
        out["startDate"] = json!(self.start_date);
        out["cutoffDate"] = json!(h.cutoff_date);
        out["limitsDays"] = json!(self.limits_days);
        out["includeBills"] = json!(self.include_bills);
        out["subjectScope"] = json!(self.scope);
        out["preview"] = json!(preview);
        out["exportable"] = json!(!preview);
        out["openingSource"] = json!(self.opening_source);
        out["pendingAmount"] = json!(money::fmt(pending_amount));
        out["resultId"] = json!(self.result_id);
        out["trial"] = json!(true);
        out["basis"] = json!(self.basis);
        out["basisDeps"] = serde_json::to_value(&self.deps)?;
        out["baseResultId"] = json!(self.base_result_id);
        out["openingAllocations"] = serde_json::to_value(&self.allocations)?;
        Ok(out)
    }

    /// 完整试算载荷 JSON：兼容外部调用、导出与联调测试按需取用。
    #[cfg(test)]
    pub fn to_json(&self) -> Result<Value> {
        let first = self
            .sections
            .first()
            .ok_or_else(|| anyhow::anyhow!("试算载荷没有结果段"))?;
        let mut out = self.section_json(first)?;
        if self.sections.len() > 1 {
            out["cutoffDates"] = json!(self.cutoff_dates);
            let mut list = Vec::with_capacity(self.sections.len());
            let mut preview_all = false;
            for p in &self.sections {
                preview_all |= payload_preview(p) || p.header.as_ref().is_some_and(|h| h.preview);
                list.push(self.section_json(p)?);
            }
            out["preview"] = json!(preview_all);
            out["exportable"] = json!(!preview_all);
            out["sections"] = Value::Array(list);
        }
        Ok(out)
    }

    /// CLI 试算步骤的对外摘要：只序列化头信息与标量，不复制明细大数组。
    pub fn summary_json(&self) -> Result<Value> {
        let first = self
            .sections
            .first()
            .ok_or_else(|| anyhow::anyhow!("试算载荷没有结果段"))?;
        let h = first
            .header
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
        let pending_amount: i64 =
            money::seal(first.pending.iter().map(|d| d.amount as i128).sum())?;
        let preview = payload_preview(first);
        let mut out = Map::new();
        out.insert("header".into(), serde_json::to_value(h)?);
        out.insert("warnings".into(), json!(first.warnings));
        out.insert("startDate".into(), json!(self.start_date));
        out.insert("cutoffDate".into(), json!(h.cutoff_date));
        out.insert("limitsDays".into(), json!(self.limits_days));
        out.insert("includeBills".into(), json!(self.include_bills));
        out.insert("subjectScope".into(), json!(self.scope));
        out.insert("preview".into(), json!(preview));
        out.insert("exportable".into(), json!(!preview));
        out.insert("openingSource".into(), json!(self.opening_source));
        out.insert("pendingAmount".into(), json!(money::fmt(pending_amount)));
        out.insert("resultId".into(), json!(self.result_id));
        out.insert("trial".into(), json!(true));
        out.insert("basis".into(), json!(self.basis));
        out.insert("basisDeps".into(), serde_json::to_value(&self.deps)?);
        out.insert("baseResultId".into(), json!(self.base_result_id));
        out.insert("openingAllocations".into(), json!(self.allocations));
        if self.sections.len() > 1 {
            let mut preview_all = false;
            let mut uniq: BTreeMap<&str, i64> = BTreeMap::new();
            let mut secs: Vec<Value> = Vec::new();
            for p in &self.sections {
                let h = p
                    .header
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
                let sec_preview = h.preview || payload_preview(p);
                preview_all |= sec_preview;
                for d in &p.pending {
                    uniq.insert(d.id.as_str(), d.amount);
                }
                let amt = money::seal(p.pending.iter().map(|d| d.amount as i128).sum())?;
                secs.push(json!({
                    "cutoffDate": h.cutoff_date,
                    "rows": h.rows,
                    "pendingCount": p.pending.len(),
                    "pendingAmount": money::fmt(amt),
                    "preview": sec_preview,
                    "exportable": !sec_preview,
                }));
            }
            let total_amt = money::seal(uniq.values().map(|v| *v as i128).sum())?;
            out.insert("cutoffDates".into(), json!(self.cutoff_dates));
            out.insert("sections".into(), json!(secs));
            out.insert("preview".into(), json!(preview_all));
            out.insert("exportable".into(), json!(!preview_all));
            out.insert("pendingCount".into(), json!(uniq.len()));
            out.insert("pendingAmount".into(), json!(money::fmt(total_amt)));
        }
        Ok(Value::Object(out))
    }

    /// 从完整试算 JSON 解析为真实类型载荷（兼容接口与历史测试路径），校验格式与分段一致性。
    #[cfg(test)]
    pub fn from_json(_a: &Value, out: &Value) -> Result<Self> {
        ensure!(
            out["trial"].as_bool().unwrap_or(false),
            "试算载荷缺少 trial 标识，拒绝保存"
        );
        check_trial_header(out)?;
        let basis = out["basis"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("试算载荷缺少依据摘要，请重新计算"))?
            .to_owned();
        let dates: Vec<String> = match out["cutoffDates"].as_array() {
            Some(l) if !l.is_empty() => l
                .iter()
                .map(|x| x.as_str().unwrap_or_default().to_owned())
                .collect(),
            _ => vec![out["cutoffDate"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("试算载荷缺少截止日"))?
                .to_owned()],
        };
        // 拆段：单截止日取载荷本身；多截止日取 sections（各自带截止日结果头）。
        let mut sections: Vec<store::Payload> = Vec::new();
        match out["sections"].as_array() {
            Some(list) if !list.is_empty() => {
                for s in list {
                    let p: store::Payload = serde_json::from_value(s.clone())?;
                    if p.header.is_none() {
                        anyhow::bail!("试算段缺少结果头");
                    }
                    sections.push(p);
                }
            }
            _ => {
                let p: store::Payload = serde_json::from_value(out.clone())?;
                if p.header.is_none() {
                    anyhow::bail!("试算载荷缺少结果头");
                }
                sections.push(p);
            }
        }
        ensure!(
            sections.len() == dates.len()
                && sections
                    .iter()
                    .zip(&dates)
                    .all(|(p, want)| p.header.as_ref().is_some_and(|h| &h.cutoff_date == want)),
            "试算段与截止日列表不一致"
        );
        let base_value = out
            .get("baseResultId")
            .ok_or_else(|| anyhow::anyhow!("试算载荷缺少启动时结果编号，请重新计算"))?;
        let base_result_id: Option<String> = match base_value {
            Value::Null => None,
            Value::String(s) if s.is_empty() => None,
            Value::String(s) => Some(s.clone()),
            _ => anyhow::bail!("试算载荷的启动时结果编号格式无效"),
        };
        let deps: BasisDeps = out
            .get("basisDeps")
            .filter(|v| !v.is_null())
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("试算载荷缺少计算依据快照，请重新计算"))
            .and_then(|v| serde_json::from_value(v).map_err(Into::into))?;
        let allocations: Vec<input::Allocation> = out
            .get("openingAllocations")
            .filter(|v| !v.is_null())
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        let scope: Vec<classify::ScopeItem> = match out.get("subjectScope") {
            Some(v) if !v.is_null() => serde_json::from_value(v.clone())?,
            _ => sections[0]
                .header
                .as_ref()
                .map(|h| h.scope.clone())
                .unwrap_or_default(),
        };
        let first = sections[0].header.as_ref().unwrap();
        let limits: Vec<i64> = match out["limitsDays"].as_array() {
            Some(list) => list.iter().filter_map(Value::as_i64).collect(),
            None => first.limits_days.clone(),
        };
        Ok(Self {
            start_date: out["startDate"].as_str().unwrap_or("").to_owned(),
            cutoff_dates: dates,
            limits_days: limits,
            include_bills: out["includeBills"].as_bool().unwrap_or(first.include_bills),
            scope,
            opening_source: out["openingSource"].as_str().unwrap_or("默认起算").to_owned(),
            result_id: out["resultId"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| first.id.clone()),
            basis,
            base_result_id,
            allocations,
            deps,
            sections,
        })
    }
}

/// 可协作取消的试算：在取数、核销回放、分档汇总等真实耗时阶段之间检查取消标记，
/// 取消即退出并释放只读快照，不产生结果。桌面任务与 CLI 共用同一套计算逻辑。
#[cfg(test)]
pub fn calculate_cancellable(c: &Connection, a: &Value, cancelled: &dyn Fn() -> bool) -> Result<Value> {
    calculate_typed_cancellable(c, a, cancelled)?.to_json()
}

/// 真实类型试算结果：桌面直接交给发布，CLI 摘要与查询直接取用。
pub fn calculate_typed_cancellable(
    c: &Connection,
    a: &Value,
    cancelled: &dyn Fn() -> bool,
) -> Result<Calculated> {
    let check = || -> Result<()> {
        ensure!(!cancelled(), "已取消计算");
        Ok(())
    };
    check()?;
    let saved = input::settings(c)?;
    let (start, cutoffs) = resolve_dates(c, a, saved.as_ref())?;
    let limits = resolve_limits(a, saved.as_ref())?;
    buckets::Buckets::from_limits(&limits)?;
    let bills = a["includeBills"]
        .as_bool()
        .or_else(|| saved.as_ref().map(|s| s.include_bills))
        .unwrap_or(false);
    let scope = resolve_scope(a, saved.as_ref())?;
    // 启动时结果编号：发布时据此拒绝晚到覆盖，两个窗口不能互相覆盖。
    let base_result = store::read_header(c).ok().flatten().map(|h| h.id);
    // 期初分配只在本次条件与保存时一致且逐户核平后套用。
    let (allocations, alloc_notes) =
        resolve_allocations(c, &start, &limits, &scope, saved.as_ref())?;
    // 改判只取经证据重核后的最新有效决定：“退回待核实”撤销原决定，旧证据改判需重核。
    let (reviews, review_notes) = input::effective_reviews_checked(c)?;
    let mut input_notes = alloc_notes;
    input_notes.extend(review_notes);
    let revision = input::revision(c)?;
    let history = history_of(c)?;
    let deps = BasisDeps::collect_checked(c, bills, &scope, cancelled)?;
    let basis = deps.digest_with(history, revision)?;
    let source_label = opening_source(&start, saved.as_ref());
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let shared_id = format!("t{start}:{}:{stamp}", cutoffs.join(","));
    let mut sections: Vec<store::Payload> = Vec::with_capacity(cutoffs.len());
    for cutoff in cutoffs.iter() {
        check()?;
        let mut payload = pipeline_checked(
            c,
            &start,
            cutoff,
            &limits,
            bills,
            &scope,
            &allocations,
            &reviews,
            &input_notes,
            cancelled,
        )?;
        check()?;
        let preview = payload_preview(&payload);
        let header = store::Header {
            id: shared_id.clone(),
            version: store::VERSION.into(),
            start_date: start.clone(),
            cutoff_date: cutoff.clone(),
            limits_days: limits.clone(),
            include_bills: bills,
            scope: scope.clone(),
            input_revision: revision,
            import_history: history,
            finished_at: String::new(),
            preview,
            pending_count: payload.pending.len(),
            chunks: 0,
            rows: payload.results.len(),
            opening_source: source_label.clone(),
        };
        payload.header = Some(header);
        sections.push(payload);
    }
    check()?;
    Ok(Calculated {
        start_date: start,
        cutoff_dates: cutoffs,
        limits_days: limits,
        include_bills: bills,
        scope,
        opening_source: source_label,
        result_id: shared_id,
        basis,
        base_result_id: base_result,
        allocations,
        deps,
        sections,
    })
}

/// 发布保存（桌面）：calculate + publish_calculated 的组合入口。
#[cfg(test)]
pub fn publish(c: &mut Connection, a: &Value) -> Result<Value> {
    let out = calculate(c, a)?;
    publish_calculated(c, a, &out)
}

/// 发布保存第二步（对接分工约定）：主锁外试算完成后，仅复核并提交，不重算。
/// 事务内复查输入修订、导入历史、依据摘要与启动时结果编号；一个账套同一时间
/// 只允许一个有效计算发布，晚到任务一律拒绝。
#[cfg(test)]
pub fn publish_calculated(c: &mut Connection, a: &Value, out: &Value) -> Result<Value> {
    publish_calculated_checked(c, a, out, &|| false)
}

/// 可协作取消的发布保存：事务开始前、分块写入前与提交前检查取消；
/// 任一处取消或失败都回滚整个事务，不留下半份结果。
#[cfg(test)]
pub fn publish_calculated_checked(
    c: &mut Connection,
    a: &Value,
    out: &Value,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value> {
    let mut calc = Calculated::from_json(a, out)?;
    publish_typed_checked(c, a, &mut calc, cancelled)
}

/// 真实类型结果的发布：与 JSON 入口共用同一套请求一致性、依据与事务校验。
pub fn publish_typed_checked(
    c: &mut Connection,
    a: &Value,
    calc: &mut Calculated,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value> {
    let check = || -> Result<()> {
        ensure!(!cancelled(), "已取消计算");
        Ok(())
    };
    check()?;
    ensure!(
        !calc.basis.is_empty(),
        "试算载荷缺少依据摘要，请重新计算"
    );
    ensure!(!calc.cutoff_dates.is_empty(), "试算载荷缺少截止日");
    let dates = &calc.cutoff_dates;
    ensure!(
        calc.sections.len() == dates.len()
            && calc.sections.iter().zip(dates).all(|(p, want)| p
                .header
                .as_ref()
                .is_some_and(|h| &h.cutoff_date == want)),
        "试算段与截止日列表不一致"
    );
    ensure!(!calc.sections.is_empty(), "试算载荷缺少结果头");
    // 请求与试算一致：请求显式给出的字段必须与载荷相符。
    if let Some(s) = a["startDate"].as_str().filter(|s| !s.trim().is_empty()) {
        ensure!(calc.start_date == s, "请求起算日与试算载荷不一致");
    }
    if let Some(d) = a["cutoffDate"].as_str().filter(|s| !s.trim().is_empty()) {
        ensure!(
            dates.len() == 1 && dates[0] == d,
            "请求截止日与试算载荷不一致"
        );
    }
    if let Some(l) = a["cutoffDates"].as_array() {
        let req: Vec<&str> = l.iter().filter_map(|x| x.as_str()).collect();
        let have: Vec<&str> = dates.iter().map(String::as_str).collect();
        ensure!(req == have, "请求截止日列表与试算载荷不一致");
    }
    if let Some(v) = a["limitsDays"].as_array() {
        let req: Vec<i64> = v.iter().filter_map(Value::as_i64).collect();
        ensure!(
            calc.limits_days == req,
            "请求分档与试算载荷不一致"
        );
    }
    if let Some(b) = a["includeBills"].as_bool() {
        ensure!(calc.include_bills == b, "请求票据开关与试算载荷不一致");
    }
    if !a["subjectScope"].is_null() {
        let arr = a["subjectScope"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("请求纳入科目范围应为数组"))?;
        let parsed: Vec<classify::ScopeItem> = arr
            .iter()
            .map(|x| serde_json::from_value::<classify::ScopeItem>(x.clone()))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        ensure!(
            parsed == calc.scope,
            "请求纳入科目范围与试算载荷不一致"
        );
    }
    let first = calc.sections[0]
        .header
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
    for p in &calc.sections {
        let h = p
            .header
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
        ensure!(
            h.version == store::VERSION,
            "试算结果版本已过期（结果版本 {}，当前版本 {}），请重新计算",
            h.version,
            store::VERSION
        );
        ensure!(
            h.start_date == first.start_date
                && h.limits_days == first.limits_days
                && h.include_bills == first.include_bills
                && h.input_revision == first.input_revision
                && h.import_history == first.import_history
                && serde_json::to_value(&h.scope)? == serde_json::to_value(&first.scope)?,
            "多截止日试算段的计算条件不一致，请重新计算"
        );
    }
    let basis = calc.basis.as_str();
    // 复核并提交（短事务；不重算）。
    check()?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    ensure!(
        input::revision(&tx)? == first.input_revision,
        "账龄输入已变化，请重新计算后再保存"
    );
    let history = history_of(&tx)?;
    ensure!(
        first.import_history == history,
        "原账已变化，本次计算结果不再保存"
    );
    ensure!(
        calc.deps.digest_with(history, first.input_revision)? == basis,
        "计算依据（导入历史、输入或归并设置）已变化，请重新计算"
    );
    ensure!(
        calc.deps.validate(&tx)?,
        "计算依据（导入历史、输入或归并设置）已变化，请重新计算"
    );
    // 启动时的结果编号：试算载荷自带、请求可再显式指定基准，二者都要与库内现状
    // 一致；任一窗口在计算期间已提交新结果，晚到载荷一律拒绝，不能覆盖后来的提交。
    let req_base = a["resultId"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| a["baseResultId"].as_str().filter(|s| !s.trim().is_empty()));
    let current = store::read_header(&tx)?;
    if let Some(req) = req_base {
        match &current {
            Some(cur) if cur.id == req => {}
            Some(cur) => anyhow::bail!(
                "本账套已有更新的账龄结果（{}），请刷新后重新计算再保存",
                cur.id
            ),
            None => anyhow::bail!("启动时的账龄结果已被清除，请刷新后重新计算再保存"),
        }
    }
    match (&current, &calc.base_result_id) {
        (None, None) => {}
        (Some(cur), Some(base)) if &cur.id == base => {}
        (Some(cur), _) => anyhow::bail!(
            "本账套已有更新的账龄结果（{}），请刷新后重新计算再保存",
            cur.id
        ),
        (None, Some(_)) => anyhow::bail!("启动时的账龄结果已被清除，请刷新后重新计算再保存"),
    }
    let spec = store::SaveSpec {
        start_date: first.start_date.clone(),
        cutoff_dates: calc.cutoff_dates.clone(),
        limits_days: first.limits_days.clone(),
        include_bills: first.include_bills,
        scope: first.scope.clone(),
        input_revision: first.input_revision,
        opening_source: calc.opening_source.clone(),
    };
    let start_out = first.start_date.clone();
    check()?;
    let mut sections: Vec<(String, store::Payload)> = std::mem::take(&mut calc.sections)
        .into_iter()
        .map(|p| {
            let date = p.header.as_ref().unwrap().cutoff_date.clone();
            (date, p)
        })
        .collect();
    let id = store::save_cancellable_with_deps(&tx, &spec, &mut sections, &calc.deps, cancelled)?;
    check()?;
    tx.commit()?;
    Ok(json!({
        "saved": true,
        "resultId": id,
        "startDate": start_out,
        "cutoffDate": sections.last().unwrap().0,
        "cutoffDates": spec.cutoff_dates,
    }))
}

use data::route as route_code;

fn raw_name_of(c: &Connection, code: &str) -> Result<String> {
    Ok(c.query_row(
        "SELECT coalesce(name,'') FROM entries WHERE k='J' AND code=? ORDER BY p DESC,id DESC LIMIT 1",
        [code],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()?
    .flatten()
    .unwrap_or_default())
}

fn journal_row_day(c: &Connection, id: i64) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT day FROM entries WHERE k='J' AND id=?",
        [id],
        |r| r.get::<_, String>(0),
    )
    .optional()?)
}

/// 截止期决定过滤：决定引用行都在本截止期内才参与本季计算。
/// 区分：双方完整在期外（都在起算日前或都在截止日后）不参与且不阻断（未来不干扰之前）；
/// 一方在期外或仅一方纳入本次计算属错配，写入提示转待核实并阻断正式导出；
/// 行号不存在时维持明确报错，不静默跳过。
fn cutoff_decisions(
    c: &Connection,
    start: &str,
    cutoff: &str,
    reviews: &[input::Review],
    posting_ids: &std::collections::BTreeSet<i64>,
    bills_only: bool,
) -> Result<(Vec<input::Review>, Vec<String>)> {
    let mut out = Vec::new();
    let mut notes = Vec::new();
    for d in reviews {
        if (d.kind == "票据确认") != bills_only {
            continue;
        }
        let rows = [d.source_row, d.target_row];
        if rows.iter().all(|id| posting_ids.contains(id)) {
            out.push(d.clone());
            continue;
        }
        let mut missing = Vec::new();
        let mut days: Vec<String> = Vec::new();
        for id in rows {
            match journal_row_day(c, id)? {
                Some(day) => days.push(day),
                None => missing.push(id),
            }
        }
        ensure!(
            missing.is_empty(),
            "核实决定 {} 引用的原账行不存在：{}",
            d.id,
            missing
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join("、")
        );
        let all_before = days.iter().all(|d| d.as_str() < start);
        let all_after = days.iter().all(|d| d.as_str() > cutoff);
        if all_before || all_after {
            // 完整在期外：不参与本期间，不阻断（未来不干扰之前）。
            continue;
        }
        let in_period = |d: &str| d >= start && d <= cutoff;
        if !days.iter().all(|d| in_period(d)) {
            notes.push(format!(
                "核实「{}」的双方原账行一方在当前期间外，不能部分沿用，已转待核实，请重新核实",
                d.id
            ));
            continue;
        }
        let posted = rows.iter().filter(|id| posting_ids.contains(id)).count();
        if posted == 0 {
            // 双方都在期内但整组未纳入本次科目/票据范围（如票据开关关闭）：不适用，忽略。
            continue;
        }
        notes.push(format!(
            "核实「{}」的双方原账行仅一方纳入本次计算，不能部分沿用，已转待核实，请重新核实",
            d.id
        ));
    }
    Ok((out, notes))
}

/// 完整流水线：取数 → 暂估与转科目 → 票据互转计划 → 转户识别 → 承接回放 →
/// 原账勾稽（对抵前、截止日日末） → 重分类 → 对抵。
#[cfg(test)]
pub fn pipeline(
    c: &Connection,
    start: &str,
    cutoff: &str,
    limits: &[i64],
    bills: bool,
    scope: &[classify::ScopeItem],
    allocations: &[input::Allocation],
    reviews: &[input::Review],
    notes: &[String],
) -> Result<store::Payload> {
    pipeline_checked(c, start, cutoff, limits, bills, scope, allocations, reviews, notes, &|| false)
}

/// 可协作取消的完整流水线：在真实耗时的取数、核销回放、勾稽与重分类阶段之间
/// 检查取消标记，取消即返回错误退出，不产生任何结果。
#[allow(clippy::too_many_arguments)]
fn pipeline_checked(
    c: &Connection,
    start: &str,
    cutoff: &str,
    limits: &[i64],
    bills: bool,
    scope: &[classify::ScopeItem],
    allocations: &[input::Allocation],
    reviews: &[input::Review],
    notes: &[String],
    cancelled: &dyn Fn() -> bool,
) -> Result<store::Payload> {
    let check = || -> Result<()> {
        ensure!(!cancelled(), "已取消计算");
        Ok(())
    };
    check()?;
    ensure!(start <= cutoff, "起算日 {start} 晚于截止日 {cutoff}");
    let bucket_set = buckets::Buckets::from_limits(limits)?;
    let input = data::build_cancellable(c, start, cutoff, limits, bills, scope, allocations, cancelled)?;
    check()?;
    let mut postings = flow::postings(&input.journal);
    let temp_records = flow::identify_temporary_cancellable(&mut postings, cutoff, cancelled)?;
    let mut moves = flow::mark_transfers_cancellable(&mut postings, cutoff, cancelled)?;
    check()?;

    // 期初未套用、旧证据失效、勾稽缺口等阻塞项：结果为预览，不能正式导出。
    // 受控期初分解已核平套用属说明事项，不单凭“有分解”永久阻断正式结果。
    let is_info_decomp = |n: &str| n.starts_with("期初分解 ") && n.contains("核平已套用");
    let mut blockers: Vec<String> = notes
        .iter()
        .filter(|n| !is_info_decomp(n))
        .cloned()
        .collect();
    for n in &input.notes {
        if !is_info_decomp(n) && !blockers.contains(n) {
            blockers.push(n.clone());
        }
    }
    let mut warnings: Vec<String> = blockers.clone();
    if bills && (input.day_open.unnumbered_bill || input.opening.iter().any(|r| r.code == "1121" && r.bill.is_empty())
        || postings.iter().any(|r| r.code == "1121" && r.bill.is_empty()))
    {
        warnings.push("应收票据无票号的核销按同客商先进先出，无法逐票追踪。".into());
    }
    // 暂估归属确认：未确认的暂估分户列出待核实，不自动套用。
    for row in &input.opening {
        if row.temporary {
            warnings.push(format!(
                "{} {} 属暂估往来，归属尚未确认，本次按原科目纳入",
                row.unit, row.category
            ));
        }
    }

    // 票据互转计划：用户确认决定优先，同日同凭证同客户自动配对；票据计划与
    // 暂估预留共同扣减（计划读取已扣除暂估占用的份额），任何一分金额只消耗一次。
    let posting_ids: std::collections::BTreeSet<i64> =
        postings.iter().map(|p| p.id).collect();
    let (bill_decisions, bill_period_notes) = if bills {
        cutoff_decisions(c, start, cutoff, reviews, &posting_ids, true)?
    } else {
        (Vec::new(), Vec::new())
    };
    let bill_reviews: Vec<input::Review> = bill_decisions
        .into_iter()
        .filter(|d| matches!(d.decision.as_str(), "承接原款" | "按新款计龄"))
        .collect();
    let (other_reviews, other_period_notes) =
        cutoff_decisions(c, start, cutoff, reviews, &posting_ids, false)?;
    for n in bill_period_notes.iter().chain(other_period_notes.iter()) {
        if !blockers.contains(n) {
            blockers.push(n.clone());
        }
        if !warnings.contains(n) {
            warnings.push(n.clone());
        }
    }
    // 票据开关关闭时票据整体不参与，也不因票据摘要缺失对应关系而报错。
    let (bill_moves, mut bill_pending, bill_records, bill_holds) = if bills {
        check()?;
        bills::plan(&postings, &bill_reviews)?
    } else {
        (Vec::new(), Vec::new(), Vec::new(), Vec::new())
    };

    // 转户识别：用户确认决定优先；其余按证据自动承接或列待核实。
    // 共同预留：暂估/普通自动转移、票据 Move 与票据待确认已占用的份额，
    // 普通转移不得重复承接，也不得误用票据决定。
    let opening_net: BTreeMap<(String, String), i64> = input
        .day_open
        .parts
        .iter()
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    let mut reserved: BTreeMap<(i64, i64), i64> =
        moves.iter().fold(BTreeMap::new(), |mut m, mv| {
            *m.entry((mv.source.id, -mv.side)).or_default() += mv.amount;
            *m.entry((mv.target.id, mv.side)).or_default() += mv.amount;
            m
        });
    for mv in &bill_moves {
        *reserved.entry((mv.source.id, -mv.side)).or_default() += mv.amount;
        *reserved.entry((mv.target.id, mv.side)).or_default() += mv.amount;
    }
    // 按新款计龄（不连续）决定同样占用双方额度，必须并入共同预留，防止转户重复承接。
    for (source, target, amount) in &bill_holds {
        *reserved.entry((*source, -1)).or_default() += *amount;
        *reserved.entry((*target, 1)).or_default() += *amount;
    }
    for p in &bill_pending {
        if p.rows.len() == 2 {
            *reserved.entry((p.rows[0], -1)).or_default() += p.amount;
            *reserved.entry((p.rows[1], 1)).or_default() += p.amount;
        }
    }
    check()?;
    let (mut accepted, mut transfer_pending, local_records) =
        flow::review_transfers_cancellable(&postings, &opening_net, cutoff, &other_reviews, &reserved, cancelled)?;
    moves.append(&mut accepted);
    moves.extend(bill_moves);
    check()?;

    // 承接回放：先登记外部待核实事项（转户候选与票据待确认），
    // 使原账剩余批次的待核实标记与金额回挂到最终结果。
    let mut ledger = flow::Ledger::new(cutoff, bucket_set.clone(), Some(start));
    ledger.track_external_pending(&transfer_pending);
    ledger.track_external_pending(&bill_pending);
    let results = ledger.run_cancellable(&input.opening, &postings, moves, cancelled)?;
    check()?;
    let mut results = results;
    restore_entry_order(&mut results);
    let mut records = ledger.records.clone();
    // 本地确认中的“已承接”由承接回放按原款批次生成权威记录（含原始日期与承接路径），
    // 避免同一事项在结果中重复列示；未通过回放校验的事项不在此列“已承接”，只列待核实。
    records.extend(local_records.into_iter().filter(|r| r.status != "已承接"));
    records.extend(temp_records);
    records.extend(bill_records);

    // 原账勾稽：对抵之前的原账结果、科目控制数与分户合计，截止日按日末核对。
    let (aliases, _) = crate::analysis::active_aliases(c)?;
    let aliases: std::collections::HashMap<_, _> = aliases.into_iter().collect();
    check()?;
    let mut reconcile = build_reconcile(
        c,
        &input,
        &results,
        &aliases,
        cutoff,
        scope,
        bills,
        &mut warnings,
        &mut blockers,
        cancelled,
    )?;
    if let Some(obj) = reconcile.as_object_mut() {
        obj.insert("blockers".into(), json!(blockers));
    }

    // 反向余额重分类与四组对抵（只作用于账龄结果，勾稽已取对抵前原账）。
    check()?;
    let (results, reclass) = offset::reclassify(results, &bucket_set, cutoff)?;
    check()?;
    let (results, offsets) = offset::offset(results, &bucket_set);
    check()?;

    // 按最终结果（重分类、对抵后）补齐待核实涉及分户与期末涉及分户，不改金额、不重复计。
    ledger.mark_pending_results(&results);
    for p in transfer_pending.iter_mut().chain(bill_pending.iter_mut()) {
        if let Some(updated) = ledger.pending_snapshot(&p.id) {
            p.keys = updated.keys;
        }
    }
    let mut pending = ledger.pending.clone();
    pending.append(&mut transfer_pending);
    pending.extend(bill_pending);

    Ok(store::Payload {
        header: None,
        results,
        records,
        pending,
        reclass,
        offsets,
        reconcile,
        warnings,
    })
}

/// 原算法（Python fifo_engine）逐层输出顺序：同一方向内期初层（指定档按从老到新）
/// 先列，再按入账先后列发生批次；方向为先科目正常方向、后反方向。
/// 回放结果按批次标识分组时使用有序映射，字符串排序会把“分录:…”排在“期初:…”前，
/// 这里按批次标识还原原顺序，不改变任何金额、天数或档位。
pub(crate) fn restore_entry_order(results: &mut [engine::PartyResult]) {
    fn key(e: &engine::Entry) -> (u8, u8, String, i64, i64, String) {
        let side = u8::from(e.amount < 0);
        if let Some(rest) = e.batch.strip_prefix("期初:") {
            let mut it = rest.split(':');
            let i = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let p = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            return (side, 0, String::new(), i, p, String::new());
        }
        if let Some(rest) = e.batch.strip_prefix("分录:") {
            let mut it = rest.split(':');
            let id = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let dir = it.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            return (
                side,
                1,
                e.source_date.clone().unwrap_or_default(),
                id,
                dir,
                e.batch.clone(),
            );
        }
        (
            side,
            1,
            e.source_date.clone().unwrap_or_default(),
            i64::MAX,
            0,
            e.batch.clone(),
        )
    }
    for r in results {
        r.entries.sort_by_key(key);
    }
}

/// 原账勾稽（重分类与对抵之前取原账）：截止日日末控制数取自独立日末取数
/// `data::day_close`（月末优先原表期末列，不被序时账自证或重复加计末日），
/// 再与账龄实际结果分别对照科目与分户；原表与序时不一致、或分户缺口只列示，
/// 写入阻塞项使结果为核查预览、不可正式导出。缺独立依据的科目不误报缺口。
fn build_reconcile(
    c: &Connection,
    input: &data::Input,
    results: &[engine::PartyResult],
    aliases: &std::collections::HashMap<String, (String, String)>,
    cutoff: &str,
    scope: &[classify::ScopeItem],
    bills: bool,
    warnings: &mut Vec<String>,
    blockers: &mut Vec<String>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value> {
    let check = || -> Result<()> {
        ensure!(!cancelled(), "已取消计算");
        Ok(())
    };
    check()?;
    let mut end_evidence = data::Evidence::default();
    let parents: std::collections::BTreeSet<_> = input.day_open.controls.keys()
        .flat_map(|raw| data::code_prefixes(raw).filter(move |p| *p != raw))
        .collect();
    end_evidence.direct = input.raw_movements.iter()
        .filter(|((raw, _), _)| parents.contains(raw.as_str()))
        .map(|(key, amount)| (key.clone(), *amount)).collect();
    let (close, close_notes) =
        data::day_close_notes_scoped_cancellable(c, cutoff, aliases, scope, bills, &mut end_evidence, cancelled)?;
    // 缺口 0 表示该科目缺独立日末依据（缺月、多值冲突、口径未完整覆盖等），
    // 缺分户依据时跳过逐户金额比较，仍单独核对有独立依据的科目控制数。
    let incomplete: std::collections::BTreeSet<String> = close
        .gaps
        .iter()
        .filter(|(_, g)| *g == 0)
        .map(|(code, _)| code.clone())
        .collect();
    let mut names: BTreeMap<String, String> = input.journal_names.clone();
    let mut codes: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    codes.extend(input.day_open.controls.keys().cloned());
    codes.extend(input.day_open.gaps.iter().map(|(code, _)| code.clone()));
    codes.extend(
        close
            .controls
            .keys()
            .filter(|code| !incomplete.contains(*code))
            .cloned(),
    );
    codes.extend(
        close
            .parts
            .keys()
            .filter(|(code, _)| !incomplete.contains(code))
            .map(|(code, _)| code.clone()),
    );
    // 缺口科目也要能按名称归集，才能判断缺口是否属于本次纳入范围。
    codes.extend(close.gaps.iter().map(|(code, _)| code.clone()));
    for code in &codes {
        names
            .entry(code.clone())
            .or_insert_with(|| raw_name_of(c, code).unwrap_or_default());
    }
    let route = |code: &str| {
        route_code(
            code,
            names.get(code).map(String::as_str).unwrap_or(""),
            scope,
            bills,
        )
    };
    // 截止日原账缺口（data::day_close 的 gaps）：缺口值 0 表示“缺可核实依据、金额未知”，
    // 不是差额为零；非零值区分控制数与分户合计不平、以及无可靠控制数的分户合计单列。
    // 属于本次纳入范围的缺口必须写入勾稽说明并阻断正式导出，不拿 0 或分户合计参与对照。
    let mut close_gap_notes: Vec<String> = Vec::new();
    for (code, g) in &close.gaps {
        if route(code).is_none() {
            continue;
        }
        if *g == 0 {
            close_gap_notes.push(format!(
                "截止日科目 {code} 缺少可核实的原账余额依据，已列缺口（金额未知），不按零核对"
            ));
            continue;
        }
        let controlled = close.controls.keys().any(|k| {
            code == k.as_str() || (code.len() > k.len() && code.starts_with(k.as_str()))
        });
        if controlled {
            close_gap_notes.push(format!(
                "截止日科目 {code} 原账控制数与分户合计不平，缺口 {}",
                money::fmt(*g)
            ));
        } else {
            close_gap_notes.push(format!(
                "截止日科目 {code} 无可靠主账控制数，分户合计 {} 单列缺口，须核实原账依据",
                money::fmt(*g)
            ));
        }
    }

    // 取数时已按范围筛选。保留逐条依据，不再靠提示文字里的数字猜测科目。
    let mut close_details = close_gap_notes.clone();
    close_details.extend(close_notes);
    close_details.sort();
    close_details.dedup();

    // 起算缺口是否已被用户确认的受控分解核平（与统一校验同口径）：已核平不再阻断；
    // 未核平（真实缺口）仍按原说明阻断预览。
    let opening_state = data::opening_check_state_of(c, &input.opening, &input.day_open, bills, scope)?;
    let effective_sides = data::opening_effective_sides(&opening_state, &[])?;
    let category_balanced = |cat: &str| -> bool {
        let mut any = false;
        for ((code, _dir), &(b, ctrl)) in &effective_sides {
            if code == cat {
                any = true;
                if b != ctrl {
                    return false;
                }
            }
        }
        any
    };
    let unresolved_start_gaps: Vec<&(String, i64)> = input
        .day_open
        .gaps
        .iter()
        .filter(|(raw, _)| {
            route(raw).is_some_and(|(cat, _, _)| {
                !input.decompositions.iter().any(|d| d.code == cat) || !category_balanced(cat)
            })
        })
        .collect();
    let parts_eod: std::collections::BTreeSet<_> = close.parts.keys()
        .filter(|(code, _)| !incomplete.contains(code))
        .filter_map(|(code, unit)| route(code).map(|(cat, _, _)| (cat.to_owned(), unit.clone())))
        .collect();
    // 期初分解户在截止日日末必须有独立原账分户依据；不能把分解本身当作原账，
    // 也不把“无原账分户”误当余额 0 生成虚假分户缺口。
    let decomp_missing_end: std::collections::BTreeSet<(String, String)> = input
        .decompositions
        .iter()
        .filter(|d| !parts_eod.contains(&(d.code.clone(), d.unit.clone())))
        .map(|d| (d.code.clone(), d.unit.clone()))
        .collect();

    // 归集、核销会合并同户的多个末级。原账核对从起算分户加有效序时发生独立还原。
    let mut raw_open: BTreeMap<_, i128> = input.day_open.parts.iter()
        .map(|(key, value)| (key.clone(), *value as i128)).collect();
    for d in &input.decompositions {
        let sign = if d.direction == "debit" { 1 } else { -1 };
        *raw_open.entry((d.code.clone(), d.unit.clone())).or_default() += sign * d.amount as i128;
    }
    let mut raw_close = raw_open.clone();
    for (key, amount) in &input.raw_movements {
        *raw_close.entry(key.clone()).or_default() += amount;
    }

    // 逐户自洽：带方向 日初＋借－贷＝期末（对抵前的原账行）。
    let accounts: Vec<Value> = results
        .iter()
        .map(|r| {
            let expect = if r.direction == "debit" {
                r.opening + r.debit - r.credit
            } else {
                r.opening - r.debit + r.credit
            };
            json!({
                "code": r.code,
                "name": r.name,
                "unit": r.unit,
                "dir": if r.direction == "debit" { "借" } else { "贷" },
                "opening": money::fmt(r.opening),
                "debit": money::fmt(r.debit),
                "credit": money::fmt(r.credit),
                "closing": money::fmt(r.closing),
                "expect": money::fmt(expect),
                "ok": expect == r.closing,
            })
        })
        .collect();

    // 分户只含原码直记。每笔向实际存在的各级控制数归入一次，绝不叠加中间层小计。
    let subject_rows = |day: &data::DayOpen, evidence: &data::Evidence,
                        parts: &BTreeMap<(String, String), i128>| -> Result<(Vec<Value>, usize)> {
        let mut sums = BTreeMap::<String, i128>::new();
        for ((raw, _), amount) in parts {
            check()?;
            for code in data::code_prefixes(raw) {
                if day.controls.contains_key(code) {
                    *sums.entry(code.to_owned()).or_default() += amount;
                }
            }
        }
        let mut rows = Vec::new();
        let mut gaps = 0;
        for (code, (d, k)) in &day.controls {
            let Some((cat_code, _, _)) = route(code) else { continue };
            let control = *d as i128 - *k as i128;
            let part = sums.get(code).copied().unwrap_or_default();
            if control != part {
                gaps += 1;
            }
            let top = !data::code_prefixes(code).any(|parent| parent != code && day.controls.contains_key(parent));
            rows.push(json!({
                "raw": code, "code": cat_code, "top":top,
                "basis": if evidence.rolled.contains(code) { "滚算" } else { "原表" },
                "control": money::fmt(money::seal(control)?),
                "parts": money::fmt(money::seal(part)?),
                "gap": money::fmt(money::seal(part - control)?),
            }));
        }
        Ok((rows, gaps))
    };
    let (subject_start, start_gaps) = subject_rows(&input.day_open, &input.evidence, &raw_open)?;
    let (subject_cutoff, cutoff_gaps) = subject_rows(&close, &end_evidence, &raw_close)?;

    // 只在有辅助依据的原科目内逐户比较，其他末级的辅助不能替本级提供依据。
    let party_basis: std::collections::BTreeSet<_> = close.parts.keys()
        .filter(|(code, unit)| !incomplete.contains(code) && !classify::is_anonymous_unit(unit))
        .map(|(code, _)| code).collect();
    let keys: std::collections::BTreeSet<_> = close.parts.keys().chain(raw_close.keys())
        .filter(|(code, _)| party_basis.contains(code)).collect();
    let mut party_rows = Vec::new();
    for key in keys {
        if decomp_missing_end.contains(key) {
            continue;
        }
        let eod = close.parts.get(key).copied().unwrap_or(0) as i128;
        let aged = raw_close.get(key).copied().unwrap_or(0);
        if eod == aged {
            continue;
        }
        party_rows.push(json!({
            "raw": key.0,
            "code": route(&key.0).map(|r| r.0),
            "unit": key.1,
            "eod": money::fmt(money::seal(eod)?),
            "aged": money::fmt(money::seal(aged)?),
            "gap": money::fmt(money::seal(aged - eod)?),
        }));
    }

    let mut notes = Vec::new();
    if !unresolved_start_gaps.is_empty() {
        notes.push(format!(
            "起算日 {} 个科目缺余额依据或分户不平（{}），详见起算缺口",
            unresolved_start_gaps.len(),
            unresolved_start_gaps.iter().map(|(code, _)| code.as_str()).collect::<Vec<_>>().join("、")
        ));
    }
    if start_gaps > 0 {
        notes.push(format!("起算日科目控制数与账龄期初缺口 {start_gaps} 项"));
    }
    if cutoff_gaps > 0 {
        notes.push(format!("截止日日末科目控制数缺口 {cutoff_gaps} 项"));
    }
    if !party_rows.is_empty() {
        notes.push(format!("截止日日末分户缺口 {} 项", party_rows.len()));
    }
    let (bridges, observations): (Vec<_>, Vec<_>) = input.evidence.bridges.iter()
        .partition(|row| row["blocking"] == true);
    if !bridges.is_empty() {
        notes.push(format!("跨年分户未衔接或依据不足 {} 项，详见年末与次年初对照", bridges.len()));
    }
    if !close_gap_notes.is_empty() {
        notes.push(format!("截止日 {} 个科目缺余额依据或分户不平（{}），详见截止日核对明细",
            close_gap_notes.len(),
            close.gaps.iter().map(|(code, _)| code.as_str()).collect::<Vec<_>>().join("、")));
    }
    if !close_gap_notes.is_empty() {
        warnings.push("截止日日末存在属于纳入科目的原账缺口，结果为核查预览不得正式导出".to_owned());
    }
    if !decomp_missing_end.is_empty() {
        for (code, unit) in &decomp_missing_end {
            notes.push(format!(
                "期初分解户 {} {} 截止日日末无独立原账分户依据，不将期初分解当作原账，结果为核查预览不得正式导出",
                code, unit
            ));
        }
        warnings.push(format!(
            "截止日日末有 {} 个期初分解户缺少独立原账分户依据，不能以分解代替原账",
            decomp_missing_end.len()
        ));
    }
    if !unresolved_start_gaps.is_empty() {
        warnings.push("起算余额缺依据或分户不平，缺口未分摊到任何单位".to_owned());
    }
    if !party_rows.is_empty() {
        warnings.push(format!(
            "截止日日末有 {} 个分户与账龄结果不一致，缺口只列示不摊入",
            party_rows.len()
        ));
    }
    if cutoff_gaps > 0 {
        warnings.push("截止日日末原表控制数与账龄结果不一致，结果为核查预览不得正式导出".to_owned());
    }
    blockers.extend(notes.iter().cloned());
    if !close_gap_notes.is_empty() {
        for detail in &close_details {
            if !notes.contains(detail) {
                notes.push(detail.clone());
            }
        }
    }
    if !observations.is_empty() {
        notes.push(format!("另有 {} 户仅一侧列示零余额，另一侧缺行，未计入跨年断档金额", observations.len()));
    }
    for row in &bridges {
        let value = |key: &str| row[key].as_str().unwrap_or("无依据");
        notes.push(format!("跨年分户 {} {}，{} 年初{}，上年末 {}，本年初 {}，差额 {}",
            value("raw"), value("unit"), row["year"], value("status"),
            value("previous"), value("opening"), value("gap")));
    }

    Ok(json!({
        "accounts": accounts,
        "yearBridges": bridges,
        "yearObservations": observations,
        "startDetails": input.evidence.details,
        "cutoffDetails": close_details,
        "subjectStart": subject_start,
        "subjectCutoff": subject_cutoff,
        "partyCutoff": party_rows,
        "startGaps": unresolved_start_gaps
            .iter()
            .map(|t| json!({"code": t.0, "gap": money::fmt(t.1), "unknown": t.1 == 0}))
            .collect::<Vec<_>>(),
        "notes": notes,
    }))
}

/// 待核实候选与判断记录引用的原账行定位（凭证、日期、方向、金额、归集科目与归并单位）。
struct Anchor {
    unit: String,
    code: String,
    raw_code: String,
    name: String,
    day: String,
    v: String,
    label: String,
    dir: String,
    amount: i64,
}

/// 单行真实借贷方向与金额（红字归一化）：负借方入贷方、负贷方入借方，与 flow::postings 同口径。
fn real_dir_amount(dr: i64, cr: i64) -> (String, i64) {
    let debit = dr.max(0) + (-cr).max(0);
    let credit = cr.max(0) + (-dr).max(0);
    if debit > 0 && credit == 0 {
        ("借".to_owned(), debit)
    } else if credit > 0 && debit == 0 {
        ("贷".to_owned(), credit)
    } else if debit > 0 {
        ("借".to_owned(), debit)
    } else if credit > 0 {
        ("贷".to_owned(), credit)
    } else {
        (String::new(), 0)
    }
}

fn entry_anchors(
    c: &Connection,
    ids: &[i64],
    aliases: &std::collections::HashMap<String, (String, String)>,
    scope: &[classify::ScopeItem],
    bills: bool,
) -> Result<BTreeMap<i64, Anchor>> {
    let mut map = BTreeMap::new();
    let units = data::Units::load_cancellable(c, aliases.clone(), scope, bills, &|| false)?;
    for chunk in ids.chunks(400) {
        let list = chunk
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT id,code,coalesce(name,''),day,coalesce(word,''),coalesce(no,''),coalesce(v,''),
             p,coalesce(dims,''),coalesce(party,''),coalesce(main,''),coalesce(dr,0),coalesce(cr,0)
             FROM entries WHERE k='J' AND id IN ({list})"
        );
        let mut stmt = c.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let raw_code = classify::code_text(&r.get::<_, String>(1)?);
            let name: String = r.get(2)?;
            let day: String = r.get(3)?;
            let word: String = r.get(4)?;
            let no: String = r.get(5)?;
            let v: String = r.get(6)?;
            let p: i64 = r.get(7)?;
            let dims: String = r.get(8)?;
            let party: String = r.get(9)?;
            let main: String = r.get(10)?;
            let dr: i64 = r.get(11)?;
            let cr: i64 = r.get(12)?;
            let unit = units.unit_of(&raw_code, &dims, &party, &main, p / 100);
            let (code, cat_name) = match route_code(&raw_code, &name, scope, bills) {
                Some((cc, cn, _)) => (cc.to_owned(), cn.to_owned()),
                None => (raw_code.clone(), name.clone()),
            };
            let mut label = word.clone();
            if !no.is_empty() {
                if !label.is_empty() {
                    label.push('-');
                }
                label.push_str(&no);
            }
            let (dir, amount) = real_dir_amount(dr, cr);
            map.insert(
                id,
                Anchor {
                    unit,
                    code,
                    raw_code,
                    name: cat_name,
                    day,
                    v,
                    label,
                    dir,
                    amount,
                },
            );
        }
    }
    Ok(map)
}

/// 试算状态：与已保存状态同形，另带 trial=true；完成时间为空（未写回）。
fn trial_status(t: &store::Payload) -> Result<Value> {
    let h = t
        .header
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
    let amount: i64 = money::seal(t.pending.iter().map(|p| p.amount as i128).sum())?;
    let preview = h.preview || payload_preview(t);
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
        "subjects": store::subject_list(h.include_bills, &h.scope),
        "preview": preview,
        "pendingCount": h.pending_count,
        "pendingAmount": money::fmt(amount),
        "exportable": !preview,
        "openingSource": h.opening_source,
        "rows": h.rows,
    }))
}

/// 核实视图：当前结果的待核实候选＋人工记录（改判留痕），尚未计算也可查看记录。
fn reviews_view(
    c: &Connection,
    pendings: Vec<flow::Pending>,
    results: &[engine::PartyResult],
    header: Option<&store::Header>,
) -> Result<Value> {
    let saved = if header.is_none() { input::settings(c)? } else { None };
    let (scope, bills, period) = if let Some(h) = header {
        (&h.scope[..], h.include_bills, Some((&h.start_date, &h.cutoff_date)))
    } else if let Some(s) = &saved {
        (&s.subject_scope[..], s.include_bills, Some((&s.start_date, &s.cutoff_date)))
    } else {
        (&[][..], false, None)
    };
    let (aliases, _) = crate::analysis::active_aliases(c)?;
    let aliases: std::collections::HashMap<_, _> = aliases.into_iter().collect();
    let stored = input::reviews_with_evidence(c)?;
    let records: Vec<input::Review> = stored.iter().map(|(r, _)| r.clone()).collect();
    let record_ev: Vec<input::ReviewEvidence> = stored.into_iter().map(|(_, e)| e).collect();
    let pending_amount: i64 =
        money::seal(pendings.iter().map(|p| p.amount as i128).sum())?;
    let mut ids: Vec<i64> = pendings.iter().flat_map(|p| p.rows.iter().copied()).collect();
    for r in &records {
        if r.source_row > 0 {
            ids.push(r.source_row);
        }
        if r.target_row > 0 {
            ids.push(r.target_row);
        }
    }
    let anchors = entry_anchors(c, &ids, &aliases, &scope, bills)?;
    let pending_rows: Vec<Value> = pendings
        .iter()
        .map(|p| {
            // 三行及以上候选不默认取前两行：逐行列出原始凭证，交用户明确选择转出/转入行；
            // 两行及以内保持原有单对来源/目标摘要。
            let multi = p.rows.len() > 2;
            let s = if multi {
                None
            } else {
                p.rows.first().and_then(|id| anchors.get(id))
            };
            let t = if multi {
                None
            } else {
                p.rows.get(1).and_then(|id| anchors.get(id))
            };
            let row_list: Vec<Value> = p
                .rows
                .iter()
                .map(|id| {
                    let a = anchors.get(id);
                    json!({
                        "row": id,
                        "date": a.map(|x| x.day.clone()).unwrap_or_default(),
                        "voucher": a.map(|x| x.label.clone()).unwrap_or_default(),
                        "voucherKey": a.map(|x| x.v.clone()).unwrap_or_default(),
                        "party": a.map(|x| x.unit.clone()).unwrap_or_default(),
                        "code": a.map(|x| x.raw_code.clone()).unwrap_or_default(),
                        "codeName": a.map(|x| x.name.clone()).unwrap_or_default(),
                        "direction": a.map(|x| x.dir.clone()).unwrap_or_default(),
                        "amount": a.map(|x| money::fmt(x.amount)).unwrap_or_default(),
                    })
                })
                .collect();
            let code = s
                .map(|x| x.code.clone())
                .or_else(|| p.keys.first().map(|k| k.0.clone()))
                .unwrap_or_default();
            let from = s.map(|x| x.unit.clone()).unwrap_or_default();
            let to = t.map(|x| x.unit.clone()).unwrap_or_default();
            json!({
                "id": p.id,
                "from": from,
                "to": to,
                "code": code,
                "codeName": s.map(|x| x.name.clone()).unwrap_or_default(),
                "amount": money::fmt(p.amount),
                "date": s.map(|x| x.day.clone()).unwrap_or_default(),
                "voucherTo": t.map(|x| x.label.clone()).unwrap_or_default(),
                "voucherToKey": t.map(|x| x.v.clone()).unwrap_or_default(),
                "originalDate": s.map(|x| x.day.clone()).unwrap_or_default(),
                "originalVoucher": s.map(|x| x.label.clone()).unwrap_or_default(),
                "originalKey": s.map(|x| x.v.clone()).unwrap_or_default(),
                "share": money::fmt(p.amount),
                "rows": row_list,
                "rowCount": p.rows.len(),
                "needsPair": multi,
                "keys": p.keys,
                "closingKeys": flow::closing_keys(results, &p.id),
                "basis": p.reason,
            })
        })
        .collect();
    // 同号最后一条为有效判断，其余为已改判留痕；最新记录区分完整在期外与错配。
    let mut latest: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, r) in records.iter().enumerate() {
        latest.insert(r.id.as_str(), i);
    }
    let mut record_rows: Vec<Value> = Vec::new();
    for (i, r) in records.iter().enumerate() {
        let anchor = anchors
            .get(&r.source_row)
            .or_else(|| anchors.get(&r.target_row));
        let ev = &record_ev[i];
        let is_latest = latest.get(r.id.as_str()) == Some(&i);
        let status: &str = if !is_latest {
            "已改判"
        } else if r.decision == "退回待核实" {
            "有效"
        } else if !ev.has_any() {
            "需重新核实"
        } else {
            match input::locate_evidence(c, ev)? {
                Some((s, t)) => {
                    if let Some((start, cutoff)) = period {
                        let mut rr = r.clone();
                        rr.source_row = s;
                        rr.target_row = t;
                        input::review_period_status(c, &rr, start, cutoff)?
                    } else {
                        "有效"
                    }
                }
                None => "需重新核实",
            }
        };
        // 记录的对象、双方凭证、原始额度与改判前判断优先取保存时的原始证据；
        // 结果已清空或重导后旧行号失效时仍能查看。
        let obj = anchor
            .map(|x| x.unit.clone())
            .filter(|x| !x.is_empty())
            .unwrap_or_else(|| ev.src_party.clone());
        let code = anchor
            .map(|x| x.code.clone())
            .filter(|x| !x.is_empty())
            .or_else(|| {
                if ev.src_code.is_empty() {
                    None
                } else {
                    route_code(&ev.src_code, &data::name_of(c, &ev.src_code).unwrap_or_default(), &scope, bills)
                        .map(|x| x.0.to_owned())
                        .or_else(|| Some(ev.src_code.clone()))
                }
            })
            .unwrap_or_default();
        let code_name = anchor
            .map(|x| x.name.clone())
            .filter(|x| !x.is_empty())
            .or_else(|| {
                if ev.src_code.is_empty() {
                    None
                } else {
                    route_code(&ev.src_code, &data::name_of(c, &ev.src_code).unwrap_or_default(), &scope, bills)
                        .map(|x| x.1.to_owned())
                        .or_else(|| Some(data::name_of(c, &ev.src_code).unwrap_or_default()))
                }
            })
            .unwrap_or_default();
        let share = if ev.share > 0 { ev.share } else { r.amount };
        record_rows.push(json!({
            "id": r.id,
            "time": r.time,
            "object": obj,
            "from": ev.src_party,
            "to": ev.dst_party,
            "code": code,
            "codeName": code_name,
            "amount": money::fmt(r.amount),
            "originalAmount": money::fmt(share),
            "share": money::fmt(share),
            "date": ev.dst_date,
            "voucherTo": ev.dst_voucher,
            "voucherToKey": ev.dst_voucher_key,
            "originalDate": ev.src_date,
            "originalVoucher": ev.src_voucher,
            "originalKey": ev.src_voucher_key,
            "decision": r.decision,
            "basis": r.basis,
            "batch": r.batch,
            "reversal": r.reversal,
            "orderBasis": r.order_basis,
            "originDirection": r.origin_direction,
            "prior": r.prior,
            "status": status,
            "needsReverify": is_latest && status == "需重新核实",
        }));
    }
    Ok(json!({
        "view": "reviews",
        "pending": pending_rows,
        "records": record_rows,
        "pendingCount": pendings.len(),
        "pendingAmount": money::fmt(pending_amount),
        "total": records.len(),
        "staleResult": false,
    }))
}

/// 同批快照中经当前账套逐项复核仍有效的待办（含三行及以上多行候选）。
fn snapshot_pendings(c: &Connection) -> Result<Vec<flow::Pending>> {
    let mut out = Vec::new();
    if let Some(snap) = input::pending_snapshot(c)? {
        for it in snap.items {
            if input::verify_snapshot_item(c, &it)? {
                out.push(it.pending);
            }
        }
    }
    Ok(out)
}

/// 已保存结果的核实视图：有效结果给出当前待办；无结果沿用同批快照；
/// 旧 meta 残留等失效状态不吞错、不冒充 0 待办，明确提示需重新计算并保留人工历史。
fn saved_reviews(c: &Connection, a: &Value, cutoff: Option<&str>) -> Result<Value> {
    let state = store::current_result(c);
    if let Some(rid) = a["resultId"].as_str().filter(|s| !s.trim().is_empty()) {
        match &state {
            Ok(Some((h, _))) if h.id == rid => {}
            Ok(_) => anyhow::bail!(
                "结果编号 {rid} 不符或已失效，请先读取当前状态再查询"
            ),
            Err(e) => anyhow::bail!(
                "结果编号 {rid} 不符或已失效，请先读取当前状态再查询（{e:#}）"
            ),
        }
    }
    if let Ok(Some((h, _))) = &state {
        if let Some(given) = a["startDate"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            ensure!(
                given == h.start_date,
                "起算日 {given} 与结果起算日 {} 不符，不能用其他起算日替代",
                h.start_date
            );
        }
    }
    let mut stale: Option<String> = None;
    let (results, pendings, header) = match state {
        Ok(Some((h, dates))) => {
            let multi = dates.len() > 1;
            let res = match cutoff {
                Some(d) => store::read_section(c, d),
                None => store::read(c),
            };
            match res {
                Ok(p) => (p.results, p.pending, p.header),
                Err(_) if multi && cutoff.is_none() => {
                    (Vec::new(), store::read_pending(c, None)?, Some(h))
                }
                Err(e) => return Err(e),
            }
        }
        Ok(None) => (Vec::new(), snapshot_pendings(c)?, None),
        Err(e) => {
            stale = Some(format!("{e:#}"));
            (Vec::new(), snapshot_pendings(c)?, None)
        }
    };
    let mut out = reviews_view(c, pendings, &results, header.as_ref())?;
    if let Some(msg) = stale {
        out["staleResult"] = json!(true);
        out["staleMessage"] = json!(format!("旧账龄计算结果已失效，需重新计算：{msg}"));
    }
    Ok(out)
}

fn fmt_i128(v: i128) -> String {
    i64::try_from(v)
        .map(money::fmt)
        .unwrap_or_else(|_| v.to_string())
}

/// 期初视图：当前起算日的分户余额与已存分配（可在尚未计算时取）。
/// 与 Excel、计算共用同一份归集清单：同科目同单位多个末级码合并为一行并保留
/// leaves 明细供回查；默认行按当前档数返回完整默认分档（全额第一档）并标注“默认起算”，
/// 已明确保存的分配标注来源；避免上一版页面把默认行当指定档再提交。
struct OpeningCtx<'a> {
    date: &'a str,
    limits: &'a [i64],
    include_bills: bool,
    scope: &'a [classify::ScopeItem],
    allocations: &'a [input::Allocation],
}

fn opening_view(c: &Connection, a: &Value) -> Result<Value> {
    let saved = input::settings(c)?;
    let date = a["startDate"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| saved.as_ref().map(|s| s.start_date.clone()))
        .or_else(|| data::default_dates(c).ok().map(|d| d.0));
    ensure!(!date.as_ref().is_some_and(|s| s.is_empty()), "日期无效");
    let date = match date {
        Some(d) => d,
        None => anyhow::bail!("账套尚未导入序时账，无法取日初余额"),
    };
    let scope = saved
        .as_ref()
        .map(|s| s.subject_scope.clone())
        .unwrap_or_default();
    let bills = saved.as_ref().map(|s| s.include_bills).unwrap_or(false);
    let limits = saved
        .as_ref()
        .map(|s| s.limits_days.clone())
        .unwrap_or_else(|| buckets::DEFAULT_LIMITS.to_vec());
    // 只回填当前规则下仍适用且与账面核平的分配；未套用的旧条件逐条说明原因，
    // 不静默丢弃，也不把旧档位冒充当前已保存档位。
    let same_start = saved.as_ref().is_some_and(|s| s.start_date == date);
    let (allocations, notes) = if same_start {
        input::allocation_check(c)?
    } else if saved.is_some() {
        let (list, metas) = input::allocations_raw(c)?;
        let mut notes = Vec::new();
        for (a, m) in list.into_iter().zip(metas) {
            notes.push(format!(
                "期初分配 {} {} 属起算日 {}，当前查看 {}，未套用",
                a.code,
                a.unit,
                if m.start_date.is_empty() { "（未记录）" } else { m.start_date.as_str() },
                date
            ));
        }
        (Vec::new(), notes)
    } else {
        input::allocation_check(c)?
    };
    let notes: Vec<String> = notes
        .into_iter()
        .filter(|n| !n.ends_with("已套用"))
        .collect();
    opening_view_with(
        c,
        &OpeningCtx {
            date: &date,
            limits: &limits,
            include_bills: bills,
            scope: &scope,
            allocations: &allocations,
        },
        &notes,
    )
}

/// 期初视图共同实现：已保存设置与试算快照均按同一口径列出当前起算日的分户、档数与依据。
fn opening_view_with(
    c: &Connection,
    ctx: &OpeningCtx<'_>,
    notes: &[String],
) -> Result<Value> {
    let date = ctx.date.to_owned();
    ensure_available_range(c, &date, &[])?;
    let (aliases, invalid_aliases) = crate::analysis::active_aliases(c)?;
    let aliases: std::collections::HashMap<_, _> = aliases.into_iter().collect();
    let scope = ctx.scope.to_vec();
    let bills = ctx.include_bills;
    let band_count = ctx.limits.len() + 1;
    let allocations = ctx.allocations.to_vec();
    // 与模板、导入、保存、计算共用同一份归集期初、真实方向与统一校验基准。
    let (opening_rows, open) = data::opening_rows_and_open(c, &date, bills, &scope, &aliases)?;
    let state = data::opening_check_state_of(c, &opening_rows, &open, bills, &scope)?;
    let routed_of = |code: &str| -> String {
        let name = data::name_of(c, code).unwrap_or_default();
        route_code(code, &name, &scope, bills)
            .map(|x| x.0.to_owned())
            .unwrap_or_else(|| code.to_owned())
    };
    let alloc_map: BTreeMap<(String, String, String), &input::Allocation> = allocations
        .iter()
        .map(|x| {
            (
                (
                    routed_of(&x.code),
                    x.unit.clone(),
                    x.direction.clone(),
                ),
                x,
            )
        })
        .collect();
    // 归集科目下原始末级明细（保留在 leaves 供回查；借、贷按原始净额分列）。
    let mut leaves_map: BTreeMap<(String, String), Vec<(String, String, i128)>> = BTreeMap::new();
    for ((raw_code, unit), net) in &open.parts {
        if *net == 0 {
            continue;
        }
        let raw_name = data::name_of(c, raw_code)?;
        let Some((cat_code, _, _)) = route_code(raw_code, &raw_name, &scope, bills) else {
            continue;
        };
        leaves_map
            .entry((cat_code.to_owned(), unit.clone()))
            .or_default()
            .push((raw_code.clone(), raw_name, *net as i128));
    }
    let mut cat_names: BTreeMap<String, String> = BTreeMap::new();
    let mut rows: Vec<Value> = Vec::new();
    let mut known_keys: BTreeSet<(String, String)> = BTreeSet::new();
    for r in &opening_rows {
        let (debit, credit) = data::real_side(r);
        if debit == 0 && credit == 0 {
            continue;
        }
        let (dir_key, balance) = if debit > 0 {
            ("debit", debit as i128)
        } else {
            ("credit", credit as i128)
        };
        cat_names
            .entry(r.code.clone())
            .or_insert_with(|| r.category.clone());
        known_keys.insert((r.code.clone(), r.unit.clone()));
        let balance_text = fmt_i128(balance);
        let default_bands: Vec<Value> = (0..band_count)
            .map(|i| {
                if i == 0 {
                    json!(balance_text)
                } else {
                    json!("0.0000")
                }
            })
            .collect();
        let alloc = alloc_map.get(&(r.code.clone(), r.unit.clone(), dir_key.to_owned()));
        let (bands, source): (Vec<Value>, String) = match alloc {
            Some(x) if x.buckets.len() == band_count => (
                x.buckets
                    .iter()
                    .map(|b| Value::String(money::fmt(*b)))
                    .collect(),
                if x.source.is_empty() { "手工".to_owned() } else { x.source.clone() },
            ),
            _ => (default_bands.clone(), "默认起算".to_owned()),
        };
        let leaf_list = leaves_map.get(&(r.code.clone(), r.unit.clone())).cloned().unwrap_or_else(|| {
            let signed = if dir_key == "debit" { balance } else { -balance };
            vec![(
                r.code.clone(),
                if r.category.is_empty() {
                    data::name_of(c, &r.code).unwrap_or_default()
                } else {
                    r.category.clone()
                },
                signed,
            )]
        });
        let leaves: Vec<Value> = leaf_list
            .iter()
            .map(|(code, name, net)| {
                let shown_name = if name.is_empty() {
                    data::name_of(c, code).unwrap_or_default()
                } else {
                    name.clone()
                };
                json!({
                    "code": code,
                    "name": shown_name,
                    "dir": if *net > 0 { "借" } else { "贷" },
                    "balance": fmt_i128(net.abs()),
                })
            })
            .collect();
        rows.push(json!({
            "code": r.code,
            "name": r.category,
            "party": r.unit,
            "dir": if dir_key == "debit" { "借" } else { "贷" },
            "balance": balance_text,
            "bands": bands,
            "defaultBands": default_bands,
            "saved": alloc.is_some(),
            "source": source,
            "leaves": leaves,
        }));
    }
    // 已保存并核平的受控分解户（账面缺分户）：与已知分户同口径列示，可再次打开编辑/回查。
    let mut decomposed: Vec<data::OpeningDecompApplied> = Vec::new();
    for x in &allocations {
        let routed = routed_of(&x.code);
        let key = (routed.clone(), x.unit.clone());
        if known_keys.contains(&key) || x.buckets.len() != band_count {
            continue;
        }
        let balance: i128 = x.buckets.iter().map(|&b| b as i128).sum();
        if balance <= 0 {
            continue;
        }
        let balance_text = fmt_i128(balance);
        let default_bands: Vec<Value> = (0..band_count)
            .map(|i| {
                if i == 0 {
                    json!(balance_text)
                } else {
                    json!("0.0000")
                }
            })
            .collect();
        let bands: Vec<Value> = x
            .buckets
            .iter()
            .map(|b| Value::String(money::fmt(*b)))
            .collect();
        let raw_name = data::name_of(c, &x.code).unwrap_or_default();
        let cat_name = route_code(&x.code, &raw_name, &scope, bills)
            .map(|v| v.1.to_owned())
            .unwrap_or_else(|| {
                cat_names
                    .get(&routed)
                    .cloned()
                    .unwrap_or_default()
            });
        cat_names.entry(routed.clone()).or_insert_with(|| cat_name.clone());
        let dir_text = if x.direction == "debit" { "借" } else { "贷" };
        let source = if x.source.is_empty() { "手工".to_owned() } else { x.source.clone() };
        let basis = format!(
            "期初分解：显式身份 {}；依据 {}/{} 第{}行；合计 {} 与控制数核平",
            x.party_key.trim(),
            if x.file.is_empty() { "（未记文件）" } else { x.file.as_str() },
            if x.sheet.is_empty() { "（未记表名）" } else { x.sheet.as_str() },
            x.row,
            money::fmt(i64::try_from(balance).unwrap_or(i64::MAX)),
        );
        rows.push(json!({
            "code": routed,
            "name": cat_name,
            "party": x.unit,
            "dir": dir_text,
            "balance": balance_text,
            "bands": bands,
            "defaultBands": default_bands,
            "saved": true,
            "source": source,
            "leaves": [{
                "code": x.code,
                "name": raw_name,
                "dir": dir_text,
                "balance": balance_text,
            }],
            "extra": true,
            "decomposed": true,
            "partyKey": x.party_key,
            "file": x.file,
            "sheet": x.sheet,
            "row": x.row,
            "basis": basis,
        }));
        decomposed.push(data::OpeningDecompApplied {
            code: routed,
            unit: x.unit.clone(),
            direction: x.direction.clone(),
            amount: i64::try_from(balance).unwrap_or(i64::MAX),
        });
    }
    // 控制数与缺口：直接复用统一校验的真实方向分户口径与已核平分解金额，
    // 与保存、计算、导出完全一致；正反向分列，不混加借贷冒充余额。
    let effective = data::opening_effective_sides(&state, &decomposed)?;
    let mut controls_json: Vec<Value> = Vec::new();
    let mut gaps_json: Vec<Value> = Vec::new();
    for ((code, dir), (book, ctrl)) in effective {
        let nm = cat_names.get(&code).cloned().unwrap_or_else(|| {
            let raw_name = data::name_of(c, &code).unwrap_or_default();
            route_code(&code, &raw_name, &scope, bills)
                .map(|v| v.1.to_owned())
                .unwrap_or_default()
        });
        let item = json!({
            "code": code,
            "name": nm,
            "dir": if dir == "debit" { "借" } else { "贷" },
            "bookTotal": fmt_i128(book as i128),
            "controlTotal": fmt_i128(ctrl as i128),
            "gap": fmt_i128(book as i128 - ctrl as i128),
            "balanced": book == ctrl,
        });
        if ctrl > 0 || book > 0 {
            controls_json.push(item.clone());
        }
        if book != ctrl {
            gaps_json.push(item);
        }
    }
    let mut out = json!({
        "view": "opening",
        "startDate": date,
        "bandCount": band_count,
        "limitsDays": ctx.limits,
        "rows": rows,
        "controls": controls_json,
        "gaps": gaps_json,
    });
    let mut warnings: Vec<String> = Vec::new();
    if !invalid_aliases.is_empty() {
        warnings.push(format!(
            "有 {} 条客商归并规则无效或相互冲突，未套用，相关分户保留原始维度",
            invalid_aliases.len()
        ));
    }
    warnings.extend(notes.iter().cloned());
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    Ok(out)
}

// 多截止日载荷还带有首段副本，不能只校验 sections 而忽略外层旧版本。
fn check_trial_header(raw: &Value) -> Result<()> {
    if let Some(version) = raw["header"]["version"].as_str() {
        store::check_version(version)?;
    }
    Ok(())
}

/// 将试算载荷解析为各截止日段（单截止日为一个段，多截止日读 sections）。
fn trial_sections(raw: &Value) -> Result<Vec<store::Payload>> {
    check_trial_header(raw)?;
    match raw["sections"].as_array() {
        Some(list) if !list.is_empty() => list
            .iter()
            .map(|s| serde_json::from_value::<store::Payload>(s.clone()).map_err(Into::into))
            .collect(),
        _ => Ok(vec![serde_json::from_value::<store::Payload>(raw.clone())?]),
    }
}

/// 多截止日试算的整体状态：按候选编号去重，逐段摘要单列，避免跨段重复计数。
fn trial_global_status(parts: &[store::Payload]) -> Result<Value> {
    let first = parts
        .first()
        .and_then(|p| p.header.as_ref())
        .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
    let mut uniq: BTreeMap<&str, i64> = BTreeMap::new();
    let mut preview = false;
    let mut rows = 0usize;
    let mut cuts: Vec<String> = Vec::new();
    let mut secs: Vec<Value> = Vec::new();
    for p in parts {
        let h = p
            .header
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
        let sec_preview = h.preview || payload_preview(p);
        preview |= sec_preview;
        rows += h.rows;
        cuts.push(h.cutoff_date.clone());
        for d in &p.pending {
            uniq.insert(d.id.as_str(), d.amount);
        }
        let amt = money::seal(p.pending.iter().map(|d| d.amount as i128).sum())?;
        secs.push(json!({
            "cutoffDate": h.cutoff_date,
            "rows": h.rows,
            "pendingCount": p.pending.len(),
            "pendingAmount": money::fmt(amt),
            "preview": sec_preview,
            "exportable": !sec_preview,
        }));
    }
    let amount = money::seal(uniq.values().map(|v| *v as i128).sum())?;
    let last = parts
        .last()
        .and_then(|p| p.header.as_ref())
        .map(|h| h.cutoff_date.clone())
        .unwrap_or_default();
    Ok(json!({
        "view": "status",
        "state": "ready",
        "trial": true,
        "resultId": first.id,
        "startDate": first.start_date,
        "cutoffDate": last,
        "cutoffDates": cuts,
        "limitsDays": first.limits_days,
        "includeBills": first.include_bills,
        "subjectScope": &first.scope,
        "subjects": store::subject_list(first.include_bills, &first.scope),
        "preview": preview,
        "pendingCount": uniq.len(),
        "pendingAmount": money::fmt(amount),
        "exportable": !preview,
        "openingSource": first.opening_source,
        "rows": rows,
        "sections": secs,
    }))
}

/// 查询入口：mod.rs 负责全部视图分派、结果编号核对与多截止日分段解析。
pub fn query(c: &Connection, a: &Value) -> Result<Value> {
    let view = a["view"].as_str().unwrap_or("status").to_owned();
    let source = match a["source"].as_str() {
        None | Some("") | Some("saved") => "saved",
        Some("trial") => "trial",
        Some(other) => anyhow::bail!("结果来源必须是 saved 或 trial，读到“{other}”"),
    };
    ensure!(
        !a.get("cutoffDates").is_some_and(|v| !v.is_null()),
        "账龄查询不支持 cutoffDates，请用 cutoffDate 指定单个截止日（试算时单日字段与列表二选一）"
    );
    let cutoff = a["cutoffDate"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    if source == "saved" {
        // 核实视图独立判定当前结果有效性：残留旧 meta 时明确提示重算且保留人工历史。
        if view == "reviews" {
            return saved_reviews(c, a, cutoff.as_deref());
        }
        let explicit_rid = a["resultId"].as_str().filter(|s| !s.trim().is_empty());
        // 期初预览是独立设置视图：无编号时不依赖已存结果有效性，也不挂旧编号；
        // 显式带编号时按当前真实有效结果核对。
        if view == "opening" {
            if let Some(rid) = explicit_rid {
                match store::current_result(c) {
                    Ok(Some((h, _))) => ensure!(
                        h.id == rid,
                        "结果编号 {rid} 不符或已失效，请先读取当前状态再查询"
                    ),
                    Ok(None) => anyhow::bail!(
                        "结果编号 {rid} 不符或已失效，请先读取当前状态再查询"
                    ),
                    Err(e) => anyhow::bail!(
                        "结果编号 {rid} 不符或已失效，请先读取当前状态再查询（{e:#}）"
                    ),
                }
            }
            return opening_view(c, a);
        }
        // 保存读必须按真实有效结果核对版本与编号：旧版本、旧编号、跨账编号一律拒绝。
        let current = match store::current_result(c) {
            Ok(x) => x,
            Err(e) => {
                if let Some(rid) = explicit_rid {
                    anyhow::bail!(
                        "结果编号 {rid} 不符或已失效，请先读取当前状态再查询（{e:#}）"
                    );
                }
                return Err(e);
            }
        };
        if let Some(rid) = explicit_rid {
            ensure!(
                current.as_ref().is_some_and(|(h, _)| h.id == rid),
                "结果编号 {rid} 不符或已失效，请先读取当前状态再查询"
            );
        }
        if let Some((h, _)) = current.as_ref() {
            if let Some(given) = a["startDate"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                ensure!(
                    given == h.start_date,
                    "起算日 {given} 与结果起算日 {} 不符，不能用其他起算日替代",
                    h.start_date
                );
            }
        }
        match view.as_str() {
            "status" => {
                return match cutoff.as_deref() {
                    Some(d) => store::status_at(c, d),
                    None => store::status(c),
                };
            }
            _ => {}
        }
        // 已保存结果包含多个截止日时按 cutoffDate 解析对应段，再按该段查询；
        // 仍是已保存来源，不伪装成试算。
        if let Some((_, dates)) = &current {
            if dates.len() > 1 {
                let d = cutoff.clone().ok_or_else(|| {
                    anyhow::anyhow!(
                        "本结果包含 {} 个截止日（{}），请在 cutoffDate 指定其一",
                        dates.len(),
                        dates.join("、")
                    )
                })?;
                let section = store::read_section(c, &d)?;
                return query::run_payload(c, a, &section, false, true);
            }
        }
        return query::run(c, a, None);
    }
    // source = trial：试算来源只在同一请求内有效。
    let raw = &a["trial"];
    if raw.is_null() || !raw.is_object() {
        anyhow::bail!("本次请求没有临时试算结果；试算来源只在同一请求的试算步骤之后可用");
    }
    let parts = trial_sections(raw)?;
    let snapshot = trial_snapshot_json(raw, &parts)?;
    trial_query(c, a, &parts, Some(&snapshot))
}

struct TrialSnapshot {
    start_date: String,
    limits_days: Vec<i64>,
    include_bills: bool,
    scope: Vec<classify::ScopeItem>,
    allocations: Vec<input::Allocation>,
}

fn trial_snapshot_json(raw: &Value, parts: &[store::Payload]) -> Result<TrialSnapshot> {
    let first = parts
        .first()
        .and_then(|p| p.header.as_ref())
        .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
    let start_date = raw["startDate"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| first.start_date.clone());
    let limits_days = match raw.get("limitsDays") {
        Some(Value::Array(list)) => {
            list.iter()
                .map(|v| v.as_i64().ok_or_else(|| anyhow::anyhow!("试算分档上限无效")))
                .collect::<Result<Vec<_>>>()?
        }
        _ => first.limits_days.clone(),
    };
    let include_bills = raw["includeBills"].as_bool().unwrap_or(first.include_bills);
    let scope = match raw.get("subjectScope") {
        Some(v) if !v.is_null() => serde_json::from_value(v.clone())?,
        _ => first.scope.clone(),
    };
    let allocations = match raw.get("openingAllocations") {
        Some(v) if !v.is_null() => serde_json::from_value(v.clone())
            .map_err(|e| anyhow::anyhow!("试算期初分配快照无法解析：{e}"))?,
        _ => Vec::new(),
    };
    Ok(TrialSnapshot {
        start_date,
        limits_days,
        include_bills,
        scope,
        allocations,
    })
}

/// 真实类型试算结果的查询入口：直接使用同请求试算载荷，不再解析整包 JSON。
pub fn query_trial(c: &Connection, a: &Value, calc: &Calculated) -> Result<Value> {
    let snapshot = TrialSnapshot {
        start_date: calc.start_date.clone(),
        limits_days: calc.limits_days.clone(),
        include_bills: calc.include_bills,
        scope: calc.scope.clone(),
        allocations: calc.allocations.clone(),
    };
    trial_query(c, a, &calc.sections, Some(&snapshot))
}

fn trial_query(
    c: &Connection,
    a: &Value,
    parts: &[store::Payload],
    snapshot: Option<&TrialSnapshot>,
) -> Result<Value> {
    ensure!(
        !a.get("cutoffDates").is_some_and(|v| !v.is_null()),
        "账龄查询不支持 cutoffDates，请用 cutoffDate 指定单个截止日（试算时单日字段与列表二选一）"
    );
    let view = a["view"].as_str().unwrap_or("status").to_owned();
    let cutoff = a["cutoffDate"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    if parts.is_empty() {
        anyhow::bail!("试算结果没有结果段");
    }
    for p in parts {
        let h = p
            .header
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
        ensure!(
            h.version == store::VERSION,
            "试算结果版本已过期（结果版本 {}，当前版本 {}），请重新计算",
            h.version,
            store::VERSION
        );
    }
    let first_start = parts
        .first()
        .and_then(|p| p.header.as_ref())
        .map(|h| h.start_date.clone())
        .unwrap_or_default();
    let actual_start = snapshot.map(|s| s.start_date.clone()).unwrap_or(first_start);
    if let Some(given) = a["startDate"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        ensure!(
            given == actual_start,
            "起算日 {given} 与试算起算日 {actual_start} 不符，不能用其他起算日替代"
        );
    }
    let chosen: Option<&store::Payload> = match cutoff.as_deref() {
        Some(d) => Some(
            parts
                .iter()
                .find(|p| p.header.as_ref().is_some_and(|h| h.cutoff_date == d))
                .ok_or_else(|| {
                    let have: Vec<String> = parts
                        .iter()
                        .filter_map(|p| p.header.as_ref().map(|h| h.cutoff_date.clone()))
                        .collect();
                    anyhow::anyhow!("试算结果未包含截止日 {d}；可用截止日：{}", have.join("、"))
                })?,
        ),
        None => None,
    };
    if let Some(rid) = a["resultId"].as_str().filter(|s| !s.trim().is_empty()) {
        let ok = match chosen {
            Some(p) => p.header.as_ref().is_some_and(|h| h.id == rid),
            None => parts
                .iter()
                .any(|p| p.header.as_ref().is_some_and(|h| h.id == rid)),
        };
        ensure!(ok, "试算结果编号不符，请使用本次试算返回的 resultId");
    }
    match view.as_str() {
        "status" => {
            if parts.len() > 1 && chosen.is_none() {
                return trial_global_status(parts);
            }
            let t = chosen.unwrap_or(&parts[0]);
            return trial_status(t);
        }
        "reviews" => {
            let mut pendings_map: BTreeMap<String, flow::Pending> = BTreeMap::new();
            let mut results: Vec<engine::PartyResult> = Vec::new();
            match chosen {
                Some(p) => {
                    for d in &p.pending {
                        pendings_map.insert(d.id.clone(), d.clone());
                    }
                    results.extend(p.results.iter().cloned());
                }
                None => {
                    for p in parts {
                        for d in &p.pending {
                            pendings_map.insert(d.id.clone(), d.clone());
                        }
                        results.extend(p.results.iter().cloned());
                    }
                }
            }
            let pendings: Vec<flow::Pending> = pendings_map.into_values().collect();
            let header = chosen.and_then(|p| p.header.as_ref()).or_else(|| {
                parts.iter().filter_map(|p| p.header.as_ref()).max_by_key(|h| &h.cutoff_date)
            });
            return reviews_view(c, pendings, &results, header);
        }
        "opening" => {
            let mut out = if let Some(s) = snapshot {
                opening_view_with(
                    c,
                    &OpeningCtx {
                        date: &s.start_date,
                        limits: &s.limits_days,
                        include_bills: s.include_bills,
                        scope: &s.scope,
                        allocations: &s.allocations,
                    },
                    &[],
                )?
            } else {
                let h = parts
                    .first()
                    .and_then(|p| p.header.as_ref())
                    .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头"))?;
                opening_view_with(
                    c,
                    &OpeningCtx {
                        date: &h.start_date,
                        limits: &h.limits_days,
                        include_bills: h.include_bills,
                        scope: &h.scope,
                        allocations: &[],
                    },
                    &[],
                )?
            };
            // 试算期初同样保留临时标识，与已保存手册期初区分。
            out["trial"] = json!(true);
            return Ok(out);
        }
        _ => {}
    }
    if parts.len() > 1 && chosen.is_none() {
        let dates: Vec<String> = parts
            .iter()
            .filter_map(|p| p.header.as_ref().map(|h| h.cutoff_date.clone()))
            .collect();
        anyhow::bail!(
            "本次试算包含 {} 个截止日（{}），请在 cutoffDate 指定其一",
            dates.len(),
            dates.join("、")
        );
    }
    let t = chosen.unwrap_or(&parts[0]);
    query::run_payload(c, a, t, true, false)
}

/// 日初预览（只读，不运行核销）。
#[cfg(test)]
pub fn day_open_preview(c: &Connection, a: &Value) -> Result<Value> {
    let date = a["startDate"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| data::default_dates(c).unwrap_or_default().0);
    ensure!(!date.is_empty(), "账套尚未导入序时账");
    let saved = input::settings(c)?;
    let include_bills = excel::parse_bills_value(a, saved.as_ref())?;
    let scope = excel::parse_scope_value(a, saved.as_ref())?;
    data::preview_json_scoped(c, &date, &scope, include_bills)
}

struct OpeningRowInput {
    code: String,
    unit: String,
    direction: String,
    allocation: Option<input::Allocation>,
    imported: bool,
    confirmed: bool,
}

/// 期初行 → 期初分配。方向为借/贷（或 debit/credit），金额为元的十进制字符串，
/// 各档列数须与当前档位定义一致、各档合计须等于该行期初余额。
/// 区分“明确选择”与“默认起算”：上一版页面会把未手动的默认整行（来源“默认起算”）
/// 一并提交，这种未带标记的默认形状行按未编辑处理、不落分配；整行零档或
/// restore=true 表示明确恢复默认，移除旧分配。后续界面接入的 explicit / touched
/// 任一为 true，或来源为“手工 / 期初导入”时，即使全额落在第一档（与默认 0 天同形）
/// 也按明确指定档保存，不能因金额相同误删。
fn convert_opening(v: &Value, band_count: usize) -> Result<Vec<OpeningRowInput>> {
    let rows = v
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("期初分配应为数组"))?;
    let mut out = Vec::new();
    let mut seen: Vec<(String, String, String, String)> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let code = row["code"].as_str().unwrap_or("").trim().to_owned();
        let unit = row["party"]
            .as_str()
            .or_else(|| row["unit"].as_str())
            .unwrap_or("")
            .trim()
            .to_owned();
        ensure!(
            !code.is_empty() && !unit.is_empty(),
            "期初第 {} 行缺少科目编码或往来单位",
            i + 1
        );
        let direction = match row["dir"].as_str().or_else(|| row["direction"].as_str()).unwrap_or("") {
            "借" | "debit" => "debit",
            "贷" | "credit" => "credit",
            other => anyhow::bail!("期初第 {} 行方向应为借或贷，读到“{other}”", i + 1),
        };
        let bands = row["bands"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("期初第 {} 行缺少分档金额", i + 1))?;
        let mut buckets = Vec::new();
        for b in bands {
            let text = b.as_str().ok_or_else(|| {
                anyhow::anyhow!("期初第 {} 行分档金额应为元的十进制字符串", i + 1)
            })?;
            buckets.push(money::parse(text)?);
        }
        ensure!(
            buckets.len() == band_count,
            "期初第 {} 行分档列数（{}）与当前档位定义（{} 档）不符",
            i + 1,
            buckets.len(),
            band_count
        );
        ensure!(
            buckets.iter().all(|x| *x >= 0),
            "期初第 {} 行各档金额不能为负",
            i + 1
        );
        let total: i64 = money::seal(buckets.iter().map(|x| *x as i128).sum())
            .map_err(|_| anyhow::anyhow!("期初第 {} 行各档合计超出金额上限", i + 1))?;
        let source_raw = row["source"].as_str().unwrap_or("").trim().to_owned();
        let file = row["file"].as_str().unwrap_or_default().trim().to_owned();
        let sheet = row["sheet"].as_str().unwrap_or_default().trim().to_owned();
        let party_key = row["partyKey"]
            .as_str()
            .or_else(|| row["party_key"].as_str())
            .unwrap_or("")
            .trim()
            .to_owned();
        let confirmed = row["confirmed"].as_bool().unwrap_or(false);
        let imported = matches!(source_raw.as_str(), "导入" | "期初导入")
            || !file.is_empty()
            || !sheet.is_empty();
        let explicit = row["explicit"].as_bool().unwrap_or(false)
            || row["touched"].as_bool().unwrap_or(false);
        let restore = row["restore"].as_bool().unwrap_or(false);
        let default_shape = *buckets.first().unwrap_or(&0) == total
            && buckets.iter().skip(1).all(|x| *x == 0);
        let all_zero = buckets.iter().all(|x| *x == 0);
        if !all_zero && !restore {
            if let Some(balance) = row["balance"].as_str().filter(|s| !s.trim().is_empty()) {
                let parsed = money::parse(balance)?;
                ensure!(
                    parsed == total,
                    "期初第 {} 行各档合计 {} 与期初余额 {} 不符",
                    i + 1,
                    money::fmt(total),
                    money::fmt(parsed)
                );
            }
        }
        let dup = seen.iter().any(|(sc, su, sd, sk)| {
            sc == &code
                && su == &unit
                && sd == direction
                && (sk.is_empty()
                    || party_key.is_empty()
                    || data::party_keys_equivalent(sk, &party_key))
        });
        ensure!(
            !dup,
            "期初第 {} 行与前面重复（同科目、往来单位与方向）",
            i + 1
        );
        seen.push((code.clone(), unit.clone(), direction.to_owned(), party_key.clone()));
        if all_zero
            || restore
            || (!explicit && !imported && source_raw == "默认起算" && default_shape)
        {
            // 恢复默认或上一版页面提交的未手动默认整行：不落分配，合并时移除同户旧分配。
            out.push(OpeningRowInput {
                code,
                unit,
                direction: direction.to_owned(),
                allocation: None,
                imported: false,
                confirmed,
            });
            continue;
        }
        let source = match source_raw.as_str() {
            "" | "默认起算" => "手工".to_owned(),
            other => other.to_owned(),
        };
        out.push(OpeningRowInput {
            code: code.clone(),
            unit: unit.clone(),
            direction: direction.to_owned(),
            allocation: Some(input::Allocation {
                code,
                unit,
                direction: direction.to_owned(),
                buckets,
                source,
                file,
                sheet,
                row: row["row"].as_i64().unwrap_or(0),
                party_key,
                confirmed,
            }),
            imported,
            confirmed,
        });
    }
    Ok(out)
}

fn routed_opening_code(c: &Connection, code: &str, s: &input::Settings) -> String {
    let name = data::name_of(c, code).unwrap_or_default();
    route_code(code, &name, &s.subject_scope, s.include_bills)
        .map(|x| x.0.to_owned())
        .unwrap_or_else(|| code.to_owned())
}

/// 保存前列核对：每个明确提交的分户分配都必须与当前真实账面（起算日、规则、
/// 分户、借贷方向、分档合计）一致；账面缺分户时按 4.2.2 只接受显式身份的期初导入分解，
/// 且整表分解须覆盖全部已知户、全部控制数方向核平，不能自动凑差额；其他分户拒绝保存。
fn validate_opening_rows(
    c: &Connection,
    rows: &[OpeningRowInput],
    s: &input::Settings,
) -> Result<()> {
    let explicit: Vec<(usize, &input::Allocation, bool, bool)> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            r.allocation
                .as_ref()
                .map(|a| (i, a, r.imported, r.confirmed))
        })
        .collect();
    if explicit.is_empty() {
        return Ok(());
    }
    let import_mode = explicit.iter().any(|(_, _, imp, _)| *imp);
    let (aliases, _) = crate::analysis::active_aliases(c)?;
    let aliases: std::collections::HashMap<_, _> = aliases.into_iter().collect();
    let state = data::opening_check_state(
        c,
        &s.start_date,
        s.include_bills,
        &s.subject_scope,
        &aliases,
    )?;
    let band_count = s.limits_days.len() + 1;
    let mut seen_norm: Vec<(String, String, String, String)> = Vec::new();
    let mut routed_of: Vec<String> = Vec::with_capacity(explicit.len());
    let mut lines: Vec<data::OpeningCheckLine> = Vec::with_capacity(explicit.len());
    for (i, a, imported, confirmed) in &explicit {
        let routed = routed_opening_code(c, &a.code, s);
        let key_text = a.party_key.trim().to_owned();
        let dup = seen_norm.iter().any(|(rc, u, d, k)| {
            rc == &routed
                && u == &a.unit
                && d == &a.direction
                && (k.is_empty()
                    || key_text.is_empty()
                    || data::party_keys_equivalent(k, &key_text))
        });
        ensure!(
            !dup,
            "期初第 {} 行与前面重复（同一归集科目、往来单位与方向）",
            i + 1
        );
        seen_norm.push((
            routed.clone(),
            a.unit.clone(),
            a.direction.clone(),
            key_text,
        ));
        routed_of.push(routed.clone());
        lines.push(data::OpeningCheckLine {
            label: format!("期初第{}行", i + 1),
            raw_code: a.code.clone(),
            code: routed,
            unit: a.unit.clone(),
            direction: a.direction.clone(),
            buckets: a.buckets.clone(),
            party_key: a.party_key.clone(),
            imported: *imported,
            confirmed: *confirmed,
        });
    }
    let check = data::check_opening_lines(&state, band_count, &lines, true, false)?;
    if let Some(why) = check.reasons.iter().flatten().next() {
        anyhow::bail!("{why}，不能保存");
    }
    let mut covered: std::collections::BTreeSet<(String, String)> =
        std::collections::BTreeSet::new();
    let mut submitted_sums: BTreeMap<(String, String), i128> = BTreeMap::new();
    for (idx, (_, a, _, _)) in explicit.iter().enumerate() {
        let sum: i128 = a.buckets.iter().map(|v| *v as i128).sum();
        if !check.extra[idx] {
            covered.insert((routed_of[idx].clone(), a.unit.clone()));
        }
        *submitted_sums
            .entry((routed_of[idx].clone(), a.direction.clone()))
            .or_default() += sum;
    }
    if import_mode {
        // 整表导入：必须覆盖当前全部有余额分户。
        for ((code, unit), (debit, credit)) in &state.book {
            if *debit == 0 && *credit == 0 {
                continue;
            }
            ensure!(
                covered.contains(&(code.clone(), unit.clone())),
                "期初导入整表须覆盖当前起算日全部分户：缺少科目 {} 单位 {}",
                code,
                unit
            );
        }
        // 整表分解：每个有控制数的科目方向都必须与控制数核平（含账面缺分户的缺口科目）。
        for ((routed, dir), ctrl) in &state.controls {
            let sub = submitted_sums
                .get(&(routed.clone(), dir.clone()))
                .copied()
                .unwrap_or(0);
            ensure!(
                sub == *ctrl as i128,
                "期初导入整表分解未与控制数核平：科目 {} 方向 {} 提交合计 {} 与余额表控制数 {} 不一致（差 {}），不能保存",
                routed,
                if dir == "debit" { "借" } else { "贷" },
                fmt_i128(sub),
                money::fmt(*ctrl),
                fmt_i128(sub - *ctrl as i128)
            );
        }
    }
    Ok(())
}

/// 合并期初分配：保留同条件下已存的其他分配（仅变动项），提交行按归集码+单位+方向
/// 覆盖；默认/零档/restore 行移除对应旧分配以恢复默认；Excel 整表导入整表覆盖。
/// 更换起算日或分档定义后，旧条件下的分配原样保留但不带入本次规则；切回原条件时
/// 仍按原分档复用。
fn merge_opening(
    c: &Connection,
    rows: &[OpeningRowInput],
    old: Vec<input::Allocation>,
    old_metas: Vec<input::AllocationMeta>,
    s: &input::Settings,
) -> Vec<(input::Allocation, input::AllocationMeta)> {
    let same_cond = |m: &input::AllocationMeta| -> bool {
        m.start_date == s.start_date && m.limits == s.limits_days
    };
    let import_mode = rows.iter().any(|r| r.imported);
    let mut preserved: Vec<(input::Allocation, input::AllocationMeta)> = Vec::new();
    let mut order: Vec<(String, String, String)> = Vec::new();
    let mut map: BTreeMap<
        (String, String, String),
        (input::Allocation, input::AllocationMeta),
    > = BTreeMap::new();
    if !import_mode {
        for (a, m) in old.into_iter().zip(old_metas) {
            if !same_cond(&m) {
                preserved.push((a, m));
                continue;
            }
            let key = (
                routed_opening_code(c, &a.code, s),
                a.unit.clone(),
                a.direction.clone(),
            );
            if !map.contains_key(&key) {
                order.push(key.clone());
            }
            map.entry(key).or_insert((a, m));
        }
    }
    for r in rows {
        let key = (
            routed_opening_code(c, &r.code, s),
            r.unit.clone(),
            r.direction.clone(),
        );
        match &r.allocation {
            Some(a) => {
                if !map.contains_key(&key) {
                    order.push(key.clone());
                }
                map.insert(key, (a.clone(), input::allocation_meta(a, s)));
            }
            None => {
                map.remove(&key);
                order.retain(|k| k != &key);
            }
        }
    }
    let mut out = preserved;
    for k in order {
        if let Some(v) = map.remove(&k) {
            out.push(v);
        }
    }
    out
}

/// 保存设置：适配前端部分字段（日期、分档、票据开关、期初分配），与已存设置合并；
/// 期初行按元的十进制字符串与借/贷方向换算。同一事务内保存并清空当前结果；
/// 任何字段无效或与当前账面不符时整体不生效（原子无效不改）。save=false 时只校验不落库。
pub fn save_settings(c: &Connection, a: &Value) -> Result<Value> {
    let saved = input::settings(c)?;
    let defaults = data::default_dates(c).ok();
    // 只有请求中明确给出的日期才算手选；未给出时沿用已存手选日期，否则按当前账套
    // 默认起止日动态取值，不把默认日期固化进设置，追加更早年度或更晚期间后自动覆盖。
    let explicit_start = a["startDate"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let explicit_cutoff = a["cutoffDate"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let (start, start_pinned) = match explicit_start {
        Some(v) => (v, true),
        None => match saved.as_ref() {
            Some(s) => (s.start_date.clone(), s.start_pinned),
            None => (
                defaults.as_ref().map(|d| d.0.clone()).unwrap_or_default(),
                false,
            ),
        },
    };
    let (cutoff, cutoff_pinned) = match explicit_cutoff {
        Some(v) => (v, true),
        None => match saved.as_ref() {
            Some(s) => (s.cutoff_date.clone(), s.cutoff_pinned),
            None => (
                defaults.as_ref().map(|d| d.1.clone()).unwrap_or_default(),
                false,
            ),
        },
    };
    ensure!(
        !start.is_empty() && !cutoff.is_empty(),
        "账套尚未导入序时账，无法确定起止日"
    );
    parse_date(&start)?;
    parse_date(&cutoff)?;
    ensure!(start <= cutoff, "起算日 {start} 晚于截止日 {cutoff}");
    ensure_available_range(c, &start, std::slice::from_ref(&cutoff))?;
    let limits = resolve_limits(a, saved.as_ref())?;
    buckets::Buckets::from_limits(&limits)?;
    let bills = a["includeBills"]
        .as_bool()
        .or_else(|| saved.as_ref().map(|s| s.include_bills))
        .unwrap_or(false);
    let scope = resolve_scope(a, saved.as_ref())?;
    classify::validate_scope(&scope)?;
    let settings = input::Settings {
        start_date: start,
        cutoff_date: cutoff,
        limits_days: limits,
        include_bills: bills,
        subject_scope: scope,
        start_pinned,
        cutoff_pinned,
    };
    let rows: Option<Vec<OpeningRowInput>> = match a.get("opening") {
        None | Some(Value::Null) => None,
        Some(v) => Some(convert_opening(v, settings.limits_days.len() + 1)?),
    };
    if a["save"].as_bool() == Some(false) {
        // 只校验不落库：未确认的修改不生效。
        if let Some(rs) = &rows {
            validate_opening_rows(c, rs, &settings)?;
        }
        return Ok(json!({"validated": true}));
    }
    let before_rev = input::revision(c)?;
    let tx = c.unchecked_transaction()?;
    if let Some(rs) = &rows {
        validate_opening_rows(&tx, rs, &settings)?;
    }
    input::save_settings(&tx, &settings)?;
    if let Some(rs) = &rows {
        let (old, old_metas) = input::allocations_raw(&tx)?;
        let merged = merge_opening(&tx, rs, old, old_metas, &settings);
        input::save_allocations_with_metas(&tx, &merged)?;
    }
    tx.commit()?;
    let revision = input::revision(c)?;
    Ok(json!({
        "saved": true,
        "cleared": revision != before_rev,
        "revision": revision
    }))
}

/// 从可信候选/历史行号定位原始凭证、日期、方向、金额与原始客商，写入不可变证据。
fn review_evidence_for_rows(
    c: &Connection,
    rows: &[i64; 2],
    have_dst: bool,
    saved: Option<&input::Settings>,
) -> Result<input::ReviewEvidence> {
    let scope = saved.map(|s| s.subject_scope.clone()).unwrap_or_default();
    let bills = saved.map(|s| s.include_bills).unwrap_or(false);
    let (aliases, _) = crate::analysis::active_aliases(c)?;
    let aliases: std::collections::HashMap<_, _> = aliases.into_iter().collect();
    let ids: Vec<i64> = rows
        .iter()
        .enumerate()
        .filter(|(slot, id)| **id > 0 && (*slot == 0 || have_dst))
        .map(|(_, id)| *id)
        .collect();
    let anchors = entry_anchors(c, &ids, &aliases, &scope, bills)?;
    let mut ev = input::ReviewEvidence::default();
    for slot in 0..2 {
        if slot == 1 && !have_dst {
            continue;
        }
        let id = rows[slot];
        let an = anchors
            .get(&id)
            .ok_or_else(|| anyhow::anyhow!("原账行 {id} 不存在或已停用，无法保留可追溯证据"))?;
        if slot == 0 {
            ev.src_voucher = an.label.clone();
            ev.src_voucher_key = an.v.clone();
            ev.src_date = an.day.clone();
            ev.src_dir = an.dir.clone();
            ev.src_amount = an.amount;
            ev.src_party = an.unit.clone();
            ev.src_code = an.raw_code.clone();
        } else {
            ev.dst_voucher = an.label.clone();
            ev.dst_voucher_key = an.v.clone();
            ev.dst_date = an.day.clone();
            ev.dst_dir = an.dir.clone();
            ev.dst_amount = an.amount;
            ev.dst_party = an.unit.clone();
            ev.dst_code = an.raw_code.clone();
        }
    }
    Ok(ev)
}

/// 多行候选明确选择转出/转入原账行后的复核：两行必须存在、记账顺序正确，
/// 承接金额不超过所选方向当前可承接金额（红字归一化口径与计算一致）；
/// 借贷方向不唯一时必须明确原款方向，不能自动猜定。
fn validate_review_pair(
    c: &Connection,
    id: &str,
    src: i64,
    dst: i64,
    amount: i64,
    origin_direction: &str,
) -> Result<()> {
    ensure!(
        src > 0 && dst > 0 && src != dst,
        "待核实事项 {id} 须明确选择不同的转出原账行与转入原账行"
    );
    let load = |row: i64| -> Result<(String, String, i64, i64)> {
        c.query_row(
            "SELECT coalesce(day,''),coalesce(code,''),coalesce(dr,0),coalesce(cr,0)
             FROM entries WHERE k='J' AND id=?",
            [row],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(|e| anyhow::anyhow!("所选原账行 {row} 不存在或已停用，不能核实：{e}"))
    };
    let (sday, scode, sdr, scr) = load(src)?;
    let (tday, tcode, tdr, tcr) = load(dst)?;
    ensure!(
        sday.as_str() <= tday.as_str(),
        "往来转移的记账顺序有误：转出行 {src}（{sday}）晚于转入行 {dst}（{tday}）"
    );
    ensure!(
        classify::code_text(&scode) != "1121" && classify::code_text(&tcode) != "1121",
        "应收票据行不能按转户确认承接，请选择真实转出与转入原账行"
    );
    let sides_of = |dr: i64, cr: i64| -> (i64, i64) {
        (
            dr.max(0) + (-cr).max(0),
            cr.max(0) + (-dr).max(0),
        )
    };
    let (sd, sc) = sides_of(sdr, scr);
    let (td, tc) = sides_of(tdr, tcr);
    let want = match origin_direction.trim() {
        "借方" => Some(1i64),
        "贷方" => Some(-1i64),
        _ => None,
    };
    let mut dirs: Vec<i64> = Vec::new();
    for side in [-1i64, 1] {
        if want.is_some_and(|w| w != side) {
            continue;
        }
        let s_room = if -side == 1 { sd } else { sc };
        let t_room = if side == 1 { td } else { tc };
        if s_room >= amount && t_room >= amount {
            dirs.push(side);
        }
    }
    ensure!(
        !dirs.is_empty(),
        "待核实事项 {id} 所选原账行 {src} → {dst} 可用份额不足或借贷方向不适配，不能承接金额 {amount}",
        amount = money::fmt(amount)
    );
    ensure!(
        dirs.len() == 1,
        "待核实事项 {id} 所选原账行 {src} → {dst} 借贷方向不明确，请明确选择原款方向（借方/贷方）后再承接"
    );
    Ok(())
}

/// 保存人工核实判断：类别、双方原账行与可承接份额只按当前结果候选（或同号已保存
/// 历史及其证据）还原，不接受界面自填重定向；实际保存双方原始证据。同一事务清空
/// 当前结果并递增修订号，写入后能从核实记录回看改判；无结果时仍可按历史改判。
pub fn save_review(c: &Connection, a: &Value) -> Result<Value> {
    let id = a["id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("核实记录缺少事项编号"))?
        .to_owned();
    let decision = a["decision"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("核实决定缺少 decision"))?
        .to_owned();
    ensure!(
        matches!(
            decision.as_str(),
            "承接原款" | "按新款计龄" | "排除" | "退回待核实"
        ),
        "核实决定必须是承接原款、按新款计龄、排除或退回待核实"
    );
    let basis = a["basis"].as_str().unwrap_or_default().trim().to_owned();
    ensure!(
        !basis.is_empty() || decision == "退回待核实",
        "登记判断须填写依据；退回待核实可留空"
    );
    let saved = input::settings(c)?;
    let date = a["cutoffDate"]
        .as_str()
        .filter(|s| !s.trim().is_empty());
    // 有效结果判定须经输入/历史/依据与分块核对；旧 meta 残留不得当作可提交候选。
    let current_state = store::current_result(c);
    let has_result = matches!(&current_state, Ok(Some(_)));
    let pending_read = match &current_state {
        Ok(Some(_)) => store::read_pending(c, date),
        Ok(None) => Ok(Vec::new()),
        Err(e) => Err(anyhow::anyhow!("{e:#}")),
    };
    let cand = match &pending_read {
        Ok(list) => list.iter().find(|p| p.id == id).cloned(),
        Err(_) => None,
    };
    let pick_src = a["sourceRow"].as_i64().or_else(|| a["source_row"].as_i64());
    let pick_dst = a["targetRow"].as_i64().or_else(|| a["target_row"].as_i64());
    let prior = input::reviews_with_evidence(c)?
        .into_iter()
        .rev()
        .find(|(r, _)| r.id == id);
    let prior_share = prior.as_ref().map(|(_, pe)| pe.share).unwrap_or(0);
    // 无当前结果时（首个判断已清空结果或旧结果残留失效）同批原始凭证待办来自快照；
    // 必须是当前修订号、导入历史、当前生效条件且每条原始证据仍唯一对应当前原账行。
    let snap_base: Option<input::PendingSnapshot> =
        if !has_result && cand.is_none() {
            input::pending_snapshot(c)?
        } else {
            None
        };
    let snap_item = snap_base
        .as_ref()
        .and_then(|s| s.items.iter().find(|it| it.pending.id == id).cloned());
    let cand_is_result = cand.is_some();
    let from_result_cand = cand_is_result;
    let ticket_check = |kind: &str| -> Result<()> {
        if kind == "票据确认"
            && !matches!(decision.as_str(), "承接原款" | "按新款计龄" | "退回待核实")
        {
            anyhow::bail!("票据确认事项只能选择承接原款、按新款计龄或退回待核实");
        }
        if kind == "暂估冲回" && decision != "退回待核实" {
            anyhow::bail!(
                "暂估缺口只能按剩余金额核实原批次，不能保存“{}”；请退回待核实后按原账核对处理，避免永久重算失败",
                decision
            );
        }
        Ok(())
    };
    let pick_multi = |p: &flow::Pending| -> Result<(i64, i64)> {
        match (pick_src, pick_dst) {
            (Some(s), Some(t)) => {
                ensure!(
                    p.rows.contains(&s),
                    "转出原账行 {s} 不在本待核实候选的原账行中，不能选用"
                );
                ensure!(
                    p.rows.contains(&t),
                    "转入原账行 {t} 不在本待核实候选的原账行中，不能选用"
                );
                ensure!(s != t, "转出原账行与转入原账行不能相同");
                Ok((s, t))
            }
            (None, None) if decision == "退回待核实" => Ok((0, 0)),
            _ => anyhow::bail!(
                "待核实事项 {} 为 {} 行候选，须明确选择转出原账行和转入原账行后才能{}，不能默认取前两行",
                p.id,
                p.rows.len(),
                decision
            ),
        }
    };
    let (kind, source_row, target_row, max_amount, mut amount, evidence, pending_rows, pair_check) =
        if let Some(p) = cand {
            let kind = kind_of_pending(&p.id);
            ticket_check(&kind)?;
            ensure!(!p.rows.is_empty(), "待核实事项 {id} 缺少原账行，资料不足");
            let share = if prior_share > 0 { prior_share } else { p.amount };
            if p.rows.len() > 2 {
                let (src, dst) = pick_multi(&p)?;
                let mut ev = if src > 0 && dst > 0 {
                    review_evidence_for_rows(c, &[src, dst], true, saved.as_ref())?
                } else {
                    input::ReviewEvidence::default()
                };
                ev.share = share;
                let keep = if decision == "退回待核实" { p.rows.clone() } else { Vec::new() };
                (kind, src, dst, share, p.amount, ev, keep, decision != "退回待核实")
            } else {
                if decision != "退回待核实" {
                    ensure!(
                        p.rows.len() >= 2,
                        "待核实事项 {id} 只定位到单边原账行，资料不足不能{decision}"
                    );
                }
                let src = p.rows[0];
                let dst = if p.rows.len() > 1 { p.rows[1] } else { p.rows[0] };
                let mut ev =
                    review_evidence_for_rows(c, &[src, dst], p.rows.len() > 1, saved.as_ref())?;
                ev.share = share;
                (kind, src, dst, share, p.amount, ev, Vec::new(), false)
            }
        } else if let Some(it) = snap_item {
            ensure!(
                input::verify_snapshot_item(c, &it)?,
                "待核实事项 {id} 的原始凭证在当前账套中无法唯一核对（可能已重导或变账），不能按旧行号提交，请重新计算后核实"
            );
            let p = it.pending;
            let kind = kind_of_pending(&p.id);
            ticket_check(&kind)?;
            ensure!(!p.rows.is_empty(), "待核实事项 {id} 缺少原账行，资料不足");
            let share = if it.evidence.share > 0 {
                it.evidence.share
            } else if prior_share > 0 {
                prior_share
            } else {
                p.amount
            };
            if p.rows.len() > 2 {
                let (src, dst) = pick_multi(&p)?;
                let mut ev = if src > 0 && dst > 0 {
                    review_evidence_for_rows(c, &[src, dst], true, saved.as_ref())?
                } else {
                    input::ReviewEvidence::default()
                };
                ev.share = share;
                let keep = if decision == "退回待核实" { p.rows.clone() } else { Vec::new() };
                (kind, src, dst, share, p.amount, ev, keep, decision != "退回待核实")
            } else {
                if decision != "退回待核实" {
                    ensure!(
                        p.rows.len() >= 2,
                        "待核实事项 {id} 只定位到单边原账行，资料不足不能{decision}"
                    );
                }
                let src = p.rows[0];
                let dst = if p.rows.len() > 1 { p.rows[1] } else { p.rows[0] };
                let mut ev =
                    review_evidence_for_rows(c, &[src, dst], p.rows.len() > 1, saved.as_ref())?;
                ev.share = share;
                (kind, src, dst, share, p.amount, ev, Vec::new(), false)
            }
        } else if let Some((pr, pe)) = prior {
            let kind = pr.kind.clone();
            ticket_check(&kind)?;
            // 原始份额（首次确认时的额度）：100 中先确认 40 再改 60 仍按原 100 核。
            let limit = if pe.share > 0 { pe.share } else { pr.amount };
            let (sr, tr, mut ev) = if !pe.has_any() {
                // 空证据旧决定不得用旧行号自动继承，也不能把旧行号当前指向的
                // 新分录改绑成新证据；只允许退回待核实，其他改判须重新核实候选。
                ensure!(
                    decision == "退回待核实",
                    "历史核实记录 {id} 缺少原始票面证据，不能按旧行号继承或改绑，请先退回待核实并重新核实原账后再登记"
                );
                (pr.source_row, pr.target_row, input::ReviewEvidence::default())
            } else // 旧证据必须能在当前账套唯一定位双方原账行；定位不到或重导后行号
            // 失效时不得退回旧行号硬改绑，只允许退回待核实。
            if decision == "退回待核实" {
                let ev = pe.clone();
                match input::locate_evidence(c, &pe)? {
                    Some((s, t)) => (s, t, ev),
                    None => (pr.source_row, pr.target_row, ev),
                }
            } else {
                let (s, t) = input::locate_evidence(c, &pe)?.ok_or_else(|| {
                    anyhow::anyhow!(
                        "历史核实记录 {id} 的原始凭证在当前账套中无法唯一定位（可能已重导或变账），不能按旧行号改判；请先退回待核实并重新核实原账后再登记"
                    )
                })?;
                ensure!(
                    s > 0 && t > 0 && s != t,
                    "待核实事项 {id} 只定位到单边原账行，资料不足不能{decision}"
                );
                // 用当前唯一核对后的行重新生成证据，防止旧行号与输入被改绑。
                let ev = review_evidence_for_rows(c, &[s, t], true, saved.as_ref())?;
                (s, t, ev)
            };
            if decision != "退回待核实" {
                ensure!(
                    sr > 0 && tr > 0 && sr != tr,
                    "待核实事项 {id} 只定位到单边原账行，资料不足不能{decision}"
                );
            }
            ev.share = limit;
            (kind, sr, tr, limit, pr.amount, ev, Vec::new(), false)
        } else {
            match pending_read {
                Err(e) => return Err(e),
                Ok(_) => {
                    if input::snapshot_stale_by_history(c, &id)? {
                        anyhow::bail!(
                            "待核实事项 {id} 的原始凭证在当前账套中无法唯一核对（可能已重导或变账），不能按旧行号提交，请重新计算后核实"
                        );
                    }
                    anyhow::bail!("待核实事项 {id} 不存在或已处理，不能直接登记判断");
                }
            }
        };
    // 界面回传的类别与行号若与还原结果不符一律拒绝，避免自填重定向。
    if let Some(k) = a["kind"].as_str().filter(|s| !s.trim().is_empty()) {
        ensure!(
            k == kind,
            "核实类别须按待核实候选或历史记录还原，不能手工指定"
        );
    }
    if let Some(v) = a["sourceRow"].as_i64().or_else(|| a["source_row"].as_i64()) {
        ensure!(
            v == source_row,
            "转出原账行须按待核实候选或历史记录还原，不能手工指定"
        );
    }
    if let Some(v) = a["targetRow"].as_i64().or_else(|| a["target_row"].as_i64()) {
        ensure!(
            v == target_row,
            "转入原账行须按待核实候选或历史记录还原，不能手工指定"
        );
    }
    if let Some(text) = a["amount"].as_str().filter(|s| !s.trim().is_empty()) {
        amount = money::parse(text)?;
    } else if let Some(v) = a["amount"].as_i64() {
        amount = v;
    }
    ensure!(amount >= 0, "核实金额不能为负");
    if decision != "退回待核实" {
        ensure!(amount > 0, "核实金额必须大于零");
    }
    ensure!(
        amount <= max_amount,
        "核实金额 {} 超过可承接份额 {}，不能超额确认",
        money::fmt(amount),
        money::fmt(max_amount)
    );
    let origin_direction = review_text(a, &["originDirection", "origin_direction", "原款方向"]);
    if pair_check {
        validate_review_pair(c, &id, source_row, target_row, amount, &origin_direction)?;
    }
    let time: String =
        c.query_row("SELECT datetime('now','localtime')", [], |r| r.get(0))?;
    let r = input::Review {
        id,
        kind,
        source_row,
        target_row,
        amount,
        basis,
        decision,
        batch: a["batch"].as_str().unwrap_or_default().to_owned(),
        reversal: review_text(a, &["reversal", "冲回原事项编号"]),
        order_basis: review_text(a, &["orderBasis", "order_basis", "顺序依据"]),
        origin_direction,
        time,
        prior: String::new(),
        pending_rows,
    };
    let before_rev = input::revision(c)?;
    let tx = c.unchecked_transaction()?;
    input::save_review_with_evidence(&tx, &r, &evidence)?;
    // 首个判断清空结果后保留同批剩余待办（含原始证据与多行整组证据），供连续处置；
    // 重导、变账或改设置后导入历史/修订号/条件变化即失效，不按旧行号提交。
    if from_result_cand || snap_base.is_some() {
        let mut items: Vec<input::PendingSnapshotItem> = Vec::new();
        if from_result_cand {
            if let Ok(list) = &pending_read {
                for p in list.iter().filter(|p| p.id != r.id) {
                    if p.rows.is_empty() {
                        continue;
                    }
                    if p.rows.len() > 2 {
                        let mut row_evidence = Vec::new();
                        let mut ok = true;
                        for row in &p.rows {
                            match review_evidence_for_rows(&tx, &[*row, 0], false, saved.as_ref()) {
                                Ok(ev) => row_evidence.push(ev),
                                Err(_) => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            items.push(input::PendingSnapshotItem {
                                pending: p.clone(),
                                evidence: input::ReviewEvidence::default(),
                                row_evidence,
                            });
                        }
                        continue;
                    }
                    let src = p.rows[0];
                    let dst = if p.rows.len() > 1 { p.rows[1] } else { src };
                    if let Ok(mut ev) = review_evidence_for_rows(
                        &tx,
                        &[src, dst],
                        p.rows.len() > 1,
                        saved.as_ref(),
                    ) {
                        ev.share = p.amount;
                        items.push(input::PendingSnapshotItem {
                            pending: p.clone(),
                            evidence: ev,
                            row_evidence: Vec::new(),
                        });
                    }
                }
            }
        } else if let Some(base) = &snap_base {
            for it in &base.items {
                if it.pending.id == r.id {
                    continue;
                }
                if input::verify_snapshot_item(&tx, it)? {
                    items.push(it.clone());
                }
            }
        }
        let snap = input::PendingSnapshot {
            settings: saved.clone(),
            revision: input::revision(&tx)?,
            history: history_of(&tx)?,
            items,
        };
        input::save_pending_snapshot(&tx, &snap)?;
    }
    tx.commit()?;
    let revision = input::revision(c)?;
    Ok(json!({
        "ok": true,
        "saved": true,
        "cleared": revision != before_rev,
        "revision": revision
    }))
}

/// 保存核实时取可选文本字段（兼容中英文键名，空值视为未填写）。
fn review_text(a: &Value, keys: &[&str]) -> String {
    keys.iter()
        .filter_map(|k| a.get(*k).and_then(|v| v.as_str()))
        .find(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// 待核实事项编号 → 判断类别。
fn kind_of_pending(id: &str) -> String {
    if id.starts_with("票据:") {
        "票据确认".to_owned()
    } else if id.starts_with("暂估") {
        "暂估冲回".to_owned()
    } else {
        "转户确认".to_owned()
    }
}

/// 保存期初分配（同事务清空当前结果）。设置与期初应统一走 save_settings 一次事务。
#[cfg(test)]
pub fn save_allocations(c: &Connection, a: &Value) -> Result<Value> {
    let list: Vec<input::Allocation> = serde_json::from_value(a.clone())?;
    if !list.is_empty() {
        if let Some(s) = input::settings(c)? {
            let need = s.limits_days.len() + 1;
            for (i, x) in list.iter().enumerate() {
                ensure!(
                    x.buckets.len() == need,
                    "期初分配第 {} 行分档列数（{}）与当前档位定义（{} 档）不符",
                    i + 1,
                    x.buckets.len(),
                    need
                );
            }
        }
    }
    let tx = c.unchecked_transaction()?;
    input::save_allocations(&tx, &list)?;
    tx.commit()?;
    Ok(json!({"saved": true, "revision": input::revision(c)?}))
}

/// 导账共用提交点调用：清空本账套全部账龄结果（人工输入保留）。
#[cfg(test)]
pub fn clear(c: &Connection) -> Result<()> {
    store::clear(c)
}

#[cfg(test)]
#[path = "账龄测试.rs"]
mod 账龄测试;
