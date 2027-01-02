// 结果存储：复用 analysis_results（kind='账龄'），分块压缩存放；一个账套任一时间只保存一份当前结果。
//
// 存放布局（一次事务内先清除旧账龄记录，再写完整分块和结果头，提交前核对块数）：
// * `{id}:meta`          结果头与附加信息（多截止日、每段块数/行数、待核实金额、存储依据）。
// * `{id}:{日}:rp{i}`    分户结果。单一大户的批次条目按字节上限拆块，续块以 More 行承接。
// * `{id}:{日}:rc{i}`    承接与证据记录；`pd{i}` 待核实；`rs{i}` 重分类；`of{i}` 对抵。
// * `{id}:{日}:misc`     勾稽与警告。
//
// 读取时核对编号、日期与导入历史；残缺、损坏或清理残留一律明确报错，不返回半张表，
// 也不伪装成“尚未计算”。状态读取只打开结果头，不反序列化整本、不重扫序时账。

use super::engine::{Entry, PartyResult as AgingResult};
use super::flow::{Pending, Record};
use super::offset::{OffsetRecord, ReclassRecord};
use anyhow::{ensure, Context, Result};
use flate2::read::ZlibDecoder;
use rusqlite::{Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::time::{SystemTime, UNIX_EPOCH};

const KIND: &str = "账龄";
/// 当前账龄结果算法版本；版本不符的历史结果一律失效拒读，需手动重新计算。
pub(crate) const VERSION: &str = "2.3.0-1";

/// 每块最多分户行数（分户、批次、记录、待核实、重分类与对抵按块存放）。
const CHUNK_ROWS: usize = 256;
/// 每块序列化字节上限：单一大户的批次条目也会被拆开，避免任何一块无限膨胀。
const CHUNK_BYTES: usize = 2 * 1024 * 1024;

/// 结果头。原始导入编号另存，读、翻页、联查、导出都核对。
/// 对外 JSON 键为 camelCase（试算载荷与保存段共用同一形状）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    pub id: String,             // 结果编号
    pub version: String,        // 算法版本
    pub start_date: String,
    pub cutoff_date: String,
    pub limits_days: Vec<i64>,
    pub include_bills: bool,
    pub scope: Vec<super::classify::ScopeItem>,
    pub input_revision: i64,    // 计算时的输入修订号
    pub import_history: i64,    // 计算时的导入历史编号
    pub finished_at: String,    // 完成时间（试算为空）
    pub preview: bool,          // 有待核实事项时为预览性质
    pub pending_count: usize,
    pub chunks: usize,          // 兼容字段：分户结果块数
    pub rows: usize,            // 分户总数
    pub opening_source: String, // 期初依据说明：默认起算 | 指定日期 | 期初分档
}

/// 单个截止日的分块信息（与结果头一起存放，供状态与分段读取核对）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SectionInfo {
    pub date: String,
    pub blocks: usize,          // 本段全部数据块数（不含结果头）
    pub result_parts: usize,    // 分户结果块数
    pub records_parts: usize,
    pub pending_parts: usize,
    pub reclass_parts: usize,
    pub offsets_parts: usize,
    pub rows: usize,            // 本段分户行数
    pub pending_amount: i64,    // 本段待核实影响金额（万分之一元）
    #[serde(default)]
    pub pending_count: usize,   // 本段待核实候选数
    #[serde(default)]
    pub preview: bool,          // 本段是否为预览（待核实或阻塞项）
    #[serde(default)]
    pub header: Option<Header>, // 本段自己的结果头（截止日、行数、待核实与预览）
}

/// 结果头附加信息：多截止日与存储依据（结果头公共字段保持不变，供查询与导出共用）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct MetaExtra {
    cutoff_dates: Vec<String>,
    basis: String,
    sections: Vec<SectionInfo>,
    #[serde(default)]
    digest: String,
    #[serde(default)]
    pending_amount: i64, // 全部截止日按候选编号去重后的待核实影响金额
    #[serde(default)]
    deps: Option<super::BasisDeps>, // 结果发布时固定的实际参与依据快照
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Meta {
    header: Header,
    extra: MetaExtra,
}

/// 完整结果载荷（分块前，单个截止日一段）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Payload {
    pub header: Option<Header>,
    pub results: Vec<AgingResult>,
    pub records: Vec<Record>,
    pub pending: Vec<Pending>,
    pub reclass: Vec<ReclassRecord>,
    pub offsets: Vec<OffsetRecord>,
    pub reconcile: Value,
    pub warnings: Vec<String>,
}

/// 分户结果块行：单一大户条目拆块时以 More 续行承接，读取按序并回，禁止跨块错位。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ResultPart {
    Full(AgingResult),
    More {
        code: String,
        unit: String,
        direction: String,
        entries: Vec<Entry>,
    },
}

/// 保存规格（由试算结果头与请求复核得出）。
#[derive(Debug, Clone)]
pub struct SaveSpec {
    pub start_date: String,
    pub cutoff_dates: Vec<String>,
    pub limits_days: Vec<i64>,
    pub include_bills: bool,
    pub scope: Vec<super::classify::ScopeItem>,
    pub input_revision: i64,
    pub opening_source: String,
}

/// 清空本账套全部账龄结果。仅清 kind='账龄'，其他分析结果不受影响；人工输入不在本表。
/// 未使用过账龄的账套没有结果表，直接跳过（不为它建表）。
pub fn clear(c: &Connection) -> Result<()> {
    crate::db::saved::aging_clear(c)?;
    // 旧批次待办快照随结果一并清除：清空再计算不能复用旧批次，人工核实记录保留。
    super::input::clear_pending_snapshot(c)?;
    Ok(())
}

fn result_id(start: &str, cutoff: &str, basis: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    basis.hash(&mut h);
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    format!("{start}:{cutoff}:{stamp}:{:08x}", h.finish())
}

fn ymd(date: &str) -> Result<i64> {
    let d = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map_err(|e| anyhow::anyhow!("截止日 {date} 无法识别：{e}"))?;
    Ok(d.format("%Y%m%d").to_string().parse()?)
}

fn history_id(c: &Connection) -> Result<i64> {
    Ok(c.query_row("SELECT coalesce(max(id),0) FROM history", [], |r| r.get(0))?)
}

/// 按行数与字节上限切块（单条超限的记录独占一块，不再拆分记录内部）。
fn chunked<T: Serialize>(items: &[T]) -> Result<Vec<Vec<&T>>> {
    let mut out: Vec<Vec<&T>> = Vec::new();
    let mut cur: Vec<&T> = Vec::new();
    let mut bytes = 0usize;
    for it in items {
        let b = serde_json::to_vec(it)?.len();
        if !cur.is_empty() && (cur.len() >= CHUNK_ROWS || bytes + b > CHUNK_BYTES) {
            out.push(std::mem::take(&mut cur));
            bytes = 0;
        }
        bytes += b;
        cur.push(it);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

/// 分户结果切块：常规按行数与字节上限；单一大户批次条目超限时按条目拆块，
/// 首块保留完整汇总字段，续块以 More 行携带剩余条目（读取按序并回）。
fn result_chunks(results: &[AgingResult]) -> Result<Vec<Vec<ResultPart>>> {
    let mut out: Vec<Vec<ResultPart>> = Vec::new();
    let mut cur: Vec<ResultPart> = Vec::new();
    let mut bytes = 0usize;
    fn flush(cur: &mut Vec<ResultPart>, out: &mut Vec<Vec<ResultPart>>, bytes: &mut usize) {
        if !cur.is_empty() {
            out.push(std::mem::take(cur));
            *bytes = 0;
        }
    }
    for r in results {
        let full = serde_json::to_vec(r)?.len();
        if full <= CHUNK_BYTES {
            if !cur.is_empty() && (cur.len() >= CHUNK_ROWS || bytes + full > CHUNK_BYTES) {
                flush(&mut cur, &mut out, &mut bytes);
            }
            bytes += full;
            cur.push(ResultPart::Full(r.clone()));
            continue;
        }
        // 单一大户：按条目切块，任何一块不超上限。
        let mut head = r.clone();
        let entries = std::mem::take(&mut head.entries);
        let head_bytes = serde_json::to_vec(&head)?.len();
        let per_entry = if entries.is_empty() {
            1
        } else {
            (full.saturating_sub(head_bytes) / entries.len()).max(1)
        };
        let cap = (CHUNK_BYTES.saturating_sub(head_bytes).max(256) / per_entry).max(1);
        for (i, slice) in entries.chunks(cap).enumerate() {
            flush(&mut cur, &mut out, &mut bytes);
            if i == 0 {
                let mut first = head.clone();
                first.entries = slice.to_vec();
                cur.push(ResultPart::Full(first));
            } else {
                cur.push(ResultPart::More {
                    code: r.code.clone(),
                    unit: r.unit.clone(),
                    direction: r.direction.clone(),
                    entries: slice.to_vec(),
                });
            }
        }
        flush(&mut cur, &mut out, &mut bytes);
    }
    flush(&mut cur, &mut out, &mut bytes);
    Ok(out)
}

fn write_typed<T: Serialize>(
    c: &Connection,
    prefix: &str,
    tag: &str,
    basis: &str,
    until: i64,
    items: &[T],
    cancelled: &dyn Fn() -> bool,
) -> Result<usize> {
    let mut blocks = 0usize;
    for (i, chunk) in chunked(items)?.iter().enumerate() {
        ensure!(!cancelled(), "已取消计算");
        crate::db::saved::write(c, KIND, &format!("{prefix}{tag}{i}"), basis, until, chunk)?;
        blocks += 1;
    }
    Ok(blocks)
}

/// 保存完整结果（分块压缩）。必须在外层事务内调用；一次计算包含多个截止日时
/// 每个截止日各存一段，仍只有一个结果编号。写入后核对块数。
#[cfg(test)]
pub fn save(c: &Connection, spec: &SaveSpec, sections: &mut [(String, Payload)]) -> Result<String> {
    save_cancellable(c, spec, sections, &|| false)
}

/// 可协作取消的保存：在清空旧结果前与每个分块写入前检查取消标记；
/// 取消返回错误，由外层事务整体回滚，不留半份结果。
#[cfg(test)]
pub fn save_cancellable(
    c: &Connection,
    spec: &SaveSpec,
    sections: &mut [(String, Payload)],
    cancelled: &dyn Fn() -> bool,
) -> Result<String> {
    ensure!(!cancelled(), "已取消计算");
    let deps = super::BasisDeps::collect(c, spec.include_bills, &spec.scope)?;
    save_cancellable_with_deps(c, spec, sections, &deps, cancelled)
}

/// 已固定实际依据快照的保存入口：发布路径把试算阶段收集的依赖直接存入结果头，
/// 不在写事务里重复扫描明细表。
pub fn save_cancellable_with_deps(
    c: &Connection,
    spec: &SaveSpec,
    sections: &mut [(String, Payload)],
    deps: &super::BasisDeps,
    cancelled: &dyn Fn() -> bool,
) -> Result<String> {
    ensure!(!cancelled(), "已取消计算");
    ensure!(!spec.cutoff_dates.is_empty(), "账龄结果缺少截止日");
    ensure!(
        sections.len() == spec.cutoff_dates.len(),
        "保存段数与截止日数不符"
    );
    for (_, p) in sections.iter() {
        if let Some(h) = &p.header {
            ensure!(
                h.version == VERSION,
                "账龄结果版本已过期（结果版本 {}，当前版本 {VERSION}），请重新计算",
                h.version
            );
        }
    }
    let history = history_id(c)?;
    let digest = deps.digest_with(history, spec.input_revision)?;
    let basis = format!(
        "aging:{}:{}:{}:{}",
        spec.start_date,
        spec.cutoff_dates.join(","),
        spec.input_revision,
        digest
    );
    let last = spec.cutoff_dates.last().unwrap().clone();
    let id = result_id(&spec.start_date, &last, &basis);
    clear(c)?;
    let finished: String =
        c.query_row("SELECT datetime('now','localtime')", [], |r| r.get(0))?;
    let rows: usize = sections.iter().map(|(_, p)| p.results.len()).sum();
    // 全局待核实按候选编号去重（同候选多期出现只计一次，后段金额覆盖前段）。
    let mut uniq: std::collections::BTreeMap<&str, i64> = std::collections::BTreeMap::new();
    for (_, p) in sections.iter() {
        for d in &p.pending {
            uniq.insert(d.id.as_str(), d.amount);
        }
    }
    let pending_count = uniq.len();
    let pending_amount = super::money::seal(uniq.values().map(|v| *v as i128).sum())?;
    let previews: Vec<bool> = sections
        .iter()
        .map(|(_, p)| {
            super::payload_preview(p) || p.header.as_ref().is_some_and(|h| h.preview)
        })
        .collect();
    let header = Header {
        id: id.clone(),
        version: VERSION.into(),
        start_date: spec.start_date.clone(),
        cutoff_date: last.clone(),
        limits_days: spec.limits_days.clone(),
        include_bills: spec.include_bills,
        scope: spec.scope.clone(),
        input_revision: spec.input_revision,
        import_history: history,
        finished_at: finished,
        preview: previews.iter().any(|x| *x),
        pending_count,
        chunks: 1,
        rows,
        opening_source: spec.opening_source.clone(),
    };
    let mut extra = MetaExtra {
        cutoff_dates: spec.cutoff_dates.clone(),
        basis: basis.clone(),
        sections: Vec::new(),
        digest,
        pending_amount,
        deps: Some(deps.clone()),
    };
    for ((date, payload), &prev) in sections.iter_mut().zip(&previews) {
        let mut hp = header.clone();
        hp.cutoff_date = date.clone();
        hp.rows = payload.results.len();
        hp.pending_count = payload.pending.len();
        hp.preview = prev;
        payload.header = Some(hp);
    }
    for ((date, payload), &prev) in sections.iter().zip(&previews) {
        ensure!(!cancelled(), "已取消计算");
        let day = ymd(date)?;
        let prefix = format!("{id}:{day}:");
        let mut info = SectionInfo {
            date: date.clone(),
            ..Default::default()
        };
        for (i, chunk) in result_chunks(&payload.results)?.iter().enumerate() {
            ensure!(!cancelled(), "已取消计算");
            crate::db::saved::write(c, KIND, &format!("{prefix}rp{i}"), &basis, day, chunk)?;
            info.result_parts += 1;
        }
        info.records_parts =
            write_typed(c, &prefix, "rc", &basis, day, &payload.records, cancelled)?;
        info.pending_parts =
            write_typed(c, &prefix, "pd", &basis, day, &payload.pending, cancelled)?;
        info.reclass_parts =
            write_typed(c, &prefix, "rs", &basis, day, &payload.reclass, cancelled)?;
        info.offsets_parts =
            write_typed(c, &prefix, "of", &basis, day, &payload.offsets, cancelled)?;
        let misc = json!({"reconcile": payload.reconcile, "warnings": payload.warnings});
        ensure!(!cancelled(), "已取消计算");
        crate::db::saved::write(c, KIND, &format!("{prefix}misc"), &basis, day, &misc)?;
        info.blocks = info.result_parts
            + info.records_parts
            + info.pending_parts
            + info.reclass_parts
            + info.offsets_parts
            + 1;
        info.rows = payload.results.len();
        info.pending_count = payload.pending.len();
        info.preview = prev;
        info.pending_amount =
            super::money::seal(payload.pending.iter().map(|p| p.amount as i128).sum())?;
        info.header = payload.header.clone();
        extra.sections.push(info);
    }
    let until = ymd(&last)?;
    let meta = Meta { header, extra };
    ensure!(!cancelled(), "已取消计算");
    crate::db::saved::write(c, KIND, &format!("{id}:meta"), &meta.extra.basis, until, &meta)?;
    let total: i64 = c.query_row("SELECT count(*) FROM analysis_results WHERE kind=?", [KIND], |r| r.get(0))?;
    let expect = 1 + meta.extra.sections.iter().map(|s| s.blocks).sum::<usize>();
    ensure!(
        total as usize == expect,
        "账龄结果写入不完整：预期 {expect} 块（含结果头），实际 {total} 条"
    );
    Ok(id)
}

/// 读取一个结果块（不按导入历史过滤；历史核对由调用方明确执行，残留不被吞掉）。
fn load<T: DeserializeOwned>(c: &Connection, request: &str, basis: &str) -> Result<T> {
    let data: Vec<u8> = c
        .query_row(
            "SELECT data FROM analysis_results WHERE kind=? AND request=? AND basis=?",
            rusqlite::params![KIND, request, basis],
            |r| r.get(0),
        )
        .with_context(|| format!("账龄结果块 {request} 缺失"))?;
    let mut raw = Vec::new();
    ZlibDecoder::new(data.as_slice())
        .take(256 << 20)
        .read_to_end(&mut raw)
        .with_context(|| format!("账龄结果块 {request} 损坏"))?;
    serde_json::from_slice(&raw).with_context(|| format!("账龄结果块 {request} 无法解析"))
}

/// 当前已存结果是否为不可读的清理残留（历史编号或依据不符、结果头缺失或损坏）。
/// 未保存过账龄结果时返回 false，不建表、不读取其他类别结果。
pub(crate) fn stale(c: &Connection) -> Result<bool> {
    if !crate::db::saved::aging_present(c)? {
        return Ok(false);
    }
    match read_meta(c) {
        Ok(Some((h, extra))) => {
            if check_versions(&h, &extra).is_err() {
                return Ok(true);
            }
            let history = history_id(c)?;
            if h.import_history != history {
                return Ok(true);
            }
            if extra.digest.is_empty() {
                return Ok(true);
            }
            let Some(deps) = &extra.deps else {
                return Ok(true);
            };
            let revision = super::input::revision(c)?;
            if h.input_revision != revision {
                return Ok(true);
            }
            match deps.digest_with(history, revision) {
                Ok(d) if extra.digest == d => {}
                _ => return Ok(true),
            }
            Ok(match deps.validate(c) {
                Ok(valid) => !valid,
                Err(_) => true,
            })
        }
        Ok(None) => Ok(true),
        Err(_) => Ok(true),
    }
}

/// 读取结果头。无结果返回 None；损坏与残留明确报错。
fn read_meta(c: &Connection) -> Result<Option<(Header, MetaExtra)>> {
    if !c.table_exists(None, "analysis_results")? {
        return Ok(None);
    }
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT request,basis FROM analysis_results WHERE kind=? AND request LIKE '%:meta'
             ORDER BY rowid DESC LIMIT 1",
            [KIND],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((request, basis)) = row else {
        return Ok(None);
    };
    let meta: Meta = load(c, &request, &basis)
        .map_err(|e| anyhow::anyhow!("账龄结果头损坏或为清理残留，请重新计算：{e}"))?;
    Ok(Some((meta.header, meta.extra)))
}

/// 当前结果头（只读元信息块，不反序列化整本）。
pub fn read_header(c: &Connection) -> Result<Option<Header>> {
    Ok(read_meta(c)?.map(|(h, _)| h))
}

/// 当前结果已计算的截止日列表（只读元信息块；未计算返回空）。
pub fn section_dates(c: &Connection) -> Result<Vec<String>> {
    Ok(read_meta(c)?.map(|(_, e)| e.cutoff_dates).unwrap_or_default())
}

pub(crate) fn check_version(version: &str) -> Result<()> {
    ensure!(version == VERSION, "账龄计算结果版本已过期（结果版本 {version}，当前版本 {VERSION}），请重新计算");
    Ok(())
}

fn check_versions(h: &Header, extra: &MetaExtra) -> Result<()> {
    check_version(&h.version)?;
    for section in &extra.sections {
        if let Some(header) = &section.header {
            check_version(&header.version)?;
        }
    }
    Ok(())
}

/// 结果与当前导入历史、输入修订、归并/主辅助依据及账套身份核对；不符时明确报错
/// （清理残留、旧编号、依据变化一律拒绝读取，不伪装成尚未计算）。
fn ensure_current(c: &Connection, h: &Header, extra: &MetaExtra) -> Result<()> {
    check_versions(h, extra)?;
    let history = history_id(c)?;
    ensure!(
        h.import_history == history,
        "账龄结果与当前导入历史不符（结果编号 {}，可能存在清理残留），请重新计算",
        h.id
    );
    let Some(deps) = &extra.deps else {
        anyhow::bail!(
            "账龄结果与当前计算依据不符（缺少计算依据快照，结果编号 {}），请重新计算",
            h.id
        );
    };
    let revision = super::input::revision(c)?;
    let digest = deps.digest_with(history, revision)?;
    ensure!(
        h.input_revision == revision && !extra.digest.is_empty() && extra.digest == digest,
        "账龄结果与当前计算依据不符（输入、客商归并、主辅助规则或账套身份已变化，结果编号 {}），请重新计算",
        h.id
    );
    ensure!(
        deps.validate(c)?,
        "账龄结果与当前计算依据不符（输入、客商归并、主辅助规则或账套身份已变化，结果编号 {}），请重新计算",
        h.id
    );
    Ok(())
}

fn load_vec<T: DeserializeOwned>(
    c: &Connection,
    basis: &str,
    prefix: &str,
    tag: &str,
    count: usize,
) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for i in 0..count {
        let chunk: Vec<T> = load(c, &format!("{prefix}{tag}{i}"), basis)?;
        out.extend(chunk);
    }
    Ok(out)
}

fn section_header(h: &Header, sec: &SectionInfo) -> Header {
    match &sec.header {
        Some(sh) => sh.clone(),
        None => {
            let mut x = h.clone();
            x.cutoff_date = sec.date.clone();
            x.rows = sec.rows;
            x.pending_count = sec.pending_count;
            x.preview = sec.preview;
            x
        }
    }
}

fn check_blocks(c: &Connection, extra: &MetaExtra) -> Result<()> {
    let total: i64 =
        c.query_row("SELECT count(*) FROM analysis_results WHERE kind=?", [KIND], |r| r.get(0))?;
    let expect = 1 + extra.sections.iter().map(|s| s.blocks).sum::<usize>();
    ensure!(
        total as usize == expect,
        "账龄结果分块数量不符（库内 {total} 条，应为 {expect} 条），疑似残缺或清理残留，请重新计算"
    );
    Ok(())
}

/// 读取指定截止日的完整结果段。缺块、坏块、行数不符或日期未计算时明确报错。
pub fn read_section(c: &Connection, date: &str) -> Result<Payload> {
    let Some((h, extra)) = read_meta(c)? else {
        anyhow::bail!("当前账套尚未计算账龄");
    };
    ensure_current(c, &h, &extra)?;
    check_blocks(c, &extra)?;
    read_section_meta(c, &h, &extra, date)
}

/// 已核对结果头与块数后读取指定段，避免同一请求内重复解压结果头。
fn read_section_meta(
    c: &Connection,
    h: &Header,
    extra: &MetaExtra,
    date: &str,
) -> Result<Payload> {
    let Some(sec) = extra.sections.iter().find(|s| s.date == date) else {
        anyhow::bail!(
            "本结果未计算截止日 {date}，已有截止日：{}；不能用其他日期替代",
            extra.cutoff_dates.join("、")
        );
    };
    let prefix = format!("{}:{}:", h.id, ymd(date)?);
    let basis = extra.basis.clone();
    let mut results: Vec<AgingResult> = Vec::new();
    for i in 0..sec.result_parts {
        let chunk: Vec<ResultPart> = load(c, &format!("{prefix}rp{i}"), &basis)?;
        for part in chunk {
            match part {
                ResultPart::Full(r) => results.push(r),
                ResultPart::More { code, unit, direction, entries } => {
                    let last = results.last_mut().ok_or_else(|| {
                        anyhow::anyhow!("账龄结果续块前无主行，结果疑似损坏，请重新计算")
                    })?;
                    ensure!(
                        last.code == code && last.unit == unit && last.direction == direction,
                        "账龄结果续块与主行不符，结果疑似损坏，请重新计算"
                    );
                    last.entries.extend(entries);
                }
            }
        }
    }
    ensure!(
        results.len() == sec.rows,
        "账龄结果分块行数不符（读到 {} 行，应为 {} 行），请重新计算",
        results.len(),
        sec.rows
    );
    let sh = section_header(h, sec);
    ensure!(
        sh.id == h.id
            && sh.version == VERSION
            && sh.cutoff_date == date
            && sh.rows == sec.rows
            && sh.pending_count == sec.pending_count
            && sh.preview == sec.preview,
        "账龄结果段头与分段信息不一致，结果疑似损坏，请重新计算"
    );
    let pending: Vec<Pending> = load_vec(c, &basis, &prefix, "pd", sec.pending_parts)?;
    ensure!(
        pending.len() == sec.pending_count,
        "账龄结果待核实数不符（读到 {} 条，应为 {} 条），请重新计算",
        pending.len(),
        sec.pending_count
    );
    let mut misc: Value = load(c, &format!("{prefix}misc"), &basis)?;
    Ok(Payload {
        header: Some(sh),
        results,
        records: load_vec(c, &basis, &prefix, "rc", sec.records_parts)?,
        pending,
        reclass: load_vec(c, &basis, &prefix, "rs", sec.reclass_parts)?,
        offsets: load_vec(c, &basis, &prefix, "of", sec.offsets_parts)?,
        reconcile: misc["reconcile"].take(),
        warnings: serde_json::from_value(misc["warnings"].take()).unwrap_or_default(),
    })
}

/// 读取当前结果。导入历史或计算依据不符、块缺失或损坏时明确报错；多个截止日时要求指定读取。
pub fn read(c: &Connection) -> Result<Payload> {
    let Some((h, extra)) = read_meta(c)? else {
        return Ok(Payload::default());
    };
    ensure_current(c, &h, &extra)?;
    if extra.cutoff_dates.len() > 1 {
        anyhow::bail!(
            "本结果包含 {} 个截止日（{}），请在 cutoffDate 指定其一后读取",
            extra.cutoff_dates.len(),
            extra.cutoff_dates.join("、")
        );
    }
    check_blocks(c, &extra)?;
    let date = extra
        .cutoff_dates
        .first()
        .cloned()
        .unwrap_or_else(|| h.cutoff_date.clone());
    read_section_meta(c, &h, &extra, &date)
}

/// 仅读取结果头与截止日列表用于编号/起算日核对；不得据此判断“有有效结果”。
/// 有效结果判定（含清理残留、依据与块数核对）一律用 current_result。
#[cfg(test)]
pub(crate) fn header_and_dates(c: &Connection) -> Result<Option<(Header, Vec<String>)>> {
    Ok(read_meta(c)?.map(|(h, extra)| (h, extra.cutoff_dates)))
}

/// 当前结果有效性判定：无结果 → Ok(None)；有效 → Ok(Some((结果头, 截止日列表)))；
/// 有旧 meta 残留、依据/历史不符或分块不全 → Err(明确原因)，不冒充 0 待办。
pub(crate) fn current_result(c: &Connection) -> Result<Option<(Header, Vec<String>)>> {
    let Some((h, extra)) = read_meta(c)? else {
        return Ok(None);
    };
    ensure_current(c, &h, &extra)?;
    check_blocks(c, &extra)?;
    Ok(Some((h, extra.cutoff_dates)))
}

/// 当前结果的待核实候选（可选限定截止日；日期不符返回空；内容损坏或依据失效明确报错）。
pub fn read_pending(c: &Connection, date: Option<&str>) -> Result<Vec<Pending>> {
    let Some((h, extra)) = read_meta(c)? else {
        return Ok(Vec::new());
    };
    ensure_current(c, &h, &extra)?;
    let dates: Vec<&SectionInfo> = match date {
        Some(d) => extra.sections.iter().filter(|s| s.date == d).collect(),
        None => extra.sections.iter().collect(),
    };
    let mut out: Vec<Pending> = Vec::new();
    for sec in dates {
        let prefix = format!("{}:{}:", h.id, ymd(&sec.date)?);
        out.extend(load_vec::<Pending>(c, &extra.basis, &prefix, "pd", sec.pending_parts)?);
    }
    // 多截止日同批候选按编号去重，人工判断只登记一次。
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|p| seen.insert(p.id.clone()));
    Ok(out)
}

fn section_summaries(h: &Header, extra: &MetaExtra) -> Vec<Value> {
    extra
        .sections
        .iter()
        .map(|sec| {
            let sh = section_header(h, sec);
            json!({
                "cutoffDate": sec.date,
                "rows": sh.rows,
                "pendingCount": sh.pending_count,
                "pendingAmount": super::money::fmt(sec.pending_amount),
                "preview": sh.preview,
                "exportable": !sh.preview,
            })
        })
        .collect()
}

/// 状态视图：未计算返回默认起止日、规则与当前设置；已计算只读结果头，
/// 核对块数后返回编号、完成时间、预览与待核实标记。
pub fn status(c: &Connection) -> Result<Value> {
    let saved = super::input::settings(c)?;
    let defaults = super::data::default_dates(c).ok();
    let (ds, dc) = defaults.clone().unwrap_or_default();
    let bills_saved = saved.as_ref().map(|s| s.include_bills).unwrap_or(false);
    let limits_saved = saved
        .as_ref()
        .map(|s| s.limits_days.clone())
        .unwrap_or_else(|| super::buckets::DEFAULT_LIMITS.to_vec());
    let scope_saved = saved
        .as_ref()
        .map(|s| s.subject_scope.clone())
        .unwrap_or_default();
    let mut not_ready = json!({
        "view": "status",
        "state": "not_calculated",
        "limitsDays": limits_saved,
        "includeBills": bills_saved,
        "subjectScope": &scope_saved,
        "subjects": subject_list(bills_saved, &scope_saved),
    });
    if !ds.is_empty() {
        not_ready["defaultStart"] = json!(ds);
        not_ready["defaultCutoff"] = json!(dc);
    }
    if let Some(s) = &saved {
        not_ready["startDate"] = json!(s.start_date);
        not_ready["cutoffDate"] = json!(s.cutoff_date);
    }
    let Some((h, extra)) = read_meta(c)? else {
        return Ok(not_ready);
    };
    ensure_current(c, &h, &extra)?;
    check_blocks(c, &extra)?;
    let mut ready = json!({
        "view": "status",
        "state": "ready",
        "resultId": h.id,
        "startDate": h.start_date,
        "cutoffDate": h.cutoff_date,
        "completedAt": h.finished_at,
        "limitsDays": h.limits_days,
        "includeBills": h.include_bills,
        "subjectScope": &h.scope,
        "subjects": subject_list(h.include_bills, &h.scope),
        "preview": h.preview,
        "pendingCount": h.pending_count,
        "pendingAmount": super::money::fmt(extra.pending_amount),
        "exportable": !h.preview,
        "openingSource": h.opening_source,
        "rows": h.rows,
    });
    if !ds.is_empty() {
        ready["defaultStart"] = json!(ds);
        ready["defaultCutoff"] = json!(dc);
    }
    if extra.cutoff_dates.len() > 1 {
        ready["cutoffDates"] = json!(extra.cutoff_dates);
        ready["sections"] = json!(section_summaries(&h, &extra));
    }
    Ok(ready)
}

/// 已保存结果按指定截止日取段状态：仍是正式已保存结果（不带 trial 标识），
/// 待核实数、金额、预览与行数均取该段自己的结果头与分段信息。
pub fn status_at(c: &Connection, date: &str) -> Result<Value> {
    let Some((h, extra)) = read_meta(c)? else {
        return status(c);
    };
    ensure_current(c, &h, &extra)?;
    check_blocks(c, &extra)?;
    let Some(sec) = extra.sections.iter().find(|s| s.date == date) else {
        anyhow::bail!(
            "本结果未计算截止日 {date}，已有截止日：{}；不能用其他日期替代",
            extra.cutoff_dates.join("、")
        );
    };
    let sh = section_header(&h, sec);
    ensure!(
        sh.id == h.id
            && sh.version == VERSION
            && sh.cutoff_date == date
            && sh.rows == sec.rows
            && sh.pending_count == sec.pending_count
            && sh.preview == sec.preview,
        "账龄结果段头与分段信息不一致，结果疑似损坏，请重新计算"
    );
    let defaults = super::data::default_dates(c).ok();
    let (ds, dc) = defaults.unwrap_or_default();
    let mut ready = json!({
        "view": "status",
        "state": "ready",
        "resultId": sh.id,
        "startDate": sh.start_date,
        "cutoffDate": date,
        "completedAt": h.finished_at,
        "limitsDays": sh.limits_days,
        "includeBills": sh.include_bills,
        "subjectScope": &sh.scope,
        "subjects": subject_list(sh.include_bills, &sh.scope),
        "preview": sh.preview,
        "pendingCount": sh.pending_count,
        "pendingAmount": super::money::fmt(sec.pending_amount),
        "exportable": !sh.preview,
        "openingSource": sh.opening_source,
        "rows": sh.rows,
    });
    if !ds.is_empty() {
        ready["defaultStart"] = json!(ds);
        ready["defaultCutoff"] = json!(dc);
    }
    if extra.cutoff_dates.len() > 1 {
        ready["cutoffDates"] = json!(extra.cutoff_dates);
        ready["sections"] = json!(section_summaries(&h, &extra));
    }
    Ok(ready)
}

impl Header {
    /// 非标一级沿用计算时的归集口径，同时保留一级码用于筛选原始批次。
    pub(super) fn scoped_code(&self, code: &str) -> Option<&'static str> {
        let item = self.scope.iter().find(|item| item.level == code)?;
        super::classify::CATEGORIES.iter().find(|(name, _, _)| *name == item.category).map(|x| x.1)
    }
}

/// 纳入科目清单：八类归集编码，开启票据开关时含应收票据，并追加已确认纳入的非标一级科目。
pub fn subject_list(bills: bool, scope: &[super::classify::ScopeItem]) -> Vec<String> {
    let mut v: Vec<String> = super::classify::CATEGORIES
        .iter()
        .map(|(_, code, _)| code.to_string())
        .collect();
    let bill = super::classify::BILL_CODE.to_owned();
    if bills && !v.contains(&bill) {
        v.insert(0, bill);
    }
    for it in scope {
        let level = it.level.trim();
        if !level.is_empty() && !v.iter().any(|x| x == level) {
            v.push(level.to_owned());
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE config(key TEXT PRIMARY KEY,value TEXT NOT NULL);
             CREATE TABLE analysis_results(kind TEXT,request TEXT,until INTEGER,history INTEGER,basis TEXT,data BLOB,PRIMARY KEY(kind,request));
             CREATE TABLE history(id INTEGER PRIMARY KEY,summary TEXT);",
        )
        .unwrap();
        c
    }

    fn payload(rows: usize) -> Payload {
        let mut p = Payload::default();
        for i in 0..rows {
            p.results.push(AgingResult {
                code: "1122".into(), name: "应收账款".into(), unit: format!("户{i}"),
                direction: "debit".into(),
                opening: 0, debit: 100, credit: 0, closing: 100,
                entries: Vec::new(), buckets: vec![100], negative: 0,
                opening_buckets: vec![], opening_date: None, origin_start: None,
            });
        }
        p
    }

    fn spec(dates: &[&str]) -> SaveSpec {
        SaveSpec {
            start_date: "2025-01-01".into(),
            cutoff_dates: dates.iter().map(|s| s.to_string()).collect(),
            limits_days: vec![365, 730, 1095, 1460, 1825],
            include_bills: false,
            scope: vec![],
            input_revision: 0,
            opening_source: "默认起算".into(),
        }
    }

    #[test]
    fn 保存读取清空与历史核对() {
        let c = mem();
        c.execute("INSERT INTO history(summary) VALUES('导入')", []).unwrap();
        let p = payload(600);
        let id = save(&c, &spec(&["2025-12-31"]), &mut [("2025-12-31".into(), p)]).unwrap();
        let st = status(&c).unwrap();
        assert_eq!(st["state"], "ready");
        assert_eq!(st["rows"], 600);
        assert!(st["completedAt"].as_str().unwrap().len() >= 10);
        let back = read(&c).unwrap();
        assert_eq!(back.results.len(), 600);
        assert_eq!(back.header.as_ref().unwrap().id, id);
        // 新导入历史且未清理：旧编号残留必须明确拒绝，不能伪装成尚未计算。
        c.execute("INSERT INTO history(summary) VALUES('再导入')", []).unwrap();
        assert!(read(&c).is_err());
        assert!(status(&c).is_err());
        // 清空后回到尚未计算。
        clear(&c).unwrap();
        assert_eq!(status(&c).unwrap()["state"], "not_calculated");
    }

    #[test]
    fn 未建表清空不失败且零行结果() {
        // 真实账套尚未使用账龄时只有基础表（config、history），没有 analysis_results。
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE config(key TEXT PRIMARY KEY,value TEXT NOT NULL);
             CREATE TABLE history(id INTEGER PRIMARY KEY,summary TEXT);",
        )
        .unwrap();
        c.execute("INSERT INTO history(summary) VALUES('导入')", []).unwrap();
        // 未建表清空不失败，也不为它建表。
        clear(&c).unwrap();
        assert!(!c.table_exists(None, "analysis_results").unwrap());
        // 零行结果：不假设有一块，状态仍是已计算。
        let p = payload(0);
        save(&c, &spec(&["2025-12-31"]), &mut [("2025-12-31".into(), p)]).unwrap();
        let st = status(&c).unwrap();
        assert_eq!(st["state"], "ready");
        assert_eq!(st["rows"], 0);
        let back = read(&c).unwrap();
        assert_eq!(back.results.len(), 0);
        assert_eq!(back.header.as_ref().unwrap().rows, 0);
    }

    /// 单一大户：批次条目按字节上限拆块，读取按序并回，行数与条目数完整。
    #[test]
    fn 单一大户条目分块() {
        let c = mem();
        c.execute("INSERT INTO history(summary) VALUES('导入')", []).unwrap();
        let mut p = payload(0);
        let mut big = AgingResult {
            code: "1122".into(), name: "应收账款".into(), unit: "大户".into(),
            direction: "debit".into(),
            opening: 0, debit: 0, credit: 0, closing: 0,
            entries: Vec::new(), buckets: vec![0], negative: 0,
            opening_buckets: vec![], opening_date: None, origin_start: None,
        };
        for i in 0..12000 {
            let day = format!("2026-{:02}-{:02}", i % 12 + 1, i % 28 + 1);
            big.entries.push(Entry::new(day.clone(), Some(day), 1000000 + i as i64, i as i64, (i as i64 % 6).min(4) as i32));
            big.debit += 1000000 + i as i64;
            big.closing += 1000000 + i as i64;
        }
        p.results.push(big);
        save(&c, &spec(&["2026-12-31"]), &mut [("2026-12-31".into(), p)]).unwrap();
        let st = status(&c).unwrap();
        assert_eq!(st["state"], "ready");
        assert_eq!(st["rows"], 1);
        let back = read(&c).unwrap();
        assert_eq!(back.results.len(), 1);
        assert_eq!(back.results[0].entries.len(), 12000, "条目拆块后须完整并回");
        assert_eq!(back.results[0].closing, back.results[0].debit);
    }

    /// 多截止日一次保存：一份结果编号，各段独立读取；未计算日期不能替代读取。
    #[test]
    fn 多截止日分段保存读取() {
        let c = mem();
        c.execute("INSERT INTO history(summary) VALUES('导入')", []).unwrap();
        let p1 = payload(3);
        let mut p2 = payload(2);
        p2.pending.push(Pending {
            id: "往来:9".into(), reason: "测试".into(), rows: vec![9],
            keys: vec![("1122".into(), "户0".into())], amount: 500,
        });
        let sp = spec(&["2025-12-31", "2026-12-31"]);
        let id = save(
            &c,
            &sp,
            &mut [("2025-12-31".into(), p1), ("2026-12-31".into(), p2)],
        )
        .unwrap();
        let st = status(&c).unwrap();
        assert_eq!(st["state"], "ready");
        assert_eq!(st["cutoffDates"].as_array().unwrap().len(), 2);
        assert_eq!(st["pendingCount"], 1);
        assert_eq!(st["pendingAmount"], "0.0500");
        // 整本读取要求指定截止日；指定段读取各自行数正确。
        assert!(read(&c).is_err());
        let s1 = read_section(&c, "2025-12-31").unwrap();
        assert_eq!(s1.results.len(), 3);
        let s2 = read_section(&c, "2026-12-31").unwrap();
        assert_eq!(s2.results.len(), 2);
        assert_eq!(s2.pending.len(), 1);
        assert_eq!(s2.header.as_ref().unwrap().cutoff_date, "2026-12-31");
        assert_eq!(s2.header.as_ref().unwrap().id, id);
        // 未计算的日期不得用其他日期替代。
        assert!(read_section(&c, "2027-12-31").is_err());
        // 待核实候选按日期读取，去重后一份。
        assert_eq!(read_pending(&c, Some("2026-12-31")).unwrap().len(), 1);
        assert_eq!(read_pending(&c, None).unwrap().len(), 1);
    }
}
