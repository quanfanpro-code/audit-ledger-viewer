// 账龄 Excel 读写：期初账龄表模板生成、导入预览（严校验、只读不落库）与账龄结果完整工作簿导出。
// 规格依据：超级小账套 2.2.0 账龄分析完整集成方案 4.2.2 / 4.5 / 6 / 八（8.3 期初表与导出核对）。
// 金额一律为“万分之一元”整数（i64，见 super::money）；分档列由 super::buckets 的规则动态生成，
// 模板表头、导入校验和结果导出共用同一组分档，改档后列自动增减。

use anyhow::{bail, ensure, Context, Result};
use calamine::{open_workbook_auto, open_workbook_auto_from_rs, Data, DataType, Reader};
use chrono::NaiveDate;
use rusqlite::{Connection, OptionalExtension};
use rust_xlsxwriter::{Format, Workbook, Worksheet};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, Mutex},
};
use super::buckets::{self, Buckets};
use super::{classify, data, input, money, store};

// ────────────────────────────── 数据契约 ──────────────────────────────
// 这些结构是 excel.rs 与取数/计算/存储分工的对接点：核心分工把日初分户与控制数
// 填进 OpeningExpectation，对接分工把计算结果填进 AgingWorkbook，即可完成联调。

/// 余额方向。金额一律正数，由方向区分借贷（规格 4.2.2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Direction {
    Debit,
    Credit,
}
impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Debit => "借",
            Direction::Credit => "贷",
        }
    }
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim() {
            "借" => Ok(Direction::Debit),
            "贷" => Ok(Direction::Credit),
            _ => bail!("方向应为“借”或“贷”，读到“{text}”"),
        }
    }
}

/// 导出用的通用单元格：文本按文本写入（摘要、编码、凭证号），金额按万分之一元整数。
#[derive(Debug, Clone)]
pub enum Cell {
    Text(String),
    /// 金额：万分之一元整数，按四位小数格式写出。
    Amount(i64),
    /// 普通整数（天数、行数等）。
    Number(i64),
    Date(NaiveDate),
}

/// 期初分户来源（规格 4.2.2：保存后保留来源类别、文件名、表名、原行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningSource {
    /// 来源类别：期初导入 / 手工指定 / 默认起算。
    pub kind: String,
    pub file: String,
    pub sheet: String,
    /// 原表行号（Excel 第 N 行，表头为第 1 行）。
    pub line: usize,
}

/// 一条期初分户分档记录（导入结果或手工指定）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningRow {
    pub start_date: NaiveDate,
    pub subject_code: String,
    pub subject_name: String,
    pub party_name: String,
    /// 客商编码或原辅助身份；空表示未提供（同名异户时必需）。
    pub party_key: String,
    pub direction: Direction,
    /// 期初余额（万分之一元，正数）。
    pub balance: i64,
    /// 各档金额，长度与分档数一致。
    pub amounts: Vec<i64>,
    pub source: OpeningSource,
    /// 受控期初分解行（账面缺分户，经显式身份确认且整组与控制数核平后接受）。
    pub extra: bool,
}

/// 模板预填行：带出已知日初分户供用户填各档金额。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningPrefill {
    pub subject_code: String,
    pub subject_name: String,
    pub party_name: String,
    pub party_key: String,
    pub direction: Direction,
    pub balance: i64,
}

/// 导入读取结果（仅预览，不写库；保存与启动计算由存储分工负责）。
#[derive(Debug, Clone)]
pub struct OpeningImport {
    pub start_date: NaiveDate,
    pub rows: Vec<OpeningRow>,
    pub file: String,
    pub sheet: String,
}

/// 日初分户余额（核心分工的日初取数结果，用于导入核对）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityBalance {
    pub subject_code: String,
    pub subject_name: String,
    pub party_key: String,
    pub party_name: String,
    pub direction: Direction,
    /// 日初余额（万分之一元，正数，方向单列）。
    pub balance: i64,
}

/// 余额表控制数（科目＋方向总额）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlTotal {
    pub subject_code: String,
    pub direction: Direction,
    pub total: i64,
}

/// 导入核对依据：日初分户与科目控制数。
#[derive(Debug, Clone, Default)]
pub struct OpeningExpectation {
    pub identities: Vec<IdentityBalance>,
    pub controls: Vec<ControlTotal>,
}

/// 有控制数但分户缺时的缺口记录：分户合计与控制数按科目、真实方向比较。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlGap {
    pub subject_code: String,
    pub subject_name: String,
    pub direction: Direction,
    /// 是否有余额表控制数；无控制数时不能靠导入表补充分户。
    pub has_control: bool,
    pub control: i64,
    pub book: i64,
    pub gap: i64,
}

/// 无法唯一定位的行（同名异户等），列出待确认，不自动接受（规格 4.2.2）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRow {
    pub line: usize,
    pub subject_code: String,
    pub subject_name: String,
    pub party_name: String,
    pub reason: String,
}

/// 导入核对结果：通过核对的行与待确认的行。
#[derive(Debug, Clone, Default)]
pub struct OpeningMatch {
    pub rows: Vec<OpeningRow>,
    pub pending: Vec<PendingRow>,
}

/// 导出说明（规格 4.5：导出前列明起止日、期初依据、科目范围、票据、预览状态）。
#[derive(Debug, Clone)]
pub struct ExportMeta {
    pub start_date: NaiveDate,
    /// 主截止日（多个截止日各自一张结果页，此为第一张）。
    pub cutoff_date: NaiveDate,
    /// 存在未核实且影响结果的事项时为真：只允许导出带说明的预览稿。
    pub preview: bool,
    /// 临时试算结果：文件注明“临时试算，未写回”。
    pub trial: bool,
    pub result_id: String,
    pub finished_at: String,
    pub opening_basis: String,
    pub subject_scope: String,
    pub include_bills: bool,
    /// 未核实事项等说明，逐条写入参数说明。
    pub notes: Vec<String>,
}

/// 一个截止日的结果页数据（行序即展示顺序，导出不重排）。
#[derive(Debug, Clone)]
pub struct CutoffReport {
    pub cutoff: NaiveDate,
    pub rows: Vec<SummaryRow>,
}

/// 结果页一行：某科目某单位某方向的分档余额。
#[derive(Debug, Clone)]
pub struct SummaryRow {
    pub subject_code: String,
    pub subject_name: String,
    pub party_name: String,
    pub party_key: String,
    pub direction: Direction,
    /// 各档金额（万分之一元），长度须与分档数一致；各档之和加负余额单列必须等于 closing。
    pub buckets: Vec<i64>,
    /// 负余额单列（万分之一元，负值或 0；不参与分档但计入合计）。
    pub negative: i64,
    /// 其中期初带入（余额的其中数，不再加进总额）。
    pub opening_carry: i64,
    pub closing: i64,
    pub remark: String,
}

/// 证据行（期末余额构成及账龄依据，批次层）。bucket 为档位显示文本
/// （由适配层从分档规则生成；负余额单列时为“负余额单列”）。
#[derive(Debug, Clone)]
pub struct EvidenceRow {
    pub raw_code: String,
    pub raw_name: String,
    pub subject_code: String,
    pub subject_name: String,
    pub party_name: String,
    /// 来源描述：默认起算 / 按期初档推移 / 凭证来源等。
    pub source: String,
    pub source_date: Option<NaiveDate>,
    pub amount: i64,
    pub days: Option<i64>,
    /// 档位显示文本。
    pub bucket: String,
    pub remark: String,
}

/// 原账勾稽一行（核对层：期初＋借－贷＝期末，逐户核对）。
#[derive(Debug, Clone)]
pub struct CheckRow {
    pub subject_code: String,
    pub subject_name: String,
    pub party_name: String,
    pub direction: Direction,
    pub opening: i64,
    pub debit: i64,
    pub credit: i64,
    /// 引擎期末余额（带方向：借方为正、贷方以正数记在贷方向行）。
    pub engine_closing: i64,
}

/// 期初账龄来源一行（期初账龄表来源页）。
#[derive(Debug, Clone)]
pub struct OpeningSourceRow {
    pub subject_code: String,
    pub subject_name: String,
    pub party_name: String,
    pub party_key: String,
    pub direction: Direction,
    pub balance: i64,
    pub amounts: Vec<i64>,
    /// 默认起算 / 手工指定 / 期初导入。
    pub kind: String,
    pub file: String,
    pub sheet: String,
    pub line: usize,
}

/// 其他专项明细表（连续计龄、重分类、对抵、改判记录等；没有发生的专项不生成空表）。
#[derive(Debug, Clone)]
pub struct ExtraSheet {
    pub name: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

/// 完整账龄工作簿输入。rows_per_sheet 为大表分页行数（0 取默认 1,000,000）。
#[derive(Debug, Clone)]
pub struct AgingWorkbook {
    pub meta: ExportMeta,
    pub buckets: Buckets,
    pub cutoffs: Vec<CutoffReport>,
    pub evidence: Vec<EvidenceRow>,
    pub checks: Vec<CheckRow>,
    pub opening_sources: Vec<OpeningSourceRow>,
    pub extras: Vec<ExtraSheet>,
    pub rows_per_sheet: usize,
}

// ────────────────────────────── 内部工具 ──────────────────────────────

/// 大表默认每工作表行数（xlsx 上限 1,048,576，留出表头与合计行）。
const PAGE_DEFAULT: usize = 1_000_000;

/// 模板与导出共用的固定表头前缀（模板第 6 列后为分档列）。
const OPENING_BASE: [&str; 6] = ["起算日", "科目编码", "科目名称", "往来单位", "方向", "期初余额"];
const RESULT_BASE: [&str; 5] = ["方向", "科目编码", "科目名称", "往来单位", "客商编码"];
const NEGATIVE_HEADER: &str = "负余额单列";
const RESULT_TAIL: [&str; 3] = ["期末余额", "其中期初带入", "备注"];

/// 只缓存已压缩成品，取消任务不在临时目录留下客户明文（与 exporter 同款缓冲）。
#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);
impl Write for Buffer {
    fn write(&mut self, v: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(v)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 工作簿样式：深海蓝表头、浅蓝合计行、四位小数金额（精度可见，规格 4.5）。
struct Fmts {
    plain: Format,
    head: Format,
    money: Format,
    int: Format,
    date: Format,
    text_exact: Format,
    note: Format,
    sum_text: Format,
    sum_money: Format,
    sum_int: Format,
}
impl Fmts {
    fn new() -> Self {
        let money = "#,##0.0000;[Red]-#,##0.0000;0.0000";
        let bold_bg = |f: Format| f.set_bold().set_background_color(0xD6E4F0);
        Self {
            plain: Format::new(),
            head: Format::new()
                .set_bold()
                .set_font_color(0xFFFFFF)
                .set_background_color(0x1F4E79)
                .set_align(rust_xlsxwriter::FormatAlign::Center),
            money: Format::new().set_num_format(money),
            int: Format::new().set_num_format("#,##0"),
            date: Format::new().set_num_format("yyyy-mm-dd"),
            text_exact: Format::new().set_num_format("@"),
            note: Format::new().set_italic().set_font_color(0x808080),
            sum_text: bold_bg(Format::new()),
            sum_money: bold_bg(Format::new()).set_num_format(money),
            sum_int: bold_bg(Format::new()).set_num_format("#,##0"),
        }
    }
}

/// 列宽估算：中文按 2、拉丁按 1，加 2 边距，限制在 10–50。
fn col_width(text: &str) -> f64 {
    let w: usize = text.chars().map(|c| if (c as u32) > 127 { 2 } else { 1 }).sum();
    (w as f64 + 2.).clamp(10., 50.)
}

/// 金额超过 15 位有效数字时 f64 会丢尾数，改按精确文本写出（与 exporter 同规则）。
fn over_precision(cents: i64) -> bool {
    money::fmt(cents)
        .replace(['-', '.'], "")
        .trim_start_matches('0')
        .trim_end_matches('0')
        .len()
        > 15
}

/// 万分之一元写入：超精度走文本，其余按四位小数数字。
fn write_amount(ws: &mut Worksheet, r: u32, c: u16, v: i64, fm: &Fmts, sum: bool) -> Result<()> {
    if over_precision(v) {
        let f = if sum { &fm.sum_text } else { &fm.text_exact };
        ws.write_string_with_format(r, c, money::fmt(v), f)?;
    } else {
        let f = if sum { &fm.sum_money } else { &fm.money };
        ws.write_number_with_format(r, c, v as f64 / 10000., f)?;
    }
    Ok(())
}

/// 通用单元格写入。sum 为真时套合计行样式。
fn put_cell(ws: &mut Worksheet, r: u32, c: u16, cell: &Cell, fm: &Fmts, sum: bool) -> Result<()> {
    match cell {
        Cell::Text(s) => {
            if !s.is_empty() {
                let f = if sum { &fm.sum_text } else { &fm.plain };
                ws.write_string_with_format(r, c, s, f)?;
            }
        }
        Cell::Amount(v) => write_amount(ws, r, c, *v, fm, sum)?,
        Cell::Number(v) => {
            let f = if sum { &fm.sum_int } else { &fm.int };
            ws.write_number_with_format(r, c, *v as f64, f)?;
        }
        Cell::Date(d) => {
            ws.write_datetime_with_format(r, c, *d, &fm.date)?;
        }
    }
    Ok(())
}

/// 工作表名净化：替换非法字符并截断到 31 字符。
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if "\\/?*[]:".contains(c) { '_' } else { c })
        .collect();
    let s: String = cleaned.chars().take(31).collect();
    if s.is_empty() { "明细".into() } else { s }
}

/// 取唯一工作表名：占用时追加 (N)。
fn take_name(used: &mut HashSet<String>, want: String) -> String {
    if used.insert(want.clone()) {
        return want;
    }
    for k in 2.. {
        let c = format!("{want}({k})");
        if used.insert(c.clone()) {
            return c;
        }
    }
    unreachable!("工作表名无穷循环")
}

/// 单元格文本（日期单元格转 yyyy-mm-dd，其余原样去除首尾空白）。
fn cell_text(v: &Data) -> String {
    match v {
        Data::Empty => String::new(),
        Data::DateTime(_) => v.as_date().map(|d| d.to_string()).unwrap_or_default(),
        _ => v.to_string().trim().to_string(),
    }
}

/// 日期单元格：Excel 日期或 yyyy-mm-dd / yyyy/m/d 文本。
fn parse_date(v: &Data) -> Result<NaiveDate> {
    match v {
        Data::DateTime(_) => v.as_date().context("起算日无法识别为日期"),
        Data::String(s) => {
            let s = s.trim();
            NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .or_else(|_| NaiveDate::parse_from_str(s, "%Y/%m/%d"))
                .map_err(|_| anyhow::anyhow!("起算日须为 yyyy-mm-dd 日期，读到“{s}”"))
        }
        _ => bail!("起算日须为日期单元格或 yyyy-mm-dd 文本"),
    }
}

/// 金额单元格 → 万分之一元整数（空值报错，档位空值走 amount_opt）。
fn amount_of(v: &Data) -> Result<i64> {
    let s = match v {
        Data::Empty => bail!("金额为空"),
        Data::String(s) => s.trim().to_string(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => f.to_string(),
        _ => bail!("金额须为数字或文本"),
    };
    ensure!(!s.is_empty(), "金额为空");
    money::parse(&s)
}

/// 档位金额单元格：空白按 0 处理（空档合法）。
fn amount_opt(v: &Data) -> Result<i64> {
    match v {
        Data::Empty => Ok(0),
        Data::String(s) if s.trim().is_empty() => Ok(0),
        _ => amount_of(v),
    }
}

fn evidence_headers() -> Vec<String> {
    [
        "科目编码", "科目名称", "往来单位", "来源", "来源日期", "金额", "账龄天数", "档位", "备注", "原科目编码", "原科目名称",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// 账龄天数单元格：开口档（来源“期初余额(X天以上)”或历史哨兵值）不得写成
/// i64::MAX 这类假确切天数，按“X天以上”区间文本写出；普通批次写确切天数。
fn aging_days_cell(source: &str, days: i64, bucket: &str) -> Cell {
    if days == i64::MAX {
        return Cell::Text(if bucket.contains("天以上") { bucket.to_owned() } else { format!("{}天以上", bucket) });
    }
    if source.contains("天以上") {
        Cell::Text(format!("{days}天以上"))
    } else {
        Cell::Number(days)
    }
}

fn evidence_cells(list: &[EvidenceRow]) -> Vec<Vec<Cell>> {
    list.iter()
        .map(|e| {
            vec![
                Cell::Text(e.subject_code.clone()),
                Cell::Text(e.subject_name.clone()),
                Cell::Text(e.party_name.clone()),
                Cell::Text(e.source.clone()),
                match e.source_date {
                    Some(d) => Cell::Date(d),
                    None => Cell::Text(String::new()),
                },
                Cell::Amount(e.amount),
                match e.days {
                    Some(d) => aging_days_cell(&e.source, d, &e.bucket),
                    None => Cell::Text(String::new()),
                },
                Cell::Text(e.bucket.clone()),
                Cell::Text(e.remark.clone()),
                Cell::Text(e.raw_code.clone()),
                Cell::Text(e.raw_name.clone()),
            ]
        })
        .collect()
}

fn check_headers() -> Vec<String> {
    [
        "科目编码", "科目名称", "往来单位", "方向", "期初余额", "借方合计", "贷方合计", "验证期末", "引擎期末", "差异",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn check_calc(c: &CheckRow) -> i128 {
    match c.direction {
        Direction::Debit => c.opening as i128 + c.debit as i128 - c.credit as i128,
        Direction::Credit => c.opening as i128 + c.credit as i128 - c.debit as i128,
    }
}

fn check_cells(list: &[CheckRow]) -> Vec<Vec<Cell>> {
    list.iter()
        .map(|c| {
            let calc = check_calc(c);
            let diff = calc - c.engine_closing as i128;
            let diff_cell = match i64::try_from(diff) {
                Ok(v) => Cell::Amount(v),
                Err(_) => Cell::Text(diff.to_string()),
            };
            let calc_cell = match i64::try_from(calc) {
                Ok(v) => Cell::Amount(v),
                Err(_) => Cell::Text(calc.to_string()),
            };
            vec![
                Cell::Text(c.subject_code.clone()),
                Cell::Text(c.subject_name.clone()),
                Cell::Text(c.party_name.clone()),
                Cell::Text(c.direction.as_str().into()),
                Cell::Amount(c.opening),
                Cell::Amount(c.debit),
                Cell::Amount(c.credit),
                calc_cell,
                Cell::Amount(c.engine_closing),
                diff_cell,
            ]
        })
        .collect()
}

/// 分页页名规划：首页取 base，续页依次 base(续2)、base(续3)…；写入与回读共用，
/// 保证续页名称与清单一致，不另起一套命名规则。
fn plan_pages(used: &mut HashSet<String>, base: &str, total_rows: usize, per: usize) -> Vec<String> {
    let per = per.max(1);
    let pages = if total_rows == 0 { 1 } else { total_rows.div_ceil(per) };
    let mut out = Vec::with_capacity(pages);
    for p in 0..pages {
        if p == 0 {
            out.push(take_name(used, base.to_string()));
        } else {
            out.push(take_name(used, format!("{base}(续{})", p + 1)));
        }
    }
    out
}

/// 本页合计行（扣除首列“本页合计”标签）：按列判断金额列或普通数值列。
/// 普通数值列（如账龄天数）遇文本（开口档“X天以上”）不计入、无数字则留空；
/// 金额列精确累加并封顶校验。写入与回读核验共用同一计算。
fn page_total_rows(
    headers: &[String],
    rows_page: &[Vec<Cell>],
    base: &str,
    a: usize,
    b: usize,
) -> Result<Vec<Vec<Cell>>> {
    // 结果页含方向列：同页混有借、贷时必须按方向分列合计，不能把借贷金额相加冒充余额。
    // 分页数据已按方向排序，纯方向页仍写单行“本页合计”；跨方向页写“本页合计（借）”“本页合计（贷）”。
    if headers.first().map(String::as_str) == Some("方向") {
        let has = |dir: &str| {
            rows_page.iter().any(|row| {
                matches!(row.first(), Some(Cell::Text(t)) if t == dir)
            })
        };
        if has("借") && has("贷") {
            let mut out = Vec::new();
            for dir in ["借", "贷"] {
                let sub: Vec<Vec<Cell>> = rows_page
                    .iter()
                    .filter(|row| matches!(row.first(), Some(Cell::Text(t)) if t == dir))
                    .cloned()
                    .collect();
                let mut cells = page_total_cells(headers, &sub, base, a, b)?;
                cells[0] = Cell::Text(format!("本页合计（{dir}）"));
                out.push(cells);
            }
            return Ok(out);
        }
    }
    Ok(vec![page_total_cells(headers, rows_page, base, a, b)?])
}

fn page_total_cells(headers: &[String], rows_page: &[Vec<Cell>], base: &str, a: usize, b: usize) -> Result<Vec<Cell>> {
    if base.starts_with("原账科目核对") {
        let mut cells = vec![Cell::Text("本页包含多级控制数，不加总".into())];
        cells.resize_with(headers.len(), || Cell::Text(String::new()));
        return Ok(cells);
    }
    let mut sum_cells: Vec<Cell> = vec![Cell::Text("本页合计".into())];
    for j in 1..headers.len() {
        let has_amount = rows_page
            .iter()
            .any(|row| matches!(row.get(j), Some(Cell::Amount(_))));
        let has_number = rows_page
            .iter()
            .any(|row| matches!(row.get(j), Some(Cell::Number(_))));
        if !has_amount && !has_number {
            sum_cells.push(Cell::Text(String::new()));
            continue;
        }
        let acc: i128 = rows_page
            .iter()
            .map(|row| match row.get(j) {
                Some(Cell::Amount(v)) | Some(Cell::Number(v)) => *v as i128,
                _ => 0,
            })
            .sum();
        if has_number && !has_amount {
            sum_cells.push(match i64::try_from(acc) {
                Ok(v) => Cell::Number(v),
                Err(_) => Cell::Text(String::new()),
            });
        } else {
            let sealed = money::seal(acc).with_context(|| format!(
                "分页金额合计溢出：表 {base} 列 {j} 列名 {:?} 行区间 {a}..{b} 合计 {acc}",
                headers.get(j)
            ))?;
            sum_cells.push(Cell::Amount(sealed));
        }
    }
    Ok(sum_cells)
}

/// 分页写一张表：表头行、数据行、范围行（本页第 X–Y 行，共 Z 行）与合计行。
/// totals 为假时不写范围/合计行（参数说明等小表）。大表在同一工作簿内续写。
#[allow(clippy::too_many_arguments)]
fn write_pages(
    wb: &mut Workbook,
    base: &str,
    headers: &[String],
    rows: &[Vec<Cell>],
    tail: &[Vec<Cell>],
    per: usize,
    totals: bool,
    fm: &Fmts,
    used: &mut HashSet<String>,
    progress: &mut impl FnMut(usize) -> Result<()>,
    done: &mut usize,
) -> Result<()> {
    let per = per.max(1);
    let pages = plan_pages(used, base, rows.len(), per);
    for (p, name) in pages.iter().enumerate() {
        let a = p * per;
        let b = rows.len().min(a + per);
        let ws = wb.add_worksheet_with_streaming()?;
        ws.set_name(name)?;
        ws.set_freeze_panes(1, 0)?;
        for (j, h) in headers.iter().enumerate() {
            ws.set_column_width(j as u16, col_width(h))?;
        }
        ws.write_row_with_format(0, 0, headers.iter().map(|s| s.as_str()), &fm.head)?;
        for (k, row) in rows[a..b].iter().enumerate() {
            let r = k as u32 + 1;
            for (j, cell) in row.iter().enumerate() {
                put_cell(ws, r, j as u16, cell, fm, false)?;
            }
            *done += 1;
            progress(*done)?;
        }
        if !totals {
            continue;
        }
        // 范围行：列明本页起止与总数（规格 4.5：大表续写须列明起止范围和合计）
        let range = (b - a) as u32 + 1;
        let label = if b > a {
            format!("本页第{}–{}行，共{}行", a + 1, b, rows.len())
        } else {
            format!("本页无数据行，共{}行", rows.len())
        };
        ws.write_string_with_format(range, 0, label, &fm.note)?;
        // 合计行：本页数值列合计（金额列按万分之一元精确累加；混方向页按借/贷分列）
        let mut tr = range + 1;
        let total_rows = page_total_rows(headers, &rows[a..b], base, a, b)?;
        for sum_cells in &total_rows {
            for (j, cell) in sum_cells.iter().enumerate() {
                put_cell(ws, tr, j as u16, cell, fm, true)?;
            }
            tr += 1;
        }
        // 末页合计行之后写总计行（资产合计/负债合计），不计入本页合计
        if p + 1 == pages.len() && !tail.is_empty() {
            for (i, row) in tail.iter().enumerate() {
                let r = tr + i as u32;
                for (j, cell) in row.iter().enumerate() {
                    put_cell(ws, r, j as u16, cell, fm, true)?;
                }
            }
        }
    }
    Ok(())
}

// ────────────────────────────── 模板生成 ──────────────────────────────

/// 生成“期初账龄表”模板（规格 4.2.2）：按当前起算日与分档规则生成，
/// 直接带出已知期初分户供填列。with_party_key 控制是否带“客商编码”列
/// （已知存在同名异户或用户要求区分身份时置真）。
pub fn opening_template(
    buckets: &Buckets,
    start: NaiveDate,
    prefill: &[OpeningPrefill],
    with_party_key: bool,
) -> Result<Vec<u8>> {
    let labels = buckets.labels();
    let mut headers: Vec<String> = OPENING_BASE.iter().map(|s| s.to_string()).collect();
    headers.extend(labels.iter().cloned());
    if with_party_key {
        headers.push("客商编码".into());
    }
    let fm = Fmts::new();
    let buf = Buffer::default();
    let mut wb = Workbook::new();
    wb.save_to_writer_start(buf.clone())?;
    let ws = wb.add_worksheet_with_streaming()?;
    ws.set_name("期初账龄表")?;
    ws.set_freeze_panes(1, 0)?;
    for (j, h) in headers.iter().enumerate() {
        ws.set_column_width(j as u16, col_width(h))?;
    }
    ws.write_row_with_format(0, 0, headers.iter().map(|s| s.as_str()), &fm.head)?;
    // 带出已知日初分户供填列；科目编码按文本写入以保留前导零，各档金额留空待填
    for (i, pf) in prefill.iter().enumerate() {
        let r = i as u32 + 1;
        ws.write_string_with_format(r, 0, start.to_string(), &fm.text_exact)?;
        ws.write_string_with_format(r, 1, &pf.subject_code, &fm.text_exact)?;
        ws.write_string(r, 2, &pf.subject_name)?;
        ws.write_string(r, 3, &pf.party_name)?;
        ws.write_string(r, 4, pf.direction.as_str())?;
        write_amount(ws, r, 5, pf.balance, &fm, false)?;
        if with_party_key {
            ws.write_string(r, 6 + labels.len() as u16, &pf.party_key)?;
        }
    }
    wb.save_to_writer_finish()?;
    drop(wb);
    let data = std::mem::take(&mut *buf.0.lock().unwrap());
    Ok(data)
}

// ────────────────────────────── 导入预览 ──────────────────────────────

/// 读取期初账龄表 .xlsx 并严校验，返回预览。只校验，不改库、不启动计算。
/// expect_start 为当前起算日；为 None 时要求整表一致并返回实际日期。
pub fn read_opening(
    path: &Path,
    buckets: &Buckets,
    expect_start: Option<NaiveDate>,
) -> Result<OpeningImport> {
    let file = path
        .file_name()
        .context("缺少文件名")?
        .to_string_lossy()
        .to_string();
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    ensure!(ext == "xlsx", "期初账龄表须为 .xlsx 文件，读到 {file}");
    let mut book = open_workbook_auto(path).with_context(|| format!("无法打开 {file}"))?;
    let names = book.sheet_names();
    ensure!(
        names.len() == 1,
        "期初账龄表工作簿只允许一张工作表，当前 {} 张：{}",
        names.len(),
        names.join("、")
    );
    let sheet = names[0].clone();
    let data = book
        .worksheet_range(&sheet)
        .with_context(|| format!("无法读取工作表 {sheet}"))?;
    let (r0, c0) = data.start().context("工作表为空")?;
    ensure!((r0, c0) == (0, 0), "表头须位于第1行第1列，当前位置偏移");
    let labels = buckets.labels();
    let mut base: Vec<String> = OPENING_BASE.iter().map(|s| s.to_string()).collect();
    base.extend(labels.iter().cloned());
    // 表头严校验：前 6 列固定 + 分档列随当前规则 + 可选客商编码列
    let mut head: Vec<String> = data
        .rows()
        .next()
        .context("缺少表头")?
        .iter()
        .map(cell_text)
        .collect();
    while head.last().is_some_and(|s| s.is_empty()) {
        head.pop();
    }
    let key_col = if head == base {
        None
    } else if head.len() == base.len() + 1
        && head[..base.len()] == base[..]
        && head[base.len()] == "客商编码"
    {
        Some(base.len())
    } else if head.len() >= base.len() && head[..6] == base[..6] {
        bail!(
            "分档列与当前分档规则不符：应为 {}，读到 {}（档位修改后须重新下载示例）",
            labels.join("、"),
            head[6..].join("、")
        );
    } else {
        bail!(
            "表头不符：应为 {}（可另加“客商编码”列），读到 {}",
            base.join("、"),
            head.join("、")
        );
    };
    let n_bucket = labels.len();
    let mut rows = Vec::new();
    let mut start = expect_start;
    // 同科目、单位、方向且已附客商编码的行才算硬性重复；未附编码的同名行留给核对阶段判断同名异户。
    // 客商编码按等价写法归并判重（如“2025:客户:甲”与“客户:甲”是同一身份），不能绕过判重后相加。
    let mut seen: HashMap<(String, &'static str, String), Vec<(String, usize)>> = HashMap::new();
    for (i, row) in data.rows().enumerate().skip(1) {
        let line = i + 1;
        let get = |j: usize| row.get(j).unwrap_or(&Data::Empty);
        if row.iter().all(|v| cell_text(v).is_empty()) {
            continue;
        }
        let sd = parse_date(get(0)).map_err(|e| anyhow::anyhow!("第{line}行{e}"))?;
        match start {
            None => start = Some(sd),
            Some(s) => ensure!(
                sd == s,
                "第{line}行起算日 {sd} 与 {s} 不符，整表须为同一起算日"
            ),
        }
        let code = cell_text(get(1));
        ensure!(!code.is_empty(), "第{line}行科目编码为空");
        ensure!(
            matches!(get(1), Data::String(_)),
            "第{line}行科目编码“{code}”须按文本填写以保留前导零"
        );
        ensure!(
            code.bytes().all(|c| c.is_ascii_digit()),
            "第{line}行科目编码“{code}”只能为数字"
        );
        let sname = cell_text(get(2));
        ensure!(!sname.is_empty(), "第{line}行科目名称为空");
        let pname = cell_text(get(3));
        ensure!(!pname.is_empty(), "第{line}行往来单位为空");
        let dir_raw = cell_text(get(4));
        let dir = Direction::parse(&dir_raw)
            .map_err(|_| anyhow::anyhow!("第{line}行方向应为“借”或“贷”，读到“{dir_raw}”"))?;
        let balance = amount_of(get(5)).map_err(|e| anyhow::anyhow!("第{line}行期初余额：{e}"))?;
        ensure!(
            balance >= 0,
            "第{line}行期初余额须为正数，由方向区分借贷"
        );
        let mut amounts = Vec::with_capacity(n_bucket);
        for (k, lab) in labels.iter().enumerate() {
            let v = amount_opt(get(6 + k))
                .map_err(|e| anyhow::anyhow!("第{line}行“{lab}”金额：{e}"))?;
            ensure!(v >= 0, "第{line}行“{lab}”金额须为正数");
            amounts.push(v);
        }
        let party_key = key_col.map(|k| cell_text(get(k))).unwrap_or_default();
        let total = money::seal(amounts.iter().map(|&v| v as i128).sum())?;
        ensure!(
            total == balance,
            "第{line}行各档合计 {} 与期初余额 {} 不一致",
            money::fmt(total),
            money::fmt(balance)
        );
        if !party_key.is_empty() {
            let bucket = seen
                .entry((code.clone(), dir.as_str(), pname.clone()))
                .or_default();
            if let Some((_, prev)) = bucket
                .iter()
                .find(|(prev_key, _)| data::party_keys_equivalent(prev_key, &party_key))
            {
                bail!("第{line}行与第{}行重复（同科目、单位、方向、客商编码）", prev + 1);
            }
            bucket.push((party_key.clone(), i));
        }
        rows.push(OpeningRow {
            start_date: sd,
            subject_code: code,
            subject_name: sname,
            party_name: pname,
            party_key,
            direction: dir,
            balance,
            amounts,
            source: OpeningSource {
                kind: "期初导入".into(),
                file: file.clone(),
                sheet: sheet.clone(),
                line,
            },
            extra: false,
        });
    }
    ensure!(!rows.is_empty(), "期初账龄表没有数据行");
    let start_date = start.context("没有数据行")?;
    Ok(OpeningImport { start_date, rows, file, sheet })
}

/// 归集科目：八类标准往来按名称/编码归到类别码；非标保留原码（与取数路由一致）。
fn routed_subject(code: &str, name: &str) -> String {
    match classify::classify(code, name) {
        Some((cat, _)) => classify::CATEGORIES
            .iter()
            .find(|(n, _, _)| *n == cat)
            .map(|(_, c, _)| (*c).to_owned())
            .unwrap_or_else(|| code.to_owned()),
        None => code.to_owned(),
    }
}

/// 客商身份匹配：只认明确填写的客商编码/原辅助身份等价写法，不把往来单位名当作编码。
fn party_key_matches(id: &IdentityBalance, key: &str) -> bool {
    let k = key.trim();
    if k.is_empty() {
        return false;
    }
    id.party_key
        .split(" | ")
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .any(|cand| data::party_keys_equivalent(cand, k))
}

/// 导入核对依据 → 统一校验基准（分户余额、方向控制数、原账身份）。
fn opening_check_state_of_expectation(expect: &OpeningExpectation) -> Result<data::OpeningCheckState> {
    let mut state = data::OpeningCheckState::default();
    for id in &expect.identities {
        let code = routed_subject(&id.subject_code, &id.subject_name);
        let slot = state.book.entry((code.clone(), id.party_name.clone())).or_default();
        match id.direction {
            Direction::Debit => {
                slot.0 = i64::try_from(slot.0 as i128 + id.balance as i128)
                    .map_err(|_| anyhow::anyhow!("导入核对借方余额合计溢出"))?
            }
            Direction::Credit => {
                slot.1 = i64::try_from(slot.1 as i128 + id.balance as i128)
                    .map_err(|_| anyhow::anyhow!("导入核对贷方余额合计溢出"))?
            }
        }
        let keys: Vec<&str> = id
            .party_key
            .split(" | ")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !keys.is_empty() {
            let set = state.identities.entry((code.clone(), id.party_name.clone())).or_default();
            for k in &keys {
                if !set.iter().any(|x| x == k) {
                    set.push((*k).to_owned());
                }
            }
            if keys.len() == 1 {
                let dir = match id.direction {
                    Direction::Debit => "debit",
                    Direction::Credit => "credit",
                };
                state.identity_balances.insert(
                    (code, id.party_name.clone(), keys[0].to_owned()),
                    (dir.to_owned(), id.balance),
                );
            }
        }
    }
    let mut controls: BTreeMap<(String, String), i128> = BTreeMap::new();
    for ct in &expect.controls {
        let subject = routed_subject(&ct.subject_code, "");
        let dir = match ct.direction {
            Direction::Debit => "debit",
            Direction::Credit => "credit",
        };
        *controls.entry((subject, dir.to_owned())).or_default() += ct.total as i128;
    }
    for (k, v) in controls {
        state.controls.insert(k, money::seal(v)?);
    }
    Ok(state)
}

/// 与日初分户和余额表控制数核对（统一走 data::check_opening_lines，与保存、导出、
/// 期初视图同一口径）：重复、漏户、额外分户、方向、金额差异定位到行；同名异户
/// 无法唯一定位的行列出待确认；受控期初分解须显式编码、同组覆盖已知户并与控制数核平。
pub fn match_opening(import: &OpeningImport, expect: &OpeningExpectation) -> Result<OpeningMatch> {
    let subjects: Vec<String> = import
        .rows
        .iter()
        .map(|r| routed_subject(&r.subject_code, &r.subject_name))
        .collect();
    // 无客商编码的同名行分组：组内行数与同名分户数一致时整体待确认；否则重复报错或继续核对。
    let mut groups: HashMap<(String, &'static str, String), Vec<usize>> = HashMap::new();
    for (i, r) in import.rows.iter().enumerate() {
        if r.party_key.is_empty() {
            groups
                .entry((subjects[i].clone(), r.direction.as_str(), r.party_name.clone()))
                .or_default()
                .push(i);
        }
    }
    let mut pending: Vec<PendingRow> = Vec::new();
    let mut ambiguous: HashSet<usize> = HashSet::new();
    for (key, idxs) in &groups {
        if idxs.len() == 1 {
            continue;
        }
        let same_name = expect
            .identities
            .iter()
            .filter(|id| {
                routed_subject(&id.subject_code, &id.subject_name) == key.0
                    && id.direction.as_str() == key.1
                    && id.party_name == key.2
            })
            .count();
        if same_name == idxs.len() {
            for &i in idxs {
                ambiguous.insert(i);
                let r = &import.rows[i];
                pending.push(PendingRow {
                    line: r.source.line,
                    subject_code: subjects[i].clone(),
                    subject_name: r.subject_name.clone(),
                    party_name: r.party_name.clone(),
                    reason: "同名异户：该单位名称在本科目下对应多个分户，须补充客商编码或原辅助身份后重新导入".into(),
                });
            }
        } else {
            let mut raw_codes = BTreeSet::new();
            let dup = idxs.iter().any(|&i| !raw_codes.insert(import.rows[i].subject_code.clone()));
            if dup || same_name != 1 {
                bail!(
                    "第{}行与第{}行重复（同科目、单位、方向，且无客商编码区分）",
                    import.rows[idxs[0]].source.line,
                    import.rows[idxs[1]].source.line
                );
            }
        }
    }
    let state = opening_check_state_of_expectation(expect)?;
    let bucket_count = import.rows.first().map(|r| r.amounts.len()).unwrap_or(0);
    let mut active: Vec<usize> = Vec::new();
    let mut lines: Vec<data::OpeningCheckLine> = Vec::new();
    for (i, row) in import.rows.iter().enumerate() {
        if ambiguous.contains(&i) {
            continue;
        }
        let line = row.source.line;
        // 无编码行若同名分户多于一个或方向无对应分户，沿用明确的同名异户/无对应分户提示。
        if row.party_key.trim().is_empty() {
            let cands: Vec<&IdentityBalance> = expect
                .identities
                .iter()
                .filter(|id| {
                    routed_subject(&id.subject_code, &id.subject_name) == subjects[i]
                        && id.party_name == row.party_name
                })
                .collect();
            let same_dir = cands.iter().filter(|id| id.direction == row.direction).count();
            if same_dir > 1 {
                bail!(
                    "第{}行同名异户：单位 {} 在科目 {} 下对应 {} 个分户，须补充客商编码或原辅助身份",
                    line,
                    row.party_name,
                    row.subject_code,
                    same_dir
                );
            }
            if same_dir == 0 && !cands.is_empty() {
                bail!(
                    "第{}行日初余额中无对应分户：科目 {} 单位 {} 方向 {}（无同名分户或方向不符；补充分户须填客商编码或原辅助身份）",
                    line,
                    row.subject_code,
                    row.party_name,
                    row.direction.as_str()
                );
            }
        }
        // 已有待确认行时不做整表漏户/控制数拦截；只核对能定位的已知分户（与旧行为一致）。
        if !pending.is_empty()
            && !state
                .book
                .get(&(subjects[i].clone(), row.party_name.clone()))
                .is_some_and(|(d, k)| *d > 0 || *k > 0)
        {
            continue;
        }
        active.push(i);
        lines.push(data::OpeningCheckLine {
            label: format!("第{}行", line),
            raw_code: row.subject_code.clone(),
            code: subjects[i].clone(),
            unit: row.party_name.clone(),
            direction: match row.direction {
                Direction::Debit => "debit",
                Direction::Credit => "credit",
            }
            .to_owned(),
            buckets: row.amounts.clone(),
            party_key: row.party_key.clone(),
            imported: true,
            confirmed: true,
        });
    }
    let check = data::check_opening_lines(&state, bucket_count, &lines, false, pending.is_empty())?;
    if let Some(why) = check.reasons.iter().flatten().next() {
        bail!("{why}");
    }
    let mut used = vec![false; expect.identities.len()];
    let mut agg: BTreeMap<usize, OpeningRow> = BTreeMap::new();
    struct ExtraGroup {
        subject: String,
        direction: Direction,
        party_name: String,
        key_first: String,
        row: OpeningRow,
        first_line: usize,
    }
    let mut extras: Vec<ExtraGroup> = Vec::new();
    for (k, &i) in active.iter().enumerate() {
        if !check.accepted[k] {
            continue;
        }
        let row = &import.rows[i];
        let line = row.source.line;
        if check.extra[k] {
            if !pending.is_empty() {
                continue;
            }
            let gi = extras.iter().position(|g| {
                g.subject == subjects[i]
                    && g.direction == row.direction
                    && g.party_name == row.party_name
                    && data::party_keys_equivalent(&g.key_first, &row.party_key)
            });
            if let Some(gi) = gi {
                let g = &mut extras[gi];
                g.row.balance = money::seal(g.row.balance as i128 + row.balance as i128)
                    .with_context(|| format!("第{line}行同户多末级合计超出金额上限"))?;
                g.row.amounts = g
                    .row
                    .amounts
                    .iter()
                    .zip(row.amounts.iter())
                    .enumerate()
                    .map(|(j, (a, b))| {
                        money::seal(*a as i128 + *b as i128)
                            .with_context(|| format!("第{line}行同户多末级第{}档合计超出金额上限", j + 1))
                    })
                    .collect::<Result<Vec<_>>>()?;
                g.first_line = g.first_line.min(line);
            } else {
                let mut r = row.clone();
                r.balance = row.balance;
                r.amounts = row.amounts.clone();
                extras.push(ExtraGroup {
                    subject: subjects[i].clone(),
                    direction: row.direction,
                    party_name: row.party_name.clone(),
                    key_first: row.party_key.clone(),
                    row: r,
                    first_line: line,
                });
            }
            continue;
        }
        // 已知分户：按原账身份归并同户多末级（同名异编码保持独立分户）。
        let target = if row.party_key.trim().is_empty() {
            expect.identities.iter().position(|id| {
                routed_subject(&id.subject_code, &id.subject_name) == subjects[i]
                    && id.party_name == row.party_name
                    && id.direction == row.direction
            })
        } else {
            expect.identities.iter().position(|id| {
                routed_subject(&id.subject_code, &id.subject_name) == subjects[i]
                    && id.party_name == row.party_name
                    && id.direction == row.direction
                    && party_key_matches(id, &row.party_key)
            })
        }
        .or_else(|| {
            expect.identities.iter().position(|id| {
                routed_subject(&id.subject_code, &id.subject_name) == subjects[i]
                    && id.party_name == row.party_name
                    && id.direction == row.direction
            })
        });
        let Some(target) = target else {
            bail!(
                "第{}行日初余额中无对应分户：科目 {} 单位 {} 方向 {}",
                line,
                row.subject_code,
                row.party_name,
                row.direction.as_str()
            );
        };
        match agg.get_mut(&target) {
            Some(prev) => {
                prev.balance = money::seal(prev.balance as i128 + row.balance as i128)
                    .with_context(|| format!("第{line}行同户多末级合计超出金额上限"))?;
                ensure!(
                    prev.amounts.len() == row.amounts.len(),
                    "第{}行分档数与同户前一行不一致",
                    line
                );
                for (a, b) in prev.amounts.iter_mut().zip(row.amounts.iter()) {
                    *a = money::seal(*a as i128 + *b as i128)
                        .with_context(|| format!("第{line}行同户多末级分档合计超出金额上限"))?;
                }
            }
            None => {
                agg.insert(target, row.clone());
            }
        }
        used[target] = true;
    }
    if pending.is_empty() {
        let mut checked: Vec<(usize, OpeningRow)> = Vec::with_capacity(agg.len() + extras.len());
        for (k, mut row) in agg {
            let id = &expect.identities[k];
            ensure!(
                row.balance == id.balance,
                "第{}行期初余额 {} 与日初余额 {} 不一致（差 {}）",
                row.source.line,
                money::fmt(row.balance),
                money::fmt(id.balance),
                money::fmt(row.balance - id.balance)
            );
            if !id.subject_code.is_empty() {
                row.subject_code = id.subject_code.clone();
            }
            if !id.subject_name.is_empty() {
                row.subject_name = id.subject_name.clone();
            }
            if !id.party_name.is_empty() {
                row.party_name = id.party_name.clone();
            }
            checked.push((row.source.line, row));
        }
        // 漏户：日初有余额的分户未被覆盖；待确认组的分户除外。
        for (k, id) in expect.identities.iter().enumerate() {
            if used[k] || id.balance == 0 {
                continue;
            }
            let sid = routed_subject(&id.subject_code, &id.subject_name);
            if groups.contains_key(&(sid, id.direction.as_str(), id.party_name.clone())) {
                continue;
            }
            bail!(
                "日初分户缺少导入行：科目 {}（{}）单位 {} 方向 {} 余额 {}，不能只导入一部分",
                id.subject_code,
                id.subject_name,
                id.party_name,
                id.direction.as_str(),
                money::fmt(id.balance)
            );
        }
        for g in extras {
            let mut row = g.row;
            let nm = category_name(&g.subject);
            row.subject_code = g.subject.clone();
            if !nm.is_empty() {
                row.subject_name = nm;
            }
            row.party_name = g.party_name.clone();
            row.party_key = g.key_first.clone();
            row.extra = true;
            checked.push((row.source.line, row));
        }
        checked.sort_by_key(|(line, _)| *line);
        let matched: Vec<OpeningRow> = checked.into_iter().map(|(_, r)| r).collect();
        pending.sort_by_key(|p| p.line);
        return Ok(OpeningMatch { rows: matched, pending });
    }
    let mut checked: Vec<(usize, OpeningRow)> = Vec::new();
    for (k, mut row) in agg {
        let id = &expect.identities[k];
        if !id.subject_code.is_empty() {
            row.subject_code = id.subject_code.clone();
        }
        if !id.subject_name.is_empty() {
            row.subject_name = id.subject_name.clone();
        }
        if !id.party_name.is_empty() {
            row.party_name = id.party_name.clone();
        }
        checked.push((row.source.line, row));
    }
    checked.sort_by_key(|(line, _)| *line);
    pending.sort_by_key(|p| p.line);
    Ok(OpeningMatch {
        rows: checked.into_iter().map(|(_, r)| r).collect(),
        pending,
    })
}

// ────────────────────────────── 结果导出 ──────────────────────────────

/// 结果页行与资产/负债总计行：写入与回读共用同一转换，避免两套金额口径。
fn result_page_cells(cut: &CutoffReport, n: usize) -> Result<(Vec<Vec<Cell>>, Vec<Vec<Cell>>)> {
    // 结果页按方向分段（借在前、贷在后，段内保持原顺序），使分页尽量落在单一方向；
    // 跨方向页在合计行按借/贷分列，绝不把借贷金额相加当余额。
    let mut ordered: Vec<&SummaryRow> = cut.rows.iter().collect();
    ordered.sort_by_key(|r| match r.direction {
        Direction::Debit => 0u8,
        Direction::Credit => 1u8,
    });
    let rows: Vec<Vec<Cell>> = ordered
        .into_iter()
        .map(|r| {
            let mut cells = vec![
                Cell::Text(r.direction.as_str().into()),
                Cell::Text(r.subject_code.clone()),
                Cell::Text(r.subject_name.clone()),
                Cell::Text(r.party_name.clone()),
                Cell::Text(r.party_key.clone()),
            ];
            cells.extend(r.buckets.iter().map(|&v| Cell::Amount(v)));
            cells.push(Cell::Amount(r.negative));
            cells.push(Cell::Amount(r.closing));
            cells.push(Cell::Amount(r.opening_carry));
            cells.push(Cell::Text(r.remark.clone()));
            cells
        })
        .collect();
    // 资产与负债分别合计，避免相加形成无业务含义的一个总数；放在 tail，末页不计入本页合计
    let mut tail: Vec<Vec<Cell>> = Vec::new();
    fn total_of(sel: &[&SummaryRow], f: impl Fn(&SummaryRow) -> i64) -> Result<i64> {
        let sum: i128 = sel.iter().map(|r| f(r) as i128).sum();
        money::seal(sum).with_context(|| format!("结果页汇总溢出：行数 {} 合计 {} 明细 {:?}", sel.len(), sum, sel.iter().map(|r| (r.subject_code.clone(), r.party_name.clone(), r.buckets.clone(), r.negative, r.closing)).collect::<Vec<_>>()))
    }
    for (label, dir) in [("资产合计", Direction::Debit), ("负债合计", Direction::Credit)] {
        let sel: Vec<&SummaryRow> = cut.rows.iter().filter(|r| r.direction == dir).collect();
        if sel.is_empty() {
            continue;
        }
        let mut cells: Vec<Cell> = vec![Cell::Text(label.into())];
        cells.extend((1..RESULT_BASE.len()).map(|_| Cell::Text(String::new())));
        for k in 0..n {
            cells.push(Cell::Amount(total_of(&sel, |r| r.buckets[k])?));
        }
        cells.push(Cell::Amount(total_of(&sel, |r| r.negative)?));
        cells.push(Cell::Amount(total_of(&sel, |r| r.closing)?));
        cells.push(Cell::Amount(total_of(&sel, |r| r.opening_carry)?));
        cells.push(Cell::Text(String::new()));
        tail.push(cells);
    }
    Ok((rows, tail))
}

/// 期初账龄表来源页表头与行：写入与回读共用同一转换。
fn opening_source_headers(labels: &[String]) -> Vec<String> {
    let mut headers: Vec<String> = [
        "来源类别", "文件名", "工作表", "原行", "科目编码", "科目名称", "往来单位", "客商编码", "方向", "期初余额",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    headers.extend(labels.iter().cloned());
    headers
}

fn opening_source_cells(list: &[OpeningSourceRow]) -> Vec<Vec<Cell>> {
    list.iter()
        .map(|o| {
            let mut cells = vec![
                Cell::Text(o.kind.clone()),
                Cell::Text(o.file.clone()),
                Cell::Text(o.sheet.clone()),
                Cell::Number(o.line as i64),
                Cell::Text(o.subject_code.clone()),
                Cell::Text(o.subject_name.clone()),
                Cell::Text(o.party_name.clone()),
                Cell::Text(o.party_key.clone()),
                Cell::Text(o.direction.as_str().into()),
                Cell::Amount(o.balance),
            ];
            cells.extend(o.amounts.iter().map(|&v| Cell::Amount(v)));
            cells
        })
        .collect()
}

/// 生成完整账龄工作簿字节（结果页、证据、核对、期初来源、参数说明）。
/// progress 按已写行数回调，返回 Err 即取消导出；返回缓冲区，落盘与禁止覆盖由对接分工负责。
pub fn build_workbook(
    book: &AgingWorkbook,
    mut progress: impl FnMut(usize) -> Result<()>,
) -> Result<Vec<u8>> {
    let fm = Fmts::new();
    let labels = book.buckets.labels();
    let n = labels.len();
    // 结果页分档自洽（4.5-3：各档金额之和等于最终余额）
    for cut in &book.cutoffs {
        for r in &cut.rows {
            ensure!(
                r.buckets.len() == n,
                "科目 {} 单位 {} 分档数 {} 与当前 {} 档不符",
                r.subject_code,
                r.party_name,
                r.buckets.len(),
                n
            );
            let total = money::seal(
                r.buckets.iter().map(|&v| v as i128).sum::<i128>() + r.negative as i128,
            )?;
            ensure!(
                total == r.closing,
                "科目 {} 单位 {} 各档合计与负余额单列之和 {} 与期末余额 {} 不一致",
                r.subject_code,
                r.party_name,
                money::fmt(total),
                money::fmt(r.closing)
            );
        }
    }
    for e in &book.evidence {
        ensure!(
            !e.bucket.is_empty(),
            "证据行科目 {} 单位 {} 缺少档位文本",
            e.subject_code,
            e.party_name
        );
    }
    for o in &book.opening_sources {
        ensure!(
            o.amounts.len() == n,
            "期初来源行科目 {} 分档数 {} 与当前 {} 档不符",
            o.subject_code,
            o.amounts.len(),
            n
        );
    }
    // 勾稽差异（4.5-4：未解决的关键差异只出预览，完整结果须核对平）
    let mut has_diff = false;
    for c in &book.checks {
        if check_calc(c) != c.engine_closing as i128 {
            has_diff = true;
        }
    }
    ensure!(
        !has_diff || book.meta.preview,
        "原账勾稽存在未解决差异，完整结果须核对平后导出；如需先行交付请以预览稿导出"
    );
    ensure!(!book.cutoffs.is_empty(), "没有可导出的结果页");
    let per = if book.rows_per_sheet == 0 { PAGE_DEFAULT } else { book.rows_per_sheet };

    let buf = Buffer::default();
    let mut wb = Workbook::new();
    wb.save_to_writer_start(buf.clone())?;
    let mut used: HashSet<String> = HashSet::new();
    let mut done = 0usize;

    // 结果页：每个截止日一张，方向行在前、资产与负债分别汇总
    let mut sum_headers: Vec<String> = RESULT_BASE.iter().map(|s| s.to_string()).collect();
    sum_headers.extend(labels.iter().cloned());
    sum_headers.push(NEGATIVE_HEADER.to_string());
    sum_headers.extend(RESULT_TAIL.iter().map(|s| s.to_string()));
    for (ci, cut) in book.cutoffs.iter().enumerate() {
        let base = if ci == 0 {
            "账龄计算结果".to_string()
        } else {
            format!("账龄计算结果({})", cut.cutoff)
        };
        let (rows, tail) = result_page_cells(cut, n)?;
        write_pages(&mut wb, &base, &sum_headers, &rows, &tail, per, true, &fm, &mut used, &mut progress, &mut done)?;
    }

    // 证据页：期末余额构成及账龄依据（批次层，每笔去向可解释）
    if !book.evidence.is_empty() {
        let headers = evidence_headers();
        let rows = evidence_cells(&book.evidence);
        write_pages(&mut wb, "期末余额构成及账龄依据", &headers, &rows, &[], per, true, &fm, &mut used, &mut progress, &mut done)?;
    }

    // 核对页：原账勾稽（期初＋借－贷＝期末，差异列独立列示）
    if !book.checks.is_empty() {
        let headers = check_headers();
        let rows = check_cells(&book.checks);
        write_pages(&mut wb, "原账勾稽", &headers, &rows, &[], per, true, &fm, &mut used, &mut progress, &mut done)?;
    }

    // 期初账龄表来源页：保留来源类别、文件名、表名、原行与原分档（规格 4.2.2）
    if !book.opening_sources.is_empty() {
        let headers = opening_source_headers(&labels);
        let rows = opening_source_cells(&book.opening_sources);
        write_pages(&mut wb, "期初账龄表来源", &headers, &rows, &[], per, true, &fm, &mut used, &mut progress, &mut done)?;
    }

    // 其他专项明细：连续计龄、重分类、对抵、改判记录等（没有发生的专项不生成空表）
    for ex in &book.extras {
        if ex.rows.is_empty() {
            continue;
        }
        let base = safe_name(&ex.name);
        write_pages(&mut wb, &base, &ex.headers, &ex.rows, &[], per, true, &fm, &mut used, &mut progress, &mut done)?;
    }

    // 参数说明：导出前列明起止日、期初依据、科目范围、票据、预览状态（规格 4.5）
    {
        let headers = vec!["参数".to_string(), "值".to_string()];
        let m = &book.meta;
        // 试算与预览是两个独立标记，同时成立时均须注明，不能互相覆盖。
        let nature = match (m.trial, m.preview) {
            (true, true) => "临时试算（未写回）· 预览稿（存在未核实事项，仅列示核对结果）",
            (true, false) => "临时试算，未写回",
            (false, true) => "预览稿（存在未核实事项，仅列示核对结果）",
            (false, false) => "正式结果",
        };
        let mut rows: Vec<Vec<Cell>> = [
            ("起算日", m.start_date.to_string()),
            ("截止日", m.cutoff_date.to_string()),
            ("结果编号", m.result_id.clone()),
            ("完成时间", m.finished_at.clone()),
            ("期初依据", m.opening_basis.clone()),
            ("科目范围", m.subject_scope.clone()),
            ("含应收票据", if m.include_bills { "是" } else { "否" }.to_string()),
            ("金额单位", "元（精确到万分之一）".to_string()),
            ("分档规则", labels.join("；")),
            (
                "计算口径",
                "先进先出核销；期初指定档按区间推移取最老相交档；分档边界点归前档".to_string(),
            ),
            ("导出性质", nature.to_string()),
            ("导出范围", "整份结果（全部截止日及明细，不受当前筛选影响）".to_owned()),
            ("试算标记", if m.trial { "是（临时试算，未写回）" } else { "否" }.to_string()),
            ("预览标记", if m.preview { "是（存在未核实事项）" } else { "否" }.to_string()),
            (
                "核对差异",
                if has_diff {
                    "存在未解决差异，详见原账勾稽"
                } else if m.preview {
                    "存在待核查事项，请结合原账核对说明、跨年分户核对或待核实事项复核"
                } else {
                    "无"
                }.to_string(),
            ),
        ]
        .iter()
        .map(|(k, v)| vec![Cell::Text(k.to_string()), Cell::Text(v.clone())])
        .collect();
        for note in &m.notes {
            let label = if note.starts_with("待核实") { "未核实事项" } else { "说明事项" };
            rows.push(vec![Cell::Text(label.into()), Cell::Text(note.clone())]);
        }
        write_pages(&mut wb, "参数说明", &headers, &rows, &[], per, false, &fm, &mut used, &mut progress, &mut done)?;
    }

    wb.save_to_writer_finish()?;
    drop(wb);
    progress(done)?;
    let data = std::mem::take(&mut *buf.0.lock().unwrap());
    verify_workbook_readback(&data, book)?;
    Ok(data)
}

// ────────────────────── 与取数/存储分工的数据适配 ──────────────────────
// 以下函数把核心分工的数据契约（store 载荷、data 日初、input 期初分配）转换为本文件的
// 读写结构：对接分工（workspace / 后台导出）只需调用这些适配函数与三个入口函数。

#[cfg(test)]
use super::data::DayOpen;
use super::engine::{Entry as EngineEntry, PartyResult as EngineResult};
use super::flow::{Pending as FlowPending, Record as FlowRecord};
use super::input::Allocation;
use super::offset::{OffsetRecord, ReclassRecord};
use super::store::{Header as StoreHeader, Payload as StorePayload};

/// 日初分户与科目控制数 → 导入核对依据。分户净额（借－贷）按真实方向拆成带方向余额；
/// 控制数按分户的（科目、真实方向）汇总，不是把科目净额单边当作方向合计。
#[cfg(test)]
pub fn expectation_from_day_open(open: &DayOpen) -> OpeningExpectation {
    let mut ex = OpeningExpectation::default();
    for ((code, unit), net) in &open.parts {
        if *net == 0 {
            continue;
        }
        let (dir, bal) = if *net > 0 {
            (Direction::Debit, *net)
        } else {
            (Direction::Credit, -*net)
        };
        let key = open
            .identities
            .get(&(code.clone(), unit.clone()))
            .cloned()
            .unwrap_or_default();
        ex.identities.push(IdentityBalance {
            subject_code: code.clone(),
            subject_name: String::new(),
            party_key: key,
            party_name: unit.clone(),
            direction: dir,
            balance: bal,
        });
    }
    let mut sums: BTreeMap<(String, Direction), i128> = BTreeMap::new();
    for id in &ex.identities {
        *sums
            .entry((id.subject_code.clone(), id.direction))
            .or_default() += id.balance as i128;
    }
    for ((code, direction), total) in sums {
        if let Ok(total) = i64::try_from(total) {
            ex.controls.push(ControlTotal { subject_code: code, direction, total });
        }
    }
    ex
}

/// 期初分配（手工单行或导入整表）→ 期初账龄表来源行。
/// names 为科目编码 → 科目名称（可由调用方从余额表或结果中带出，缺省留空）。
#[cfg(test)]
pub fn opening_rows_from_allocations(
    allocs: &[Allocation],
    names: &HashMap<String, String>,
) -> Result<Vec<OpeningSourceRow>> {
    let mut out = Vec::with_capacity(allocs.len());
    for a in allocs {
        let balance = money::seal(a.buckets.iter().map(|&v| v as i128).sum())?;
        let kind = match a.source.as_str() {
            "手工" => "手工指定",
            "导入" => "期初导入",
            other => other,
        };
        out.push(OpeningSourceRow {
            subject_code: a.code.clone(),
            subject_name: names.get(&a.code).cloned().unwrap_or_default(),
            party_name: a.unit.clone(),
            party_key: a.party_key.clone(),
            direction: match a.direction.as_str() {
                "debit" => Direction::Debit,
                _ => Direction::Credit,
            },
            balance,
            amounts: a.buckets.clone(),
            kind: kind.to_string(),
            file: a.file.clone(),
            sheet: a.sheet.clone(),
            line: a.row.max(0) as usize,
        });
    }
    Ok(out)
}

/// 结果头 → 导出说明（日期解析失败即报错，不用空日期导出）。
pub fn meta_from_header(h: &StoreHeader, trial: bool) -> Result<ExportMeta> {
    Ok(ExportMeta {
        start_date: NaiveDate::parse_from_str(&h.start_date, "%Y-%m-%d")
            .with_context(|| format!("结果头起算日无法识别：{}", h.start_date))?,
        cutoff_date: NaiveDate::parse_from_str(&h.cutoff_date, "%Y-%m-%d")
            .with_context(|| format!("结果头截止日无法识别：{}", h.cutoff_date))?,
        preview: h.preview,
        trial,
        result_id: h.id.clone(),
        finished_at: h.finished_at.clone(),
        opening_basis: h.opening_source.clone(),
        subject_scope: h
            .scope
            .iter()
            .map(|s| format!("{} {}", s.level, s.category))
            .collect::<Vec<_>>()
            .join("；"),
        include_bills: h.include_bills,
        notes: Vec::new(),
    })
}

/// 证据行备注：汇总重分类、票据口径、承接链与待核实信息。
fn entry_remark(e: &EngineEntry) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !e.reclassified_from.is_empty() {
        parts.push(format!("【重分类】自 {} 转入", e.reclassified_from));
    }
    if !e.bill_note.is_empty() {
        parts.push(format!("【票据】{}", e.bill_note));
    }
    if !e.continuity_origin.is_empty() {
        parts.push(format!("【承接链】{}", e.continuity_origin));
    }
    if !e.continuity_pending.is_empty() {
        parts.push(format!("【待核实】{}", e.continuity_pending.join("、")));
    }
    parts.join("；")
}

fn evidence_of(r: &EngineResult, labels: &[String]) -> Vec<EvidenceRow> {
    r.entries
        .iter()
        .map(|e| EvidenceRow {
            raw_code: e.raw_code.clone(),
            raw_name: e.raw_name.clone(),
            subject_code: r.code.clone(),
            subject_name: r.name.clone(),
            party_name: r.unit.clone(),
            source: e.source.clone(),
            source_date: e
                .source_date
                .as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()),
            amount: e.amount,
            days: Some(e.days),
            bucket: match e.bucket {
                b if b >= 0 => labels.get(b as usize).cloned().unwrap_or_default(),
                _ => "负余额单列".to_string(),
            },
            remark: entry_remark(e),
        })
        .collect()
}

fn json_amount(v: &Value) -> Option<i64> {
    match v {
        Value::String(s) if !s.trim().is_empty() => money::parse(s).ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

fn amount_cell(v: &Value) -> Cell {
    match json_amount(v) {
        Some(n) => Cell::Amount(n),
        None => Cell::Text(v.as_str().unwrap_or_default().to_owned()),
    }
}

/// 结果载荷所附原账勾稽（对抵、重分类之前的原账逐户数）→ 核对页行。
fn checks_from_reconcile(p: &StorePayload, rows: &[SummaryRow]) -> Result<Option<Vec<CheckRow>>> {
    let Some(list) = p
        .reconcile
        .get("accounts")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty())
    else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let Some(code) = item.get("code").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let unit = item.get("unit").and_then(Value::as_str).unwrap_or("").to_owned();
        let dir_text = item
            .get("dir")
            .and_then(Value::as_str)
            .or_else(|| item.get("direction").and_then(Value::as_str))
            .unwrap_or("");
        let direction = match dir_text {
            "借" | "debit" => Direction::Debit,
            "贷" | "credit" => Direction::Credit,
            _ => continue,
        };
        // 对抵后可能整科目没有余额，原账名称仍应保留。
        let name = item["name"].as_str().filter(|s| !s.is_empty()).map(str::to_owned)
            .or_else(|| rows.iter().find(|r| r.subject_code == code && r.party_name == unit)
                .or_else(|| rows.iter().find(|r| r.subject_code == code))
                .map(|r| r.subject_name.clone()))
            .unwrap_or_default();
        let amount = |key: &str| json_amount(&item[key])
            .with_context(|| format!("原账勾稽科目 {code} 缺少有效金额 {key}"));
        out.push(CheckRow {
            subject_code: code.to_owned(),
            subject_name: name,
            party_name: unit,
            direction,
            opening: amount("opening")?,
            debit: amount("debit")?,
            credit: amount("credit")?,
            engine_closing: amount("closing")?,
        });
    }
    Ok(if out.is_empty() { None } else { Some(out) })
}

/// 原账控制数、分户缺口与核对说明（勾稽层）；没有发生核对内容时不生成空表。
fn reconcile_extra_sheets(v: &Value) -> Result<Vec<ExtraSheet>> {
    let mut out = Vec::new();
    if !v.is_object() {
        return Ok(out);
    }
    let arr = |k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let start = arr("subjectStart");
    let cutoff = arr("subjectCutoff");
    if !start.is_empty() || !cutoff.is_empty() {
        // 键含原科目码与归集科目码：多个原码同归一个类别时各占一行，不能互相覆盖或错配。
        let key_of = |r: &Value| -> Option<(String, String)> {
            let code = r.get("code").and_then(Value::as_str)?;
            let raw = r.get("raw").and_then(Value::as_str).unwrap_or(code);
            Some((raw.to_owned(), code.to_owned()))
        };
        let mut map: BTreeMap<(String, String), (Option<Value>, Option<Value>)> = BTreeMap::new();
        for r in &start {
            if let Some(key) = key_of(r) {
                map.entry(key).or_default().0 = Some(r.clone());
            }
        }
        for r in &cutoff {
            if let Some(key) = key_of(r) {
                map.entry(key).or_default().1 = Some(r.clone());
            }
        }
        let cell = |row: &Option<Value>, k: &str| match row {
            Some(r) => amount_cell(&r[k]),
            None => Cell::Text(String::new()),
        };
        let headers: Vec<String> = [
            "原科目编码", "归集科目编码", "起算日控制数", "起算日分户合计", "起算日差额", "截止日控制数", "截止日分户合计", "截止日差额",
            "起算日依据", "截止日依据", "起算日顶级控制", "截止日顶级控制",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let rows: Vec<Vec<Cell>> = map
            .into_iter()
            .map(|((raw, code), (a, b))| {
                vec![
                    Cell::Text(raw),
                    Cell::Text(code),
                    cell(&a, "control"),
                    cell(&a, "parts"),
                    cell(&a, "gap"),
                    cell(&b, "control"),
                    cell(&b, "parts"),
                    cell(&b, "gap"),
                    Cell::Text(a.as_ref().and_then(|r| r["basis"].as_str()).unwrap_or_default().into()),
                    Cell::Text(b.as_ref().and_then(|r| r["basis"].as_str()).unwrap_or_default().into()),
                    Cell::Text(a.as_ref().and_then(|r| r["top"].as_bool()).map(|v| if v { "是" } else { "否" }).unwrap_or_default().into()),
                    Cell::Text(b.as_ref().and_then(|r| r["top"].as_bool()).map(|v| if v { "是" } else { "否" }).unwrap_or_default().into()),
                ]
            })
            .collect();
        if !rows.is_empty() {
            out.push(ExtraSheet { name: "原账科目核对".into(), headers, rows });
        }
    }
    let party = arr("partyCutoff");
    if !party.is_empty() {
        let headers: Vec<String> = ["科目编码", "往来单位", "截止日日末账面", "截止日账龄结果", "差额", "原科目编码"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let rows: Vec<Vec<Cell>> = party
            .iter()
            .map(|r| {
                vec![
                    Cell::Text(r["code"].as_str().unwrap_or_default().to_owned()),
                    Cell::Text(r["unit"].as_str().unwrap_or_default().to_owned()),
                    amount_cell(&r["eod"]),
                    amount_cell(&r["aged"]),
                    amount_cell(&r["gap"]),
                    Cell::Text(r["raw"].as_str().unwrap_or_default().into()),
                ]
            })
            .collect();
        out.push(ExtraSheet { name: "原账分户缺口".into(), headers, rows });
    }
    let mut years = Vec::new();
    for key in ["yearBridges", "yearObservations"] {
        for r in arr(key) {
            let text = |k: &str| Cell::Text(r[k].as_str().unwrap_or_default().into());
            years.push(vec![
                text("raw"), text("unit"), Cell::Text(r["year"].to_string()),
                amount_cell(&r["previous"]), amount_cell(&r["opening"]), amount_cell(&r["gap"]),
                text("status"), Cell::Text(if r["blocking"] == true { "是" } else { "否" }.into()),
            ]);
        }
    }
    if !years.is_empty() {
        out.push(ExtraSheet {
            name: "跨年分户核对".into(),
            headers: ["原科目编码","往来单位","年度","上年末","本年初","差额","状态","是否阻断"]
                .into_iter().map(String::from).collect(),
            rows: years,
        });
    }
    let notes: Vec<String> = arr("notes")
        .iter()
        .filter_map(|x| x.as_str().map(str::to_owned))
        .collect();
    let gaps = arr("startGaps");
    let mut details = Vec::new();
    for (key, label) in [("startDetails","起算日明细"), ("cutoffDetails","截止日明细"), ("blockers","阻断原因")] {
        for s in arr(key) {
            if let Some(note) = s.as_str() {
                details.push(vec![Cell::Text(label.into()), Cell::Text(String::new()), Cell::Text(note.into())]);
            }
        }
    }
    if !notes.is_empty() || !gaps.is_empty() || !details.is_empty() {
        let headers: Vec<String> = ["类别", "科目编码", "内容或差额"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut rows: Vec<Vec<Cell>> = notes
            .into_iter()
            .map(|n| vec![Cell::Text("核对说明".into()), Cell::Text(String::new()), Cell::Text(n)])
            .collect();
        rows.extend(details);
        for r in &gaps {
            rows.push(vec![
                Cell::Text("起算日缺口".into()),
                Cell::Text(r["code"].as_str().unwrap_or_default().to_owned()),
                if r["unknown"] == true { Cell::Text("缺少依据".into()) } else { amount_cell(&r["gap"]) },
            ]);
        }
        out.push(ExtraSheet { name: "原账核对说明".into(), headers, rows });
    }
    Ok(out)
}

/// 结果页备注按计龄来源类别生成：默认起算须提示实际账龄可能更长；指定档注明按期初档推移。
fn summary_remark(r: &EngineResult) -> String {
    let specified = !r.opening_buckets.is_empty()
        || r.entries.iter().any(|e| e.source.starts_with("期初余额("));
    let Some(text) = r.origin_start.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return if specified { "按期初档推移".to_owned() } else { String::new() };
    };
    if text.contains("实际账龄") {
        return text.to_owned();
    }
    let is_date = text.len() == 10
        && text.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() }
        });
    if is_date {
        if specified {
            format!("按期初档推移（自 {text} 起算）")
        } else {
            format!("默认自 {text} 起算，实际账龄可能更长")
        }
    } else {
        text.to_owned()
    }
}

/// 完整结果载荷 → 工作簿输入。opening_rows 来自 save_allocations 的期初分配；
/// 计算警告与待核实事项并入导出说明。多截止日结果由调用方按 cutoffs 传入（当前载荷为单截止日）。
pub fn workbook_from_payload(
    p: &StorePayload,
    meta: &ExportMeta,
    buckets: &Buckets,
    opening_rows: Vec<OpeningSourceRow>,
    rows_per_sheet: usize,
) -> Result<AgingWorkbook> {
    let labels = buckets.labels();
    let mut rows = Vec::with_capacity(p.results.len());
    let mut evidence = Vec::new();
    let key_by_household: HashMap<(String, String), String> = opening_rows
        .iter()
        .filter(|o| !o.party_key.is_empty())
        .map(|o| ((o.subject_code.clone(), o.party_name.clone()), o.party_key.clone()))
        .collect();
    for r in &p.results {
        // 各档与负余额单列之和必须等于期末余额；不一致属于引擎缺陷，导出前即拒绝
        let raw_total: i128 = r.buckets.iter().map(|&v| v as i128).sum::<i128>() + r.negative as i128;
        let total = money::seal(raw_total).with_context(|| format!(
            "结果行 {} {} 金额溢出：buckets={:?} negative={} closing={}",
            r.code, r.unit, r.buckets, r.negative, r.closing
        ))?;
        ensure!(
            total == r.closing,
            "科目 {} 单位 {} 各档合计与负余额单列之和 {} 与期末余额 {} 不一致",
            r.code,
            r.unit,
            money::fmt(total),
            money::fmt(r.closing)
        );
        let opening_carry = money::seal(
            r.entries
                .iter()
                .filter(|e| e.amount > 0 && e.source.starts_with("期初余额"))
                .map(|e| e.amount as i128)
                .sum(),
        )?;
        rows.push(SummaryRow {
            subject_code: r.code.clone(),
            subject_name: r.name.clone(),
            party_name: r.unit.clone(),
            party_key: key_by_household
                .get(&(r.code.clone(), r.unit.clone()))
                .cloned()
                .unwrap_or_default(),
            direction: match r.direction.as_str() {
                "debit" => Direction::Debit,
                _ => Direction::Credit,
            },
            buckets: r.buckets.clone(),
            negative: r.negative,
            opening_carry,
            closing: r.closing,
            remark: summary_remark(r),
        });
        evidence.extend(evidence_of(r, &labels));
    }
    // 原账勾稽优先取计算结果所附对抵前原账记录；旧载荷缺该记录时退回本次结果。
    let checks = match checks_from_reconcile(p, &rows)? {
        Some(list) => list,
        None => {
            let mut list = Vec::with_capacity(p.results.len());
            for r in &p.results {
                list.push(CheckRow {
                    subject_code: r.code.clone(),
                    subject_name: r.name.clone(),
                    party_name: r.unit.clone(),
                    direction: match r.direction.as_str() {
                        "debit" => Direction::Debit,
                        _ => Direction::Credit,
                    },
                    opening: r.opening,
                    debit: r.debit,
                    credit: r.credit,
                    engine_closing: r.closing,
                });
            }
            list
        }
    };
    // 专项明细表：没有发生的专项不生成空表
    let mut extras = Vec::new();
    if !p.records.is_empty() {
        let headers: Vec<String> = [
            "编号", "类型", "转出单位", "转出科目", "转入单位", "转入科目", "金额", "原日期", "依据", "状态", "承接链",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let rws: Vec<Vec<Cell>> = p
            .records
            .iter()
            .map(|r: &FlowRecord| {
                vec![
                    Cell::Text(r.id.clone()),
                    Cell::Text(r.kind.clone()),
                    Cell::Text(r.from_unit.clone()),
                    Cell::Text(r.from_code.clone()),
                    Cell::Text(r.to_unit.clone()),
                    Cell::Text(r.to_code.clone()),
                    Cell::Amount(r.amount),
                    Cell::Text(r.origin_date.clone().unwrap_or_default()),
                    Cell::Text(r.basis.clone()),
                    Cell::Text(r.status.clone()),
                    Cell::Text(r.path.clone()),
                ]
            })
            .collect();
        extras.push(ExtraSheet { name: "处理与承接记录".into(), headers, rows: rws });
    }
    if !p.pending.is_empty() {
        let headers: Vec<String> = ["原因", "涉及分户", "原行号", "金额"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let rws: Vec<Vec<Cell>> = p
            .pending
            .iter()
            .map(|d: &FlowPending| {
                vec![
                    Cell::Text(d.reason.clone()),
                    Cell::Text(d.keys.iter().map(|(c, u)| format!("{c}/{u}")).collect::<Vec<_>>().join("；")),
                    Cell::Text(d.rows.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("、")),
                    Cell::Amount(d.amount),
                ]
            })
            .collect();
        extras.push(ExtraSheet { name: "待核实事项".into(), headers, rows: rws });
    }
    if !p.reclass.is_empty() {
        let headers: Vec<String> = ["单位", "原科目", "原余额", "转入科目", "金额"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let rws: Vec<Vec<Cell>> = p
            .reclass
            .iter()
            .map(|r: &ReclassRecord| {
                vec![
                    Cell::Text(r.unit.clone()),
                    Cell::Text(r.from_subject.clone()),
                    Cell::Amount(r.from_balance),
                    Cell::Text(r.to_subject.clone()),
                    Cell::Amount(r.amount),
                ]
            })
            .collect();
        extras.push(ExtraSheet { name: "重分类记录".into(), headers, rows: rws });
    }
    if !p.offsets.is_empty() {
        let headers: Vec<String> = ["往来组合", "单位", "资产侧余额", "负债侧余额", "对抵金额", "净额"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let rws: Vec<Vec<Cell>> = p
            .offsets
            .iter()
            .map(|o: &OffsetRecord| {
                vec![
                    Cell::Text(o.pair.clone()),
                    Cell::Text(o.unit.clone()),
                    Cell::Amount(o.asset),
                    Cell::Amount(o.liability),
                    Cell::Amount(o.offset),
                    Cell::Amount(o.net),
                ]
            })
            .collect();
        extras.push(ExtraSheet { name: "对抵记录".into(), headers, rows: rws });
    }
    extras.extend(reconcile_extra_sheets(&p.reconcile)?);
    let mut m = meta.clone();
    for w in &p.warnings {
        if !m.notes.contains(w) {
            m.notes.push(w.clone());
        }
    }
    for d in &p.pending {
        let note = format!("待核实：{}（{}）", d.reason, money::fmt(d.amount));
        if !m.notes.contains(&note) {
            m.notes.push(note);
        }
    }
    Ok(AgingWorkbook {
        meta: m,
        buckets: buckets.clone(),
        cutoffs: vec![CutoffReport { cutoff: meta.cutoff_date, rows }],
        evidence,
        checks,
        opening_sources: opening_rows,
        extras,
        rows_per_sheet,
    })
}

// ────────────────────── 生产入口：模板 / 导入预览 / 导出 ──────────────────────

fn parse_limits_value(a: &Value, saved: Option<&input::Settings>) -> Result<Vec<i64>> {
    match a.get("limitsDays") {
        None | Some(Value::Null) => Ok(saved
            .map(|s| s.limits_days.clone())
            .unwrap_or_else(|| buckets::DEFAULT_LIMITS.to_vec())),
        Some(Value::Array(list)) => list
            .iter()
            .map(|x| x.as_i64().ok_or_else(|| anyhow::anyhow!("分档上限必须是天数")))
            .collect(),
        Some(_) => bail!("limitsDays 须为天数数组"),
    }
}

pub(super) fn parse_bills_value(a: &Value, saved: Option<&input::Settings>) -> Result<bool> {
    match a.get("includeBills") {
        None | Some(Value::Null) => Ok(saved.map(|s| s.include_bills).unwrap_or(false)),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => bail!("includeBills 须为布尔值"),
    }
}

pub(super) fn parse_scope_value(a: &Value, saved: Option<&input::Settings>) -> Result<Vec<classify::ScopeItem>> {
    match a.get("subjectScope") {
        None | Some(Value::Null) => {
            Ok(saved.map(|s| s.subject_scope.clone()).unwrap_or_default())
        }
        Some(Value::Array(list)) => {
            let scope: Vec<classify::ScopeItem> = list
                .iter()
                .map(|x| {
                    serde_json::from_value::<classify::ScopeItem>(x.clone())
                        .map_err(|e| anyhow::anyhow!("科目范围声明无法识别：{e}"))
                })
                .collect::<Result<Vec<_>>>()?;
            classify::validate_scope(&scope)?;
            Ok(scope)
        }
        Some(_) => bail!("subjectScope 须为数组"),
    }
}

/// 起算日规则：请求显式给出 > 已存设置 > 账套可用默认日。
fn resolve_start_date(
    c: &Connection,
    a: &Value,
    saved: Option<&input::Settings>,
    required: bool,
) -> Result<Option<NaiveDate>> {
    let text = a
        .get("startDate")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| saved.map(|s| s.start_date.clone()))
        .or_else(|| data::default_dates(c).ok().map(|d| d.0));
    match text {
        Some(t) => Ok(Some(input::valid_date(&t)?)),
        None if required => bail!("账套尚未导入序时账，无法确定起算日"),
        None => Ok(None),
    }
}

/// 原始科目最近名称（供识别归集科目类别）。
fn raw_name_text(c: &Connection, code: &str) -> Result<String> {
    Ok(c.query_row(
        "SELECT coalesce(name,'') FROM entries WHERE code=? AND coalesce(name,'')!=''
         ORDER BY p DESC, id DESC LIMIT 1",
        [code],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()?
    .flatten()
    .unwrap_or_default())
}

/// 与取数模块一致的科目路由：票据优先、八类归集、非标一级按声明纳入。
fn route_category(
    code: &str,
    name: &str,
    scope: &[classify::ScopeItem],
    include_bills: bool,
) -> Option<(&'static str, &'static str, bool)> {
    if classify::is_bill(code, name) {
        return if include_bills {
            Some((classify::BILL_CODE, "应收票据", true))
        } else {
            None
        };
    }
    if let Some((cat, _)) = classify::classify(code, name) {
        let hit = classify::CATEGORIES.iter().copied().find(|(n, _, _)| *n == cat)?;
        return Some((hit.1, hit.0, hit.2));
    }
    let level: String = code.chars().take(4).collect();
    if let Some(item) = scope.iter().find(|s| s.level == level) {
        let hit = classify::CATEGORIES
            .iter()
            .copied()
            .find(|(n, _, _)| *n == item.category)?;
        return Some((hit.1, hit.0, hit.2));
    }
    None
}

fn category_name(code: &str) -> String {
    if code == classify::BILL_CODE {
        return "应收票据".to_owned();
    }
    classify::CATEGORIES
        .iter()
        .find(|(_, c, _)| *c == code)
        .map(|(n, _, _)| (*n).to_owned())
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
struct DayAccount {
    code: String,
    name: String,
    unit: String,
    party_key: String,
    direction: Direction,
    balance: i64,
}

/// 日初分户真实身份与金额（按归集科目、分户、方向汇总）及导入核对依据。
/// 直接复用 data::opening_rows_and_open 的已归集日初分户（含有效归并、末级归集、方向、
/// 票据开关与科目范围），模板预填、导入核对、结果期初来源使用同一份分户口径。
fn day_open_accounts_and_expectation(
    c: &Connection,
    start: &str,
    scope: &[classify::ScopeItem],
    include_bills: bool,
) -> Result<(Vec<DayAccount>, OpeningExpectation, Vec<ControlGap>)> {
    let (aliases, _) = crate::analysis::active_aliases(c)?;
    let aliases: HashMap<_, _> = aliases.into_iter().collect();
    let (rows, open) = data::opening_rows_and_open(c, start, include_bills, scope, &aliases)?;
    // 户级原始身份：按 (归集科目, 显示单位) 汇总原始辅助身份；多末级同户合并为一个身份集合。
    let mut id_sets: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    let mut raw_names: HashMap<String, String> = HashMap::new();
    for ((raw_code, unit), keys) in &open.identities {
        let raw_name = match raw_names.get(raw_code) {
            Some(n) => n.clone(),
            None => {
                let n = data::name_of(c, raw_code)?;
                raw_names.insert(raw_code.clone(), n.clone());
                n
            }
        };
        let Some((cat_code, _, _)) = route_category(raw_code, &raw_name, scope, include_bills) else {
            continue;
        };
        let set = id_sets.entry((cat_code.to_owned(), unit.clone())).or_default();
        for k in keys.split(" | ").map(str::trim).filter(|s| !s.is_empty()) {
            set.insert(k.to_owned());
        }
    }
    let mut accounts = Vec::with_capacity(rows.len());
    let mut identities = Vec::with_capacity(rows.len());
    for r in &rows {
        let (debit, credit) = data::real_side(r);
        if debit == 0 && credit == 0 {
            continue;
        }
        let (direction, balance) = if debit > 0 {
            (Direction::Debit, debit)
        } else {
            (Direction::Credit, credit)
        };
        let party_key = id_sets
            .get(&(r.code.clone(), r.unit.clone()))
            .map(|s| s.iter().cloned().collect::<Vec<_>>().join(" | "))
            .unwrap_or_default();
        let name = category_name(&r.code);
        accounts.push(DayAccount {
            code: r.code.clone(),
            name: name.clone(),
            unit: r.unit.clone(),
            party_key: party_key.clone(),
            direction,
            balance,
        });
        identities.push(IdentityBalance {
            subject_code: r.code.clone(),
            subject_name: name,
            party_key,
            party_name: r.unit.clone(),
            direction,
            balance,
        });
    }
    // 分户合计按（归集科目、真实方向）汇总；方向控制数复用 data::opening_check_state_of
    // （净额核平按真实方向汇总；有缺口落到余额表净额方向），与保存校验、核销共用同一口径。
    let mut book_sides: BTreeMap<(String, Direction), i128> = BTreeMap::new();
    for id in &identities {
        *book_sides
            .entry((id.subject_code.clone(), id.direction))
            .or_default() += id.balance as i128;
    }
    let state = data::opening_check_state_of(c, &rows, &open, include_bills, scope)?;
    let mut control_sides: BTreeMap<(String, Direction), i128> = BTreeMap::new();
    for ((code, dir), v) in &state.controls {
        let direction = if dir == "debit" {
            Direction::Debit
        } else {
            Direction::Credit
        };
        control_sides.insert((code.clone(), direction), *v as i128);
    }
    let mut controls = Vec::with_capacity(control_sides.len());
    for ((code, direction), total) in &control_sides {
        let sealed = money::seal(*total)?;
        if sealed != 0 {
            controls.push(ControlTotal {
                subject_code: code.clone(),
                direction: *direction,
                total: sealed,
            });
        }
    }
    // 缺口不自动补齐分户，只记录：模板带出已知户、预览/导出标明缺口、分解导入须身份与控制数核平。
    let mut gap_keys: BTreeSet<(String, Direction)> = BTreeSet::new();
    gap_keys.extend(book_sides.keys().cloned());
    gap_keys.extend(control_sides.keys().cloned());
    let mut gaps = Vec::new();
    for (code, direction) in gap_keys {
        let book = book_sides.get(&(code.clone(), direction)).copied().unwrap_or(0);
        let has_control = control_sides.contains_key(&(code.clone(), direction));
        let ctrl = control_sides.get(&(code.clone(), direction)).copied().unwrap_or(0);
        if !has_control && book == 0 {
            continue;
        }
        if !has_control || book != ctrl {
            gaps.push(ControlGap {
                subject_name: category_name(&code),
                subject_code: code,
                direction,
                has_control,
                control: money::seal(ctrl)?,
                book: money::seal(book)?,
                gap: money::seal(book - ctrl)?,
            });
        }
    }
    Ok((accounts, OpeningExpectation { identities, controls }, gaps))
}

fn kind_of_allocation(source: &str) -> String {
    match source.trim() {
        "手工" | "手工指定" | "" => "手工指定".to_owned(),
        "导入" | "期初导入" => "期初导入".to_owned(),
        other => other.to_owned(),
    }
}

/// 期初账龄表来源：日初每个在账分户一行；有适用分配时带来源文件、表名、原行与分档，
/// 无分配时按默认起算记第一档（起算日 0 天口径），不丢默认来源。
/// 受控期初分解户（账面缺分户但显式身份且控制数核平）同样保留来源类别、文件、表名、原行与分档。
fn opening_sources_from_accounts(
    c: &Connection,
    accounts: &[DayAccount],
    allocations: &[Allocation],
    scope: &[classify::ScopeItem],
    include_bills: bool,
    bucket_count: usize,
    controls: &[ControlTotal],
) -> Result<Vec<OpeningSourceRow>> {
    let mut alloc_map: HashMap<(String, String, String), &Allocation> = HashMap::new();
    for al in allocations {
        let name = raw_name_text(c, &al.code)?;
        let cat = route_category(&al.code, &name, scope, include_bills)
            .map(|x| x.0.to_owned())
            .unwrap_or_else(|| al.code.clone());
        alloc_map.insert((cat, al.unit.clone(), al.direction.clone()), al);
    }
    let control_set: HashSet<(String, String)> = controls
        .iter()
        .map(|c| {
            let dir = match c.direction {
                Direction::Debit => "debit",
                Direction::Credit => "credit",
            };
            (routed_subject(&c.subject_code, ""), dir.to_owned())
        })
        .collect();
    let mut out = Vec::with_capacity(accounts.len());
    let mut seen_keys: HashSet<(String, String, String)> = HashSet::new();
    for acct in accounts {
        let dir_key = match acct.direction {
            Direction::Debit => "debit",
            Direction::Credit => "credit",
        };
        let alloc = alloc_map
            .get(&(acct.code.clone(), acct.unit.clone(), dir_key.to_owned()))
            .copied()
            .filter(|al| al.buckets.len() == bucket_count);
        let (amounts, kind, file, sheet, line) = match alloc {
            Some(al) => (
                al.buckets.clone(),
                kind_of_allocation(&al.source),
                al.file.clone(),
                al.sheet.clone(),
                al.row.max(0) as usize,
            ),
            None => {
                let mut v = vec![0i64; bucket_count];
                if let Some(first) = v.first_mut() {
                    *first = acct.balance;
                }
                (
                    v,
                    "默认起算".to_owned(),
                    String::new(),
                    String::new(),
                    0,
                )
            }
        };
        seen_keys.insert((acct.code.clone(), acct.unit.clone(), dir_key.to_owned()));
        out.push(OpeningSourceRow {
            subject_code: acct.code.clone(),
            subject_name: acct.name.clone(),
            party_name: acct.unit.clone(),
            party_key: acct.party_key.clone(),
            direction: acct.direction,
            balance: acct.balance,
            amounts,
            kind,
            file,
            sheet,
            line,
        });
    }
    // 账面没有的受控分解行：仅显式身份（客商编码）且该科目方向有余额表控制数时列为来源。
    for al in allocations {
        let name = raw_name_text(c, &al.code)?;
        let cat = route_category(&al.code, &name, scope, include_bills)
            .map(|x| x.0.to_owned())
            .unwrap_or_else(|| al.code.clone());
        let key = (cat.clone(), al.unit.clone(), al.direction.clone());
        if seen_keys.contains(&key) {
            continue;
        }
        if al.buckets.len() != bucket_count
            || al.party_key.trim().is_empty()
            || !control_set.contains(&(cat.clone(), al.direction.clone()))
        {
            continue;
        }
        let balance = money::seal(al.buckets.iter().map(|&v| v as i128).sum())?;
        let direction = if al.direction == "debit" {
            Direction::Debit
        } else {
            Direction::Credit
        };
        let nm = category_name(&cat);
        seen_keys.insert(key);
        out.push(OpeningSourceRow {
            subject_code: cat,
            subject_name: if nm.is_empty() { name } else { nm },
            party_name: al.unit.clone(),
            party_key: al.party_key.clone(),
            direction,
            balance,
            amounts: al.buckets.clone(),
            kind: kind_of_allocation(&al.source),
            file: al.file.clone(),
            sheet: al.sheet.clone(),
            line: al.row.max(0) as usize,
        });
    }
    Ok(out)
}

/// 完整期初账龄表模板（只读生成）：按当前/指定起算日与动态分档带出真实日初分户。
pub fn template_bytes(c: &Connection, a: &Value) -> Result<Vec<u8>> {
    let saved = input::settings(c)?;
    let limits = parse_limits_value(a, saved.as_ref())?;
    let buckets = Buckets::from_limits(&limits)?;
    let start = resolve_start_date(c, a, saved.as_ref(), true)?.unwrap();
    let include_bills = parse_bills_value(a, saved.as_ref())?;
    let scope = parse_scope_value(a, saved.as_ref())?;
    let (accounts, _, gaps) =
        day_open_accounts_and_expectation(c, &start.to_string(), &scope, include_bills)?;
    let mut counts: HashMap<(String, &'static str, String), usize> = HashMap::new();
    for acct in &accounts {
        *counts
            .entry((acct.code.clone(), acct.direction.as_str(), acct.unit.clone()))
            .or_default() += 1;
    }
    let duplicate_names = counts.values().any(|&n| n > 1);
    // 存在缺口时也带“客商编码”列：补充分解行必须填写显式身份才能与控制数核平导入。
    let with_party_key = a
        .get("withPartyKey")
        .and_then(Value::as_bool)
        .unwrap_or(duplicate_names || !gaps.is_empty());
    let prefill: Vec<OpeningPrefill> = accounts
        .into_iter()
        .map(|acct| OpeningPrefill {
            subject_code: acct.code,
            subject_name: acct.name,
            party_name: acct.unit,
            party_key: acct.party_key,
            direction: acct.direction,
            balance: acct.balance,
        })
        .collect();
    opening_template(&buckets, start, &prefill, with_party_key)
}

/// 期初账龄表导入预览（只读，不落库、不启动计算）：严格读取并逐户核对日初真实身份与金额，
/// 全部通过才返回 src/aging.ts 约定的预览形状；任何行级/控制数问题直接报错，绝不部分导入。
pub fn import_preview(c: &Connection, a: &Value, path: &Path) -> Result<Value> {
    let saved = input::settings(c)?;
    let limits = parse_limits_value(a, saved.as_ref())?;
    let buckets = Buckets::from_limits(&limits)?;
    let expect_start = resolve_start_date(c, a, saved.as_ref(), false)?;
    let include_bills = parse_bills_value(a, saved.as_ref())?;
    let scope = parse_scope_value(a, saved.as_ref())?;
    let import = read_opening(path, &buckets, expect_start)?;
    let start_text = import.start_date.to_string();
    let (_, expectation, _) =
        day_open_accounts_and_expectation(c, &start_text, &scope, include_bills)?;
    let matched = match_opening(&import, &expectation)?;
    if !matched.pending.is_empty() {
        let msgs: Vec<String> = matched
            .pending
            .iter()
            .map(|p| format!("第{}行：{}", p.line, p.reason))
            .collect();
        bail!("期初表存在待确认事项，须处理后重新导入：{}", msgs.join("；"));
    }
    let decomposed = matched.rows.iter().filter(|r| r.extra).count();
    let rows: Vec<Value> = matched
        .rows
        .iter()
        .map(|r| {
            let basis = if r.extra {
                format!(
                    "期初分解：显式身份 {}；依据 {}/{} 第{}行；合计 {} 与控制数核平",
                    r.party_key.trim(),
                    if r.source.file.is_empty() { "（未记文件）" } else { r.source.file.as_str() },
                    if r.source.sheet.is_empty() { "（未记表名）" } else { r.source.sheet.as_str() },
                    r.source.line,
                    money::fmt(r.balance),
                )
            } else {
                "与日初分户余额核平".to_string()
            };
            json!({
                "code": r.subject_code.clone(),
                "name": r.subject_name.clone(),
                "party": r.party_name.clone(),
                "partyKey": r.party_key.clone(),
                "dir": r.direction.as_str(),
                "balance": money::fmt(r.balance),
                "bands": r.amounts.iter().map(|v| money::fmt(*v)).collect::<Vec<_>>(),
                "source": "期初导入",
                "file": r.source.file.clone(),
                "sheet": r.source.sheet.clone(),
                "row": r.source.line as i64,
                "extra": r.extra,
                "confirmed": !r.party_key.trim().is_empty(),
                "basis": basis,
            })
        })
        .collect();
    Ok(json!({
        "file": import.file,
        "sheet": import.sheet,
        "issues": Vec::<String>::new(),
        "decomposed": decomposed,
        "rows": rows,
    }))
}

// ── 底层凭证、原科目与核销来源 ──

#[derive(Debug, Clone)]
struct JournalInfo {
    code: String,
    name: String,
    word: String,
    no: String,
    v: String,
    memo: String,
    day: String,
    dr: i64,
    cr: i64,
    party: String,
    main: String,
    dims: String,
}

fn fetch_journal_info(c: &Connection, ids: &[i64]) -> Result<HashMap<i64, JournalInfo>> {
    let mut map = HashMap::new();
    for chunk in ids.chunks(400) {
        if chunk.is_empty() {
            continue;
        }
        let list = chunk
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT id,code,coalesce(name,''),coalesce(word,''),coalesce(no,''),coalesce(v,''),
             coalesce(memo,''),coalesce(day,''),coalesce(dr,0),coalesce(cr,0),
             coalesce(party,''),coalesce(main,''),coalesce(dims,'')
             FROM entries WHERE k='J' AND id IN ({list})"
        );
        let mut stmt = c.prepare(&sql)?;
        let mut rs = stmt.query([])?;
        while let Some(r) = rs.next()? {
            let id: i64 = r.get(0)?;
            map.insert(
                id,
                JournalInfo {
                    code: classify::code_text(&r.get::<_, String>(1)?),
                    name: r.get(2)?,
                    word: r.get(3)?,
                    no: r.get(4)?,
                    v: r.get(5)?,
                    memo: r.get(6)?,
                    day: r.get(7)?,
                    dr: r.get(8)?,
                    cr: r.get(9)?,
                    party: r.get(10)?,
                    main: r.get(11)?,
                    dims: r.get(12)?,
                },
            );
        }
    }
    Ok(map)
}

fn source_ids_of(results: &[EngineResult]) -> Vec<i64> {
    let mut ids: Vec<i64> = results
        .iter()
        .flat_map(|r| r.entries.iter())
        .filter_map(|e| e.source_id.trim().parse::<i64>().ok())
        .filter(|id| *id > 0)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn continuity_text(parts: &[(i64, Vec<String>)]) -> String {
    parts
        .iter()
        .map(|(cents, path)| {
            if path.is_empty() {
                money::fmt(*cents)
            } else {
                format!("{}：{}", money::fmt(*cents), path.join("→"))
            }
        })
        .collect::<Vec<_>>()
        .join("；")
}

/// 余额批次与核销来源：每笔期末余额批次的来源、原分录、原科目、凭证、承接与期初依据。
fn voucher_detail_extra(
    c: &Connection,
    results: &[EngineResult],
    opening_sources: &[OpeningSourceRow],
    labels: &[String],
) -> Result<Option<ExtraSheet>> {
    let info = fetch_journal_info(c, &source_ids_of(results))?;
    let opening: HashMap<(String, String), &OpeningSourceRow> = opening_sources
        .iter()
        .map(|o| ((o.subject_code.clone(), o.party_name.clone()), o))
        .collect();
    let headers: Vec<String> = [
        "科目编码", "科目名称", "往来单位", "方向", "来源", "来源日期", "金额", "账龄天数",
        "档位", "原分录行号", "原科目编码", "原科目名称", "凭证字", "凭证号", "凭证唯一键", "摘要",
        "原借方发生额", "原贷方发生额", "批次", "承接起点", "承接分段", "待核实事项",
        "重分类来源", "票据与承接说明", "期初依据", "备注",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut rows = Vec::new();
    for r in results {
        let dir = if r.direction == "debit" { "借" } else { "贷" };
        let opening_basis = match opening.get(&(r.code.clone(), r.unit.clone())) {
            Some(o) if o.kind == "期初导入" => format!(
                "{}：{}/{} 第{}行",
                o.kind, o.file, o.sheet, o.line
            ),
            Some(o) => {
                if o.file.is_empty() {
                    o.kind.clone()
                } else {
                    format!("{}：{}/{} 第{}行", o.kind, o.file, o.sheet, o.line)
                }
            }
            None => String::new(),
        };
        for e in &r.entries {
            let orig = e.source_id.trim().parse::<i64>().ok().and_then(|id| info.get(&id).cloned());
            let source_date = e.source_date.as_deref().map(|s| {
                NaiveDate::parse_from_str(s, "%Y-%m-%d")
                    .map(Cell::Date)
                    .unwrap_or_else(|_| Cell::Text(s.to_owned()))
            });
            let bucket = match e.bucket {
                b if b >= 0 => labels
                    .get(b as usize)
                    .cloned()
                    .unwrap_or_else(|| format!("档位{b}")),
                _ => "负余额单列".to_owned(),
            };
            let batch = if e.batch.is_empty() {
                e.continuity_origin.clone()
            } else {
                e.batch.clone()
            };
            rows.push(vec![
                Cell::Text(r.code.clone()),
                Cell::Text(r.name.clone()),
                Cell::Text(r.unit.clone()),
                Cell::Text(dir.to_owned()),
                Cell::Text(e.source.clone()),
                source_date.unwrap_or(Cell::Text(String::new())),
                Cell::Amount(e.amount),
                aging_days_cell(&e.source, e.days, &bucket),
                Cell::Text(bucket),
                Cell::Text(e.source_id.clone()),
                Cell::Text(orig.as_ref().map(|j| j.code.clone()).unwrap_or_else(|| e.raw_code.clone())),
                Cell::Text(orig.as_ref().map(|j| j.name.clone()).unwrap_or_else(|| e.raw_name.clone())),
                Cell::Text(orig.as_ref().map(|j| j.word.clone()).unwrap_or_default()),
                Cell::Text(orig.as_ref().map(|j| j.no.clone()).unwrap_or_default()),
                Cell::Text(orig.as_ref().map(|j| j.v.clone()).unwrap_or_default()),
                Cell::Text(orig.as_ref().map(|j| j.memo.clone()).unwrap_or_default()),
                orig.as_ref().map(|j| Cell::Amount(j.dr)).unwrap_or(Cell::Text(String::new())),
                orig.as_ref().map(|j| Cell::Amount(j.cr)).unwrap_or(Cell::Text(String::new())),
                Cell::Text(batch),
                Cell::Text(e.continuity_origin.clone()),
                Cell::Text(continuity_text(&e.continuity_parts)),
                Cell::Text(e.continuity_pending.join("、")),
                Cell::Text(e.reclassified_from.clone()),
                Cell::Text(e.bill_note.clone()),
                Cell::Text(opening_basis.clone()),
                Cell::Text(entry_remark(e)),
            ]);
        }
    }
    Ok(if rows.is_empty() {
        None
    } else {
        Some(ExtraSheet {
            name: "余额批次与核销来源".into(),
            headers,
            rows,
        })
    })
}

/// 原始凭证与原始科目索引：每个被引用的原分录一行（保留前导零编码与摘要文本）。
fn voucher_index_extra(c: &Connection, results: &[EngineResult]) -> Result<Option<ExtraSheet>> {
    let ids = source_ids_of(results);
    let mut info = fetch_journal_info(c, &ids)?;
    let mut ordered: Vec<JournalInfo> = Vec::new();
    for id in ids {
        if let Some(j) = info.remove(&id) {
            ordered.push(j);
        }
    }
    ordered.sort_by(|a, b| a.day.cmp(&b.day).then(a.code.cmp(&b.code)));
    if ordered.is_empty() {
        return Ok(None);
    }
    let headers: Vec<String> = [
        "日期", "凭证字", "凭证号", "凭证唯一键", "原科目编码", "原科目名称", "摘要",
        "借方发生额", "贷方发生额", "客商列", "主客商", "原始维度",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let rows = ordered
        .into_iter()
        .map(|j| {
            vec![
                Cell::Text(j.day),
                Cell::Text(j.word),
                Cell::Text(j.no),
                Cell::Text(j.v),
                Cell::Text(j.code),
                Cell::Text(j.name),
                Cell::Text(j.memo),
                Cell::Amount(j.dr),
                Cell::Amount(j.cr),
                Cell::Text(j.party),
                Cell::Text(j.main),
                Cell::Text(j.dims),
            ]
        })
        .collect();
    Ok(Some(ExtraSheet {
        name: "原始凭证与科目".into(),
        headers,
        rows,
    }))
}

// ── 结果导出 ──

#[derive(Default)]
struct ExportDateArgs {
    start: Option<String>,
    cutoff: Option<String>,
    list: Option<Vec<String>>,
}

fn strict_export_date(v: &Value, field: &str) -> Result<String> {
    let s = v
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("{field} 必须为 YYYY-MM-DD 字符串"))?;
    input::valid_date(s).map_err(|e| anyhow::anyhow!("{field} 无效：{e}"))?;
    Ok(s.to_owned())
}

fn parse_export_date_args(a: &Value) -> Result<ExportDateArgs> {
    ensure!(
        !(a.get("cutoffDate").is_some() && a.get("cutoffDates").is_some()),
        "cutoffDate 与 cutoffDates 只能二选一，导出参数冲突"
    );
    let start = match a.get("startDate") {
        Some(v) => Some(strict_export_date(v, "startDate")?),
        None => None,
    };
    let cutoff = match a.get("cutoffDate") {
        Some(v) => Some(strict_export_date(v, "cutoffDate")?),
        None => None,
    };
    let list = match a.get("cutoffDates") {
        Some(v) => {
            let arr = v
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("cutoffDates 须为截止日数组"))?;
            ensure!(!arr.is_empty(), "cutoffDates 不能为空");
            let mut out = Vec::with_capacity(arr.len());
            for x in arr {
                out.push(strict_export_date(x, "cutoffDates")?);
            }
            Some(out)
        }
        None => None,
    };
    Ok(ExportDateArgs { start, cutoff, list })
}

/// 预检账龄导出参数中的日期字段形状与格式（不依赖当前结果）。
/// 账龄对象与顶层都可能携带日期字段，且导出时对象内字段优先；这里对每一层及
/// 合并后的结果都严格校验，防止被覆盖的非法顶层字段绕过检查。
pub(crate) fn validate_aging_export_date_args(a: &Value) -> Result<()> {
    let top = {
        let mut m = serde_json::Map::new();
        for key in ["startDate", "cutoffDate", "cutoffDates"] {
            if let Some(v) = a.get(key) {
                m.insert(key.to_string(), v.clone());
            }
        }
        Value::Object(m)
    };
    let mut merged = serde_json::Map::new();
    match a.get("aging") {
        Some(Value::Object(obj)) => {
            parse_export_date_args(&Value::Object(obj.clone()))?;
            for key in ["startDate", "cutoffDate", "cutoffDates"] {
                if let Some(v) = obj.get(key) {
                    merged.insert(key.to_string(), v.clone());
                } else if let Some(v) = a.get(key) {
                    merged.insert(key.to_string(), v.clone());
                }
            }
        }
        Some(Value::Bool(true)) => {
            for key in ["startDate", "cutoffDate", "cutoffDates"] {
                if let Some(v) = a.get(key) {
                    merged.insert(key.to_string(), v.clone());
                }
            }
        }
        _ => return Ok(()),
    };
    parse_export_date_args(&top)?;
    parse_export_date_args(&Value::Object(merged)).map(|_| ())
}

fn validate_export_request(a: &Value, start: &str, dates: &[String]) -> Result<()> {
    let args = parse_export_date_args(a)?;
    if let Some(s) = args.start {
        ensure!(
            s == start,
            "请求起算日 {s} 与结果起算日 {start} 不符，导出不重新计算"
        );
    }
    if let Some(d) = args.cutoff {
        ensure!(
            dates.iter().any(|x| x == &d),
            "结果未计算截止日 {d}，已有截止日：{}",
            dates.join("、")
        );
    }
    if let Some(req) = args.list {
        let have: Vec<&str> = dates.iter().map(String::as_str).collect();
        let got: Vec<&str> = req.iter().map(String::as_str).collect();
        ensure!(
            got == have,
            "请求截止日列表与当前结果不一致，导出不重新计算"
        );
    }
    Ok(())
}

/// 通过严校验的试算载荷：分段、结果编号与本次实际期初分配快照。
struct VerifiedTrial {
    secs: Vec<(String, StorePayload)>,
    result_id: String,
    allocations: Vec<Allocation>,
}

/// 解析并严校验 calculate 返回的完整临时试算载荷（不调用任何计算函数）。
/// 试算必须携带本次实际期初分配快照，且输入修订号与导入历史须与当前账套一致，防错配。
fn verify_trial_sections(
    c: &Connection,
    payload: &Value,
    a: &Value,
) -> Result<VerifiedTrial> {
    ensure!(payload.is_object(), "试算载荷格式无效，拒绝导出");
    ensure!(
        payload.get("trial").and_then(Value::as_bool) == Some(true),
        "试算载荷缺少 trial 标识，拒绝导出；已保存结果请使用结果编号导出"
    );
    super::check_trial_header(payload)?;
    let raw_vals: Vec<Value> = match payload
        .get("sections")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty())
    {
        Some(list) => list.clone(),
        None => vec![payload.clone()],
    };
    let top_alloc = payload
        .get("openingAllocations")
        .ok_or_else(|| anyhow::anyhow!("试算载荷缺少本次期初分配快照，请重新试算后再导出"))?;
    let allocations: Vec<Allocation> = serde_json::from_value(top_alloc.clone())
        .map_err(|e| anyhow::anyhow!("试算期初分配快照无法解析：{e}"))?;
    for raw in &raw_vals {
        let snap = raw
            .get("openingAllocations")
            .ok_or_else(|| anyhow::anyhow!("试算分段缺少本次期初分配快照，请重新试算后再导出"))?;
        ensure!(
            snap == top_alloc,
            "试算各分段期初分配快照不一致，请重新试算后再导出"
        );
    }
    let parsed: Vec<StorePayload> = raw_vals
        .iter()
        .map(|v| {
            serde_json::from_value::<StorePayload>(v.clone())
                .map_err(|e| anyhow::anyhow!("试算载荷无法解析：{e}"))
        })
        .collect::<Result<Vec<_>>>()?;
    let top_id = payload
        .get("resultId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mut secs: Vec<(String, StorePayload)> = Vec::new();
    for p in parsed {
        let h = p
            .header
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头，拒绝导出"))?;
        store::check_version(&h.version)?;
        ensure!(!h.id.trim().is_empty(), "试算结果缺少结果编号");
        input::valid_date(&h.start_date)?;
        input::valid_date(&h.cutoff_date)?;
        let date = h.cutoff_date.clone();
        ensure!(
            secs.iter().all(|(d, _)| d != &date),
            "试算载荷截止日重复：{date}"
        );
        secs.push((date, p));
    }
    ensure!(!secs.is_empty(), "试算载荷没有结果段");
    let first = secs[0]
        .1
        .header
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头，拒绝导出"))?;
    let top_id = top_id.unwrap_or_else(|| first.id.clone());
    ensure!(
        top_id == first.id,
        "试算载荷结果编号与首段结果头不一致，拒绝导出"
    );
    if let Some(list) = payload
        .get("cutoffDates")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty())
    {
        let req: Vec<&str> = list
            .iter()
            .map(|x| x.as_str())
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| anyhow::anyhow!("试算载荷截止日列表无效"))?;
        let have: Vec<&str> = secs.iter().map(|(d, _)| d.as_str()).collect();
        ensure!(req == have, "试算载荷截止日列表与分段表头不一致");
    }
    let rev = input::revision(c)?;
    let hist = super::history_of(c)?;
    for (date, p) in &secs {
        let h = p.header.as_ref().unwrap();
        ensure!(h.cutoff_date == *date, "试算分段表头截止日与键不一致");
        ensure!(
            h.start_date == first.start_date,
            "试算分段 {date} 起算日与其他分段不一致"
        );
        ensure!(
            h.limits_days == first.limits_days,
            "试算分段 {date} 分档规则与其他分段不一致"
        );
        ensure!(
            h.include_bills == first.include_bills,
            "试算分段 {date} 票据开关与其他分段不一致"
        );
        ensure!(
            serde_json::to_value(&h.scope)? == serde_json::to_value(&first.scope)?,
            "试算分段 {date} 科目范围与其他分段不一致"
        );
        ensure!(
            h.input_revision == rev,
            "试算结果 {date} 生成后账龄输入已变化（修订 {} ≠ 当前 {}），请重新试算后再导出",
            h.input_revision,
            rev
        );
        ensure!(
            h.import_history == hist,
            "试算结果 {date} 生成后原账导入历史已变化（{} ≠ 当前 {}），请重新试算后再导出",
            h.import_history,
            hist
        );
    }
    let dates: Vec<String> = secs.iter().map(|(d, _)| d.clone()).collect();
    validate_export_request(a, &first.start_date, &dates)?;
    if let Some(rid) = a
        .get("resultId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        ensure!(
            rid == top_id,
            "试算结果编号 {rid} 与本次试算结果 {top_id} 不符"
        );
    }
    Ok(VerifiedTrial {
        secs,
        result_id: top_id,
        allocations,
    })
}

/// 当前分户与控制数 → 统一校验基准（供导出侧核验分配快照与提交行）。
fn opening_check_state_for_accounts(
    accounts: &[DayAccount],
    expectation: &OpeningExpectation,
) -> Result<data::OpeningCheckState> {
    let mut state = opening_check_state_of_expectation(expectation)?;
    state.book.clear();
    for a in accounts {
        let slot = state.book.entry((a.code.clone(), a.unit.clone())).or_default();
        let target = match a.direction {
            Direction::Debit => &mut slot.0,
            Direction::Credit => &mut slot.1,
        };
        *target = i64::try_from(*target as i128 + a.balance as i128)
            .map_err(|_| anyhow::anyhow!("当前分户余额合计溢出"))?;
    }
    Ok(state)
}

/// 期初分配（试算快照或已保存分配）→ 统一校验行。
fn opening_check_lines_of_allocations(
    c: &Connection,
    allocations: &[Allocation],
    scope: &[classify::ScopeItem],
    include_bills: bool,
) -> Result<Vec<data::OpeningCheckLine>> {
    let mut out = Vec::with_capacity(allocations.len());
    for al in allocations {
        let name = data::name_of(c, &al.code)?;
        let cat = route_category(&al.code, &name, scope, include_bills)
            .map(|x| x.0.to_owned())
            .unwrap_or_else(|| al.code.clone());
        let imported = matches!(al.source.trim(), "导入" | "期初导入")
            || !al.file.trim().is_empty()
            || !al.sheet.trim().is_empty();
        out.push(data::OpeningCheckLine {
            label: format!("试算期初分配 {} {}", al.code, al.unit),
            raw_code: al.code.clone(),
            code: cat,
            unit: al.unit.clone(),
            direction: al.direction.clone(),
            buckets: al.buckets.clone(),
            party_key: al.party_key.clone(),
            imported,
            confirmed: al.confirmed,
        });
    }
    Ok(out)
}

/// 试算导出前核对本次期初分配快照确实对应本次试算条件与当前分户（防错配），
/// 与预览、保存、期初视图、重算共用 data::check_opening_lines 同一份核平校验。
/// 返回套用分解金额后的有效分户和控制数，供核对缺口。
fn validate_trial_allocations(
    c: &Connection,
    allocations: &[Allocation],
    accounts: &[DayAccount],
    expectation: &OpeningExpectation,
    scope: &[classify::ScopeItem],
    include_bills: bool,
    bucket_count: usize,
) -> Result<BTreeMap<(String, String), (i64, i64)>> {
    let state = opening_check_state_for_accounts(accounts, expectation)?;
    let lines = opening_check_lines_of_allocations(c, allocations, scope, include_bills)?;
    let check = data::check_opening_lines(&state, bucket_count, &lines, true, false)?;
    if let Some(why) = check.reasons.iter().flatten().next() {
        bail!("{why}，请重新试算后再导出");
    }
    data::opening_effective_sides(&state, &check.decomposed_amounts)
}

fn fmt_i128_tmp(v: i128) -> String {
    i64::try_from(v)
        .map(money::fmt)
        .unwrap_or_else(|_| v.to_string())
}

/// 生成完整账龄工作簿字节。已保存结果必须核对当前结果编号；临时试算只取 calculate
/// 返回的完整载荷并校验 trial 与结果编号，绝不自动试算。多截止日各出独立结果页与明细。
pub fn export_bytes(
    c: &Connection,
    a: &Value,
    trial: Option<&Value>,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<u8>> {
    if cancel() {
        bail!("用户取消导出");
    }
    let trial_flag = trial.is_some();
    let (sections, result_id, trial_alloc) = if let Some(payload) = trial {
        let verified = verify_trial_sections(c, payload, a)?;
        (verified.secs, verified.result_id, Some(verified.allocations))
    } else {
        if a.get("source").and_then(Value::as_str) == Some("trial") {
            bail!("本次请求没有临时试算结果；试算结果只在同一次试算导出中使用");
        }
        let header = store::read_header(c)?
            .ok_or_else(|| anyhow::anyhow!("当前账套尚未计算账龄，不能导出"))?;
        store::check_version(&header.version)?;
        let rid = a
            .get("resultId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("导出已保存结果须提供当前结果编号 resultId"))?;
        ensure!(
            rid == header.id,
            "结果编号 {rid} 与当前有效结果 {} 不符，请刷新后重试",
            header.id
        );
        ensure!(
            input::revision(c)? == header.input_revision,
            "账龄输入已变化，当前结果已失效，请重新计算后再导出"
        );
        ensure!(
            super::history_of(c)? == header.import_history,
            "原账导入历史已变化，当前结果已失效，请重新计算后再导出"
        );
        let dates = store::section_dates(c)?;
        ensure!(!dates.is_empty(), "当前账龄结果缺少截止日，请重新计算");
        validate_export_request(a, &header.start_date, &dates)?;
        let mut secs = Vec::with_capacity(dates.len());
        for date in &dates {
            if cancel() {
                bail!("用户取消导出");
            }
            let mut p = store::read_section(c, date)?;
            let mut h = p
                .header
                .clone()
                .ok_or_else(|| anyhow::anyhow!("结果段 {date} 缺少结果头"))?;
            // 每期必须引用该期自己的表头：截止日、行数、待核实与预览按本期段落实；
            // 预览标记取 payload_preview，待核实为空也不能覆盖阻断项。
            let p_preview = header.preview || super::payload_preview(&p) || h.preview;
            h.cutoff_date = date.clone();
            h.rows = p.results.len();
            h.pending_count = p.pending.len();
            h.preview = p_preview;
            ensure!(
                h.id == header.id,
                "结果段 {date} 编号与当前结果不符，请重新计算"
            );
            p.header = Some(h);
            secs.push((date.clone(), p));
        }
        (secs, header.id.clone(), None)
    };
    export_verified(c, a, sections, result_id, trial_flag, trial_alloc, cancel)
}

/// 直接使用真实类型试算结构导出，核验项与 JSON 试算载荷一致，不发生整包 JSON 往返。
pub(crate) fn export_calculated(
    c: &Connection,
    a: &Value,
    calc: &super::Calculated,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<u8>> {
    if cancel() {
        bail!("用户取消导出");
    }
    let (sections, result_id, allocations) = verify_calculated(c, a, calc)?;
    export_verified(
        c,
        a,
        sections,
        result_id,
        true,
        Some(allocations),
        cancel,
    )
}

fn verify_calculated(
    c: &Connection,
    a: &Value,
    calc: &super::Calculated,
) -> Result<(Vec<(String, StorePayload)>, String, Vec<Allocation>)> {
    ensure!(!calc.sections.is_empty(), "试算载荷没有结果段");
    ensure!(!calc.result_id.trim().is_empty(), "试算结果缺少结果编号");
    input::valid_date(&calc.start_date)?;
    let rev = input::revision(c)?;
    let hist = super::history_of(c)?;
    let mut secs: Vec<(String, StorePayload)> = Vec::with_capacity(calc.sections.len());
    for p in &calc.sections {
        let h = p
            .header
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("试算载荷缺少结果头，拒绝导出"))?;
        store::check_version(&h.version)?;
        ensure!(!h.id.trim().is_empty(), "试算结果缺少结果编号");
        ensure!(
            h.id == calc.result_id,
            "试算分段结果编号与本次试算不一致，拒绝导出"
        );
        input::valid_date(&h.start_date)?;
        input::valid_date(&h.cutoff_date)?;
        let date = h.cutoff_date.clone();
        ensure!(
            secs.iter().all(|(d, _)| d != &date),
            "试算载荷截止日重复：{date}"
        );
        ensure!(
            h.start_date == calc.start_date,
            "试算分段 {date} 起算日与其他分段不一致"
        );
        ensure!(
            h.limits_days == calc.limits_days,
            "试算分段 {date} 分档规则与其他分段不一致"
        );
        ensure!(
            h.include_bills == calc.include_bills,
            "试算分段 {date} 票据开关与其他分段不一致"
        );
        ensure!(
            serde_json::to_value(&h.scope)? == serde_json::to_value(&calc.scope)?,
            "试算分段 {date} 科目范围与其他分段不一致"
        );
        ensure!(
            h.input_revision == rev,
            "试算结果 {date} 生成后账龄输入已变化（修订 {} ≠ 当前 {}），请重新试算后再导出",
            h.input_revision,
            rev
        );
        ensure!(
            h.import_history == hist,
            "试算结果 {date} 生成后原账导入历史已变化（{} ≠ 当前 {}），请重新试算后再导出",
            h.import_history,
            hist
        );
        secs.push((date, p.clone()));
    }
    let dates: Vec<String> = secs.iter().map(|(d, _)| d.clone()).collect();
    ensure!(
        dates == calc.cutoff_dates,
        "试算载荷截止日列表与分段表头不一致"
    );
    validate_export_request(a, &calc.start_date, &dates)?;
    if let Some(rid) = a
        .get("resultId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        ensure!(
            rid == calc.result_id,
            "试算结果编号 {rid} 与本次试算结果 {} 不符",
            calc.result_id
        );
    }
    Ok((secs, calc.result_id.clone(), calc.allocations.clone()))
}

/// 已校验分段共用制表流程：试算与已保存结果只在此处汇合，不在导出时重算。
fn export_verified(
    c: &Connection,
    a: &Value,
    sections: Vec<(String, StorePayload)>,
    result_id: String,
    trial_flag: bool,
    trial_alloc: Option<Vec<Allocation>>,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<u8>> {
    let mut overall_preview: bool = sections.iter().any(|(_, p)| {
        super::payload_preview(p) || p.header.as_ref().is_some_and(|h| h.preview)
    });
    ensure!(!sections.is_empty(), "没有可导出的结果");
    if cancel() {
        bail!("用户取消导出");
    }
    let first_header = sections[0]
        .1
        .header
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("结果缺少结果头"))?
        .clone();
    let buckets = Buckets::from_limits(&first_header.limits_days)?;
    let labels = buckets.labels();
    let n = labels.len();
    let start_date = NaiveDate::parse_from_str(&first_header.start_date, "%Y-%m-%d")
        .with_context(|| format!("起算日无法识别：{}", first_header.start_date))?;
    // 期初来源：试算取本次载荷快照；正式结果只在当前保存规则与结果条件一致时套用核平分配。
    let (allocations, alloc_notes) = match trial_alloc {
        Some(snapshot) => (snapshot, Vec::new()),
        None => {
            let saved = input::settings(c)?;
            let same = saved.as_ref().is_some_and(|s| {
                s.start_date == first_header.start_date
                    && s.limits_days == first_header.limits_days
                    && s.include_bills == first_header.include_bills
                    && serde_json::to_value(&s.subject_scope).ok()
                        == serde_json::to_value(&first_header.scope).ok()
            });
            if same {
                input::allocation_check(c)?
            } else {
                (Vec::new(), Vec::new())
            }
        }
    };
    let (accounts, expectation, gaps) = day_open_accounts_and_expectation(
        c,
        &first_header.start_date,
        &first_header.scope,
        first_header.include_bills,
    )?;
    // 期初分配（试算快照或已保存分配）统一核对；期初缺口只有在被已接受分解核平后才不阻断。
    let effective = validate_trial_allocations(
        c,
        &allocations,
        &accounts,
        &expectation,
        &first_header.scope,
        first_header.include_bills,
        n,
    )?;
    let gap_resolved = |g: &ControlGap| -> bool {
        if !g.has_control {
            return false;
        }
        let dir = match g.direction {
            Direction::Debit => "debit",
            Direction::Credit => "credit",
        };
        effective
            .get(&(g.subject_code.clone(), dir.to_owned()))
            .is_some_and(|&(b, c)| b == c && c == g.control)
    };
    if gaps.iter().any(|g| !gap_resolved(g)) {
        // 仍有真实缺口（控制数与分户合计不平）可导出说明，但只能是预览稿，不自动补齐分户。
        overall_preview = true;
    }
    let opening_sources = opening_sources_from_accounts(
        c,
        &accounts,
        &allocations,
        &first_header.scope,
        first_header.include_bills,
        n,
        &expectation.controls,
    )?;
    let rows_per_sheet = a
        .get("rowsPerSheet")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(0);
    let mut kits: Vec<AgingWorkbook> = Vec::new();
    for (date, p) in &sections {
        if cancel() {
            bail!("用户取消导出");
        }
        let mut h = p
            .header
            .clone()
            .ok_or_else(|| anyhow::anyhow!("结果段 {date} 缺少结果头"))?;
        h.cutoff_date = date.clone();
        let sec_meta = meta_from_header(&h, trial_flag)?;
        let mut kit = workbook_from_payload(
            p,
            &sec_meta,
            &buckets,
            opening_sources.clone(),
            rows_per_sheet,
        )?;
        for e in &kit.evidence {
            ensure!(
                !e.bucket.is_empty(),
                "证据行科目 {} 单位 {} 缺少档位文本",
                e.subject_code,
                e.party_name
            );
        }
        for o in &kit.opening_sources {
            ensure!(
                o.amounts.len() == n,
                "期初来源行科目 {} 分档数 {} 与当前 {} 档不符",
                o.subject_code,
                o.amounts.len(),
                n
            );
        }
        if let Some(ex) = voucher_detail_extra(c, &p.results, &opening_sources, &labels)? {
            kit.extras.push(ex);
        }
        if let Some(ex) = voucher_index_extra(c, &p.results)? {
            kit.extras.push(ex);
        }
        kits.push(kit);
    }
    // 原账勾稽差异门禁（多截止日转明细表后 build_workbook 不再检查，这里统一先判）。
    let mut has_diff = false;
    for kit in &kits {
        for ck in &kit.checks {
            if check_calc(ck) != ck.engine_closing as i128 {
                has_diff = true;
            }
        }
    }
    ensure!(
        !has_diff || overall_preview,
        "原账勾稽存在未解决差异，完整结果须核对平后导出；如需先行交付请以预览稿导出"
    );
    let mut all_notes: Vec<String> = Vec::new();
    for g in &gaps {
        let resolved = gap_resolved(g);
        let note = if g.has_control && resolved {
            format!(
                "期初缺口：科目 {}（{}）方向 {} 分户合计 {} 与余额表控制数 {} 不一致（分户合计-控制数 {}），已由用户确认的显式身份期初分解核平，不自动补齐分户",
                g.subject_code,
                g.subject_name,
                g.direction.as_str(),
                money::fmt(g.book),
                money::fmt(g.control),
                money::fmt(g.gap)
            )
        } else if g.has_control {
            format!(
                "期初缺口：科目 {}（{}）方向 {} 分户合计 {} 与余额表控制数 {} 不一致（分户合计-控制数 {}），未自动补齐分户；补充分户须显式身份并与控制数全部核平，本份按预览稿导出",
                g.subject_code,
                g.subject_name,
                g.direction.as_str(),
                money::fmt(g.book),
                money::fmt(g.control),
                money::fmt(g.gap)
            )
        } else {
            format!(
                "期初缺口：科目 {}（{}）方向 {} 分户合计 {} 缺少余额表控制数，不得用导入表补充分户掩盖缺口，本份按预览稿导出",
                g.subject_code,
                g.subject_name,
                g.direction.as_str(),
                money::fmt(g.book)
            )
        };
        if !all_notes.contains(&note) {
            all_notes.push(note);
        }
    }
    for kit in &kits {
        for note in &kit.meta.notes {
            if !all_notes.contains(note) {
                all_notes.push(note.clone());
            }
        }
    }
    let mut overall_meta = meta_from_header(&first_header, trial_flag)?;
    overall_meta.preview = overall_preview;
    overall_meta.result_id = result_id;
    overall_meta.notes = all_notes;
    overall_meta.start_date = start_date;
    // 参数说明“截止日”对应首张结果页“账龄计算结果”的截止日（ExportMeta 注释：主截止日即第一张）；
    // 其余截止日各自的表名与对应关系在多截止日说明中逐期列明。
    let first_date = sections
        .first()
        .map(|(d, _)| d.as_str())
        .unwrap_or(&first_header.cutoff_date);
    overall_meta.cutoff_date = NaiveDate::parse_from_str(first_date, "%Y-%m-%d")
        .with_context(|| format!("截止日无法识别：{first_date}"))?;
    for note in &alloc_notes {
        if !overall_meta.notes.contains(note) {
            overall_meta.notes.push(note.clone());
        }
    }
    let multi = kits.len() > 1;
    if multi {
        let mut pages_map: Vec<String> = Vec::new();
        for (i, (d, _)) in sections.iter().enumerate() {
            let name = if i == 0 {
                "账龄计算结果".to_string()
            } else {
                format!("账龄计算结果({d})")
            };
            pages_map.push(format!("{name}对应截止日 {d}"));
        }
        let note = format!(
            "多截止日：每个截止日单独一张结果表（{}；明细页名称后附截止日）",
            pages_map.join("；")
        );
        if !overall_meta.notes.contains(&note) {
            overall_meta.notes.push(note);
        }
    }
    let combined = if multi {
        let mut extras: Vec<ExtraSheet> = Vec::new();
        let mut cutoffs: Vec<CutoffReport> = Vec::new();
        for (kit, (date, _)) in kits.iter().zip(&sections) {
            cutoffs.extend(kit.cutoffs.clone());
            if !kit.evidence.is_empty() {
                extras.push(ExtraSheet {
                    name: format!("期末余额构成及账龄依据({date})"),
                    headers: evidence_headers(),
                    rows: evidence_cells(&kit.evidence),
                });
            }
            if !kit.checks.is_empty() {
                extras.push(ExtraSheet {
                    name: format!("原账勾稽({date})"),
                    headers: check_headers(),
                    rows: check_cells(&kit.checks),
                });
            }
            for ex in &kit.extras {
                extras.push(ExtraSheet {
                    name: format!("{}({date})", ex.name),
                    headers: ex.headers.clone(),
                    rows: ex.rows.clone(),
                });
            }
        }
        let mut first = kits.remove(0);
        first.meta = overall_meta;
        first.buckets = buckets.clone();
        first.cutoffs = cutoffs;
        first.evidence.clear();
        first.checks.clear();
        first.opening_sources = opening_sources;
        first.extras = extras;
        first.rows_per_sheet = rows_per_sheet;
        first
    } else {
        let mut first = kits.remove(0);
        first.meta = overall_meta;
        first.buckets = buckets.clone();
        first.opening_sources = opening_sources;
        first.rows_per_sheet = rows_per_sheet;
        first
    };
    build_workbook(&combined, |_done| {
        if cancel() {
            bail!("用户取消导出");
        }
        Ok(())
    })
}

// ────────────────────── 生成端回读核验 ──────────────────────
// 规格 4.5：验证文件可打开、表头和记录完整、工作簿 XML 所引用的命名空间均已声明、
// 跨表合计一致。生成端在返回字节前完成这些核验；落盘后的文件可读取性可由保存方
// 调用 `verify_workbook_bytes` 复核（外部入口统一在后续阶段接入）。

fn zip_u16(b: &[u8], off: usize) -> Result<u16> {
    ensure!(off + 2 <= b.len(), "工作簿压缩目录损坏");
    Ok(u16::from_le_bytes([b[off], b[off + 1]]))
}

fn zip_u32(b: &[u8], off: usize) -> Result<u32> {
    ensure!(off + 4 <= b.len(), "工作簿压缩目录损坏");
    Ok(u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]))
}

/// 逐项读取 xlsx 压缩包内的 XML 与关系文件（仅用已有 flate2，不新增依赖）。
/// 一次只解压一项并立即校验，不把全部工作表同时解压占用内存。
fn scan_xml_entries(
    bytes: &[u8],
    mut handle: impl FnMut(&str, &[u8]) -> Result<()>,
) -> Result<usize> {
    ensure!(bytes.len() >= 22, "工作簿文件过短，无法回读验证");
    let min = bytes.len().saturating_sub(22 + 65535);
    let mut eocd = None;
    let mut i = bytes.len() - 22;
    loop {
        if &bytes[i..i + 4] == b"PK\x05\x06" {
            eocd = Some(i);
            break;
        }
        if i == min {
            break;
        }
        i -= 1;
    }
    let e = eocd.ok_or_else(|| anyhow::anyhow!("工作簿不是有效的 xlsx 压缩包"))?;
    let total = zip_u16(bytes, e + 10)? as usize;
    let cd_off = zip_u32(bytes, e + 16)? as usize;
    let mut seen = 0usize;
    let mut pos = cd_off;
    for _ in 0..total {
        ensure!(
            pos + 46 <= bytes.len() && &bytes[pos..pos + 4] == b"PK\x01\x02",
            "工作簿压缩包中央目录损坏"
        );
        let method = zip_u16(bytes, pos + 10)?;
        let csize = zip_u32(bytes, pos + 20)? as usize;
        let name_len = zip_u16(bytes, pos + 28)? as usize;
        let extra_len = zip_u16(bytes, pos + 30)? as usize;
        let comment_len = zip_u16(bytes, pos + 32)? as usize;
        let local_off = zip_u32(bytes, pos + 42)? as usize;
        ensure!(pos + 46 + name_len <= bytes.len(), "工作簿压缩目录项损坏");
        let name = String::from_utf8_lossy(&bytes[pos + 46..pos + 46 + name_len]).replace('\\', "/");
        pos += 46 + name_len + extra_len + comment_len;
        if !(name.ends_with(".xml") || name.ends_with(".rels")) {
            continue;
        }
        ensure!(
            local_off + 30 <= bytes.len() && &bytes[local_off..local_off + 4] == b"PK\x03\x04",
            "工作簿压缩包本地文件头损坏：{name}"
        );
        let lname = zip_u16(bytes, local_off + 26)? as usize;
        let lextra = zip_u16(bytes, local_off + 28)? as usize;
        let data_start = local_off + 30 + lname + lextra;
        ensure!(data_start + csize <= bytes.len(), "工作簿压缩数据被截断：{name}");
        let raw = &bytes[data_start..data_start + csize];
        let decoded;
        let data: &[u8] = match method {
            0 => raw,
            8 => {
                let mut d = flate2::read::DeflateDecoder::new(raw);
                let mut buf = Vec::with_capacity(csize.saturating_mul(4));
                d.read_to_end(&mut buf)
                    .with_context(|| format!("工作簿 {name} 解压失败"))?;
                decoded = buf;
                &decoded
            }
            other => bail!("工作簿 {name} 使用了不支持的压缩方式 {other}"),
        };
        handle(&name, data)?;
        seen += 1;
    }
    Ok(seen)
}

/// 校验一个起始标签及其属性引用的命名空间前缀都已声明（含 mc:Ignorable 列出的前缀）。
fn check_xml_start(
    file: &str,
    e: &quick_xml::events::BytesStart<'_>,
    parent: &BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    let mut declared = parent.clone();
    for a in e.attributes() {
        let a = a.with_context(|| format!("工作簿 {file} 属性无法解析"))?;
        let key = a.key.as_ref().to_string();
        if let Some(prefix) = key.strip_prefix("xmlns:") {
            declared.insert(prefix.to_owned());
        }
    }
    let qname = e.name().as_ref().to_string();
    if let Some((prefix, _)) = qname.split_once(':') {
        ensure!(
            prefix == "xml" || declared.contains(prefix),
            "工作簿 {file} 元素 <{qname}> 使用的命名空间前缀 {prefix} 未声明"
        );
    }
    for a in e.attributes() {
        let a = a.with_context(|| format!("工作簿 {file} 属性无法解析"))?;
        let key = a.key.as_ref().to_string();
        if key == "xmlns" || key.starts_with("xmlns:") {
            continue;
        }
        if let Some((prefix, _)) = key.split_once(':') {
            ensure!(
                prefix == "xml" || declared.contains(prefix),
                "工作簿 {file} 属性 {key} 使用的命名空间前缀 {prefix} 未声明"
            );
        }
        if key == "mc:Ignorable" || key.ends_with(":Ignorable") {
            let val = a.value.to_string();
            for p in val.split_whitespace() {
                ensure!(
                    declared.contains(p),
                    "工作簿 {file} 的 {key} 引用了未声明的前缀 {p}"
                );
            }
        }
    }
    Ok(declared)
}

fn check_xml_namespaces(file: &str, text: &str) -> Result<()> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text);
    let mut stack: Vec<BTreeSet<String>> = vec![BTreeSet::new()];
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let decl = check_xml_start(file, &e, stack.last().context("XML 栈异常")?)?;
                stack.push(decl);
            }
            Ok(Event::Empty(e)) => {
                check_xml_start(file, &e, stack.last().context("XML 栈异常")?)?;
            }
            Ok(Event::End(_)) => {
                if stack.len() > 1 {
                    stack.pop();
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => bail!("工作簿 {file} XML 无法解析：{e}"),
        }
    }
    Ok(())
}

/// 生成端回读核验（可供保存后对落盘文件调用）：压缩包可解、全部 XML 命名空间已声明、
/// 工作簿可被读取器打开且包含结果页与参数说明表头。
pub fn verify_workbook_bytes(bytes: &[u8]) -> Result<()> {
    let mut has_workbook = false;
    let seen = scan_xml_entries(bytes, |name, data| {
        if name == "xl/workbook.xml" {
            has_workbook = true;
        }
        let text = std::str::from_utf8(data)
            .with_context(|| format!("工作簿 {name} 不是有效 UTF-8"))?;
        check_xml_namespaces(name, text)
    })?;
    ensure!(seen > 0, "工作簿缺少 XML 内容");
    ensure!(has_workbook, "工作簿缺少 xl/workbook.xml");
    let mut wb = open_workbook_auto_from_rs(io::Cursor::new(bytes))
        .map_err(|e| anyhow::anyhow!("工作簿回读失败：{e}"))?;
    let names = wb.sheet_names();
    ensure!(names.iter().any(|n| n == "账龄计算结果"), "工作簿回读缺少结果页");
    ensure!(names.iter().any(|n| n == "参数说明"), "工作簿回读缺少参数说明页");
    let q = wb
        .worksheet_range("参数说明")
        .map_err(|e| anyhow::anyhow!("参数说明页无法读取：{e}"))?;
    ensure!(q.rows().next().is_some(), "参数说明页缺少表头");
    Ok(())
}

fn readback_texts(range: &calamine::Range<Data>) -> Vec<Vec<String>> {
    range
        .rows()
        .map(|r| r.iter().map(cell_text).collect::<Vec<String>>())
        .collect()
}

/// 单元格回读比对：金额按数值解析（容许显示尾零差异），普通整数按整数解析，
/// 文本与日期按规范字符串比对；任何金额/内容写错都在此被拒绝。
fn cell_text_matches(cell: &Cell, actual: &str) -> bool {
    let t = actual.trim();
    match cell {
        Cell::Text(s) => t == s.trim(),
        Cell::Amount(v) => money::parse(t).map(|x| x == *v).unwrap_or(false),
        Cell::Number(v) => t
            .replace(',', "")
            .parse::<i64>()
            .map(|x| x == *v)
            .unwrap_or(false),
        Cell::Date(d) => t == d.to_string(),
    }
}

/// 逐页回读一张分页表并与生成端同一份页模型（headers + rows + tail）逐格核对：
/// 页名清单、表头、范围行、每页数据行、每个单元格、本页合计行、末页总计行都核对。
/// fetch 每次只读取一页，页用完即释放，不复制整本工作簿。
fn verify_paged_table(
    pages: &[String],
    headers: &[String],
    model: &[Vec<Cell>],
    tail: &[Vec<Cell>],
    per: usize,
    label: &str,
    mut fetch: impl FnMut(&str) -> Result<Vec<Vec<String>>>,
) -> Result<()> {
    let per = per.max(1);
    let total = model.len();
    let want_pages = if total == 0 { 1 } else { total.div_ceil(per) };
    ensure!(
        pages.len() == want_pages,
        "{label} 分页清单页数 {} 与应为 {} 不一致",
        pages.len(),
        want_pages
    );
    for (p, name) in pages.iter().enumerate() {
        let a = p * per;
        let b = total.min(a + per);
        let rows = fetch(name)?;
        ensure!(!rows.is_empty(), "{label}页 {name} 缺少表头");
        let mut head = rows[0].clone();
        while head.last().is_some_and(|s| s.is_empty()) {
            head.pop();
        }
        let mut want_head = headers.to_vec();
        while want_head.last().is_some_and(|s| s.is_empty()) {
            want_head.pop();
        }
        ensure!(
            head == want_head,
            "{label}页 {name} 表头不一致：读到 {head:?}，应为 {want_head:?}"
        );
        let ridx = rows
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, r)| r.first().is_some_and(|s| s.starts_with("本页")))
            .map(|(i, _)| i)
            .ok_or_else(|| anyhow::anyhow!("{label}页 {name} 缺少本页范围行"))?;
        let want_range = if b > a {
            format!("本页第{}–{}行，共{}行", a + 1, b, total)
        } else {
            format!("本页无数据行，共{}行", total)
        };
        ensure!(
            rows[ridx].first().map(String::as_str) == Some(want_range.as_str()),
            "{label}页 {name} 范围行不一致：读到 {:?}，应为 {want_range:?}",
            rows[ridx].first()
        );
        ensure!(
            ridx - 1 == b - a,
            "{label}页 {name} 数据行数 {} 与该页清单 {} 不一致",
            ridx - 1,
            b - a
        );
        for (k, row) in rows[1..ridx].iter().enumerate() {
            let exp = &model[a + k];
            for j in 0..headers.len() {
                let act = row.get(j).map(String::as_str).unwrap_or("");
                let ok = match exp.get(j) {
                    Some(cell) => cell_text_matches(cell, act),
                    None => act.trim().is_empty(),
                };
                ensure!(
                    ok,
                    "{label}页 {name} 第{}行第{}列回读内容或金额不一致：表内 {act:?}，应为 {:?}",
                    a + k + 1,
                    j + 1,
                    exp.get(j)
                );
            }
        }
        let tr = ridx + 1;
        ensure!(rows.get(tr).is_some(), "{label}页 {name} 缺少本页合计行");
        let expect_totals = page_total_rows(headers, &model[a..b], label, a, b)?;
        ensure!(
            rows.len() >= tr + expect_totals.len(),
            "{label}页 {name} 本页合计行数不足：应有 {} 行",
            expect_totals.len()
        );
        for (ti, expect_tot) in expect_totals.iter().enumerate() {
            let rr = tr + ti;
            for (j, want_cell) in expect_tot.iter().enumerate() {
                let act = rows[rr].get(j).map(String::as_str).unwrap_or("");
                ensure!(
                    cell_text_matches(want_cell, act),
                    "{label}页 {name} 本页合计第{}行第{}列不一致：表内 {act:?}，应为 {want_cell:?}",
                    ti + 1,
                    j + 1
                );
            }
        }
        let tail_start = tr + expect_totals.len();
        if p + 1 == pages.len() && !tail.is_empty() {
            ensure!(
                rows.len() == tail_start + tail.len(),
                "{label}页 {name} 总计行数 {} 与应为 {} 不一致",
                rows.len().saturating_sub(tail_start),
                tail.len()
            );
            for (i, trow) in tail.iter().enumerate() {
                let act_row = &rows[tail_start + i];
                for j in 0..headers.len() {
                    let act = act_row.get(j).map(String::as_str).unwrap_or("");
                    let exp = &trow[j];
                    ensure!(
                        cell_text_matches(exp, act),
                        "{label}页 {name} 总计行第{}第{}列不一致：表内 {act:?}，应为 {exp:?}",
                        i + 1,
                        j + 1
                    );
                }
            }
        } else {
            ensure!(
                rows.len() == tail_start,
                "{label}页 {name} 本页合计行后存在多余行"
            );
        }
    }
    Ok(())
}

/// 回读核验字节并与输入工作簿逐项比对：表头完整、全部续页记录行数一致、
/// 逐格金额/内容与生成端页模型一致、各页合计与页内明细/输入一致、跨表合计一致
/// （证据金额合计＝结果页期末合计；多截止日按各期带日期的证据页核对），参数说明与导出标记一致。
fn verify_workbook_readback(bytes: &[u8], book: &AgingWorkbook) -> Result<()> {
    verify_workbook_bytes(bytes)?;
    let mut wb = open_workbook_auto_from_rs(io::Cursor::new(bytes))
        .map_err(|e| anyhow::anyhow!("工作簿回读失败：{e}"))?;
    let labels = book.buckets.labels();
    let n = labels.len();
    let per = if book.rows_per_sheet == 0 {
        PAGE_DEFAULT
    } else {
        book.rows_per_sheet
    };
    let mut want_head: Vec<String> = RESULT_BASE.iter().map(|s| s.to_string()).collect();
    want_head.extend(labels.iter().cloned());
    want_head.push(NEGATIVE_HEADER.to_string());
    want_head.extend(RESULT_TAIL.iter().map(|s| s.to_string()));
    // 按写入顺序用同一 plan_pages 规划全部页名，回读不再自行猜测命名或只看首页。
    let mut used: HashSet<String> = HashSet::new();
    let mut result_plans: Vec<(String, Vec<String>, Vec<Vec<Cell>>, Vec<Vec<Cell>>)> = Vec::new();
    for (ci, cut) in book.cutoffs.iter().enumerate() {
        let base = if ci == 0 {
            "账龄计算结果".to_string()
        } else {
            format!("账龄计算结果({})", cut.cutoff)
        };
        let pages = plan_pages(&mut used, &base, cut.rows.len(), per);
        let (rows, tail) = result_page_cells(cut, n)?;
        result_plans.push((base, pages, rows, tail));
    }
    for (base, pages, rows, tail) in &result_plans {
        verify_paged_table(pages, &want_head, rows, tail, per, base, |name| {
            let range = wb
                .worksheet_range(name)
                .map_err(|e| anyhow::anyhow!("{base}页 {name} 无法读取：{e}"))?;
            Ok(readback_texts(&range))
        })?;
    }
    if !book.evidence.is_empty() {
        let headers = evidence_headers();
        let rows = evidence_cells(&book.evidence);
        let pages = plan_pages(&mut used, "期末余额构成及账龄依据", rows.len(), per);
        verify_paged_table(
            &pages,
            &headers,
            &rows,
            &[],
            per,
            "期末余额构成及账龄依据",
            |name| {
                let range = wb
                    .worksheet_range(name)
                    .map_err(|e| anyhow::anyhow!("证据页 {name} 无法读取：{e}"))?;
                Ok(readback_texts(&range))
            },
        )?;
    }
    if !book.checks.is_empty() {
        let headers = check_headers();
        let rows = check_cells(&book.checks);
        let pages = plan_pages(&mut used, "原账勾稽", rows.len(), per);
        verify_paged_table(&pages, &headers, &rows, &[], per, "原账勾稽", |name| {
            let range = wb
                .worksheet_range(name)
                .map_err(|e| anyhow::anyhow!("原账勾稽页 {name} 无法读取：{e}"))?;
            Ok(readback_texts(&range))
        })?;
    }
    if !book.opening_sources.is_empty() {
        let headers = opening_source_headers(&labels);
        let rows = opening_source_cells(&book.opening_sources);
        let pages = plan_pages(&mut used, "期初账龄表来源", rows.len(), per);
        verify_paged_table(
            &pages,
            &headers,
            &rows,
            &[],
            per,
            "期初账龄表来源",
            |name| {
                let range = wb
                    .worksheet_range(name)
                    .map_err(|e| anyhow::anyhow!("期初来源页 {name} 无法读取：{e}"))?;
                Ok(readback_texts(&range))
            },
        )?;
    }
    for ex in &book.extras {
        if ex.rows.is_empty() {
            continue;
        }
        let base = safe_name(&ex.name);
        let pages = plan_pages(&mut used, &base, ex.rows.len(), per);
        verify_paged_table(
            &pages,
            &ex.headers,
            &ex.rows,
            &[],
            per,
            &base,
            |name| {
                let range = wb
                    .worksheet_range(name)
                    .map_err(|e| anyhow::anyhow!("专项明细页 {name} 无法读取：{e}"))?;
                Ok(readback_texts(&range))
            },
        )?;
    }
    // 跨表合计一致：证据金额合计必须等于结果页期末余额合计（单期取证据页，多期按截止日取对应证据专项表）。
    for cut in &book.cutoffs {
        let closing_sum: i128 = cut.rows.iter().map(|r| r.closing as i128).sum();
        let ev_sum: Option<i128> = if book.cutoffs.len() == 1 && !book.evidence.is_empty() {
            Some(book.evidence.iter().map(|e| e.amount as i128).sum())
        } else {
            let name = format!("期末余额构成及账龄依据({})", cut.cutoff);
            book.extras
                .iter()
                .find(|ex| ex.name == name && !ex.rows.is_empty())
                .map(|ex| {
                    ex.rows
                        .iter()
                        .map(|row| match row.get(5) {
                            Some(Cell::Amount(v)) => *v as i128,
                            _ => 0,
                        })
                        .sum()
                })
        };
        if let Some(es) = ev_sum {
            ensure!(
                es == closing_sum,
                "跨表合计不一致：截止日 {} 账龄依据金额合计 {} 与结果页期末合计 {} 不一致",
                cut.cutoff,
                fmt_i128_tmp(es),
                fmt_i128_tmp(closing_sum)
            );
        }
    }
    let q = readback_texts(
        &wb.worksheet_range("参数说明")
            .map_err(|e| anyhow::anyhow!("参数说明页无法读取：{e}"))?,
    );
    let kv: BTreeMap<String, String> = q
        .into_iter()
        .filter(|r| r.len() >= 2 && !r[0].is_empty())
        .map(|r| (r[0].clone(), r[1].clone()))
        .collect();
    let m = &book.meta;
    ensure!(
        kv.get("结果编号").map(String::as_str) == Some(m.result_id.as_str()),
        "参数说明结果编号与导出数据不一致"
    );
    ensure!(
        kv.get("起算日").map(String::as_str) == Some(m.start_date.to_string().as_str()),
        "参数说明起算日与导出数据不一致"
    );
    ensure!(
        kv.get("截止日").map(String::as_str) == Some(m.cutoff_date.to_string().as_str()),
        "参数说明截止日与导出数据不一致"
    );
    ensure!(kv.get("导出范围").is_some_and(|s| s.contains("全部截止日")), "参数说明缺少导出范围");
    let nature = kv.get("导出性质").map(String::as_str).unwrap_or("");
    ensure!(
        nature.contains("临时试算") == m.trial && nature.contains("预览稿") == m.preview,
        "参数说明导出性质与试算/预览标记不一致：{nature}"
    );
    Ok(())
}

// ────────────────────────────── 测试 ──────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn 工作包四_原账附表保留断档缺值滚算和原码() {
        let sheets = reconcile_extra_sheets(&serde_json::json!({
            "subjectCutoff":[{"raw":"224101","code":"2241","basis":"滚算","top":false}],
            "partyCutoff":[{"raw":"224101","code":"2241","unit":"无辅助"}],
            "yearBridges":[{"raw":"224101","year":2026,"previous":"1.0000","opening":null,"gap":null,"status":"缺行","blocking":true}],
            "yearObservations":[{"raw":"1122","year":2025,"opening":"0.0000","blocking":false}],
            "startDetails":["起算依据"],"cutoffDetails":["截止依据"],"blockers":["缺少分户"]
        })).unwrap();
        let get = |name: &str| sheets.iter().find(|s| s.name == name).unwrap();
        let controls = get("原账科目核对");
        assert!(controls.rows[0].iter().any(|x| matches!(x, Cell::Text(t) if t=="滚算")));
        assert!(get("原账分户缺口").headers.iter().any(|x| x=="原科目编码"));
        let years = get("跨年分户核对");
        assert_eq!(years.rows.len(),2);
        assert!(matches!(&years.rows[0][4], Cell::Text(t) if t.is_empty()));
        assert!(matches!(years.rows[1][4], Cell::Amount(0)));
        assert_eq!(get("原账核对说明").rows.len(),3);
    }

    #[test]
    fn 工作包四_对抵后无余额仍保留原账科目名且不把缺数当零() {
        let mut p = StorePayload::default();
        p.reconcile = serde_json::json!({"accounts":[{"code":"2204","name":"预收账款","unit":"甲","dir":"贷",
            "opening":"1.0000","debit":"1.0000","credit":"0.0000","closing":"0.0000"}]});
        let checks = checks_from_reconcile(&p, &[]).unwrap().unwrap();
        assert_eq!(checks[0].subject_name, "预收账款");
        p.reconcile["accounts"][0]["closing"] = Value::Null;
        assert!(checks_from_reconcile(&p, &[]).is_err());
    }

    #[test]
    fn 工作包四_多级核对不重复加总() {
        let heads = vec!["原科目编码".into(),"控制数".into()];
        let rows = vec![vec![Cell::Text("1122".into()),Cell::Amount(10000)],
                        vec![Cell::Text("112201".into()),Cell::Amount(10000)]];
        let total = page_total_cells(&heads,&rows,"原账科目核对(2026-12-31)",0,2).unwrap();
        assert!(matches!(&total[1], Cell::Text(t) if t.is_empty()));
    }

    const D2025: &str = "2025-01-01";
    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    // ── 测试辅助：用 rust_xlsxwriter 造一张期初账龄表 ──
    struct SheetMaker {
        wb: Workbook,
    }
    impl SheetMaker {
        fn new(name: &str, headers: &[&str]) -> Self {
            let mut wb = Workbook::new();
            let ws = wb.add_worksheet();
            ws.set_name(name).unwrap();
            let head = Format::new().set_bold();
            ws.write_row_with_format(0, 0, headers.iter().copied(), &head).unwrap();
            Self { wb }
        }
        fn ws(&mut self) -> &mut Worksheet {
            self.wb.worksheets_mut().last_mut().unwrap()
        }
        fn text(&mut self, r: u32, c: u16, v: &str) {
            self.ws().write_string(r, c, v).unwrap();
        }
        fn num(&mut self, r: u32, c: u16, v: f64) {
            self.ws().write_number(r, c, v).unwrap();
        }
        fn save(mut self, dir: &str, name: &str) -> std::path::PathBuf {
            let p = std::env::temp_dir().join(format!("{dir}_{name}.xlsx"));
            self.wb.save(&p).unwrap();
            p
        }
    }

    fn six() -> Buckets {
        // 显式六档，不依赖核心分工当前默认值（默认可能随规则调整而变化）
        Buckets::from_limits(&[365, 730, 1095, 1460, 1825]).unwrap()
    }

    fn base_headers(labels: &[String]) -> Vec<String> {
        let mut h: Vec<String> = ["起算日", "科目编码", "科目名称", "往来单位", "方向", "期初余额"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        h.extend(labels.iter().cloned());
        h
    }

    // 1. 模板生成：表头随分档规则、预填分户、起算日、编码文本保留前导零
    #[test]
    fn aging_template_generation() {
        let b = six();
        let bytes = opening_template(
            &b,
            d(D2025),
            &[
                OpeningPrefill {
                    subject_code: "0112".into(),
                    subject_name: "应收账款".into(),
                    party_name: "江城建设集团有限公司".into(),
                    party_key: "".into(),
                    direction: Direction::Debit,
                    balance: 43260000, // 4326.0000
                },
                OpeningPrefill {
                    subject_code: "2203".into(),
                    subject_name: "预收账款".into(),
                    party_name: "华东机电".into(),
                    party_key: "C001".into(),
                    direction: Direction::Credit,
                    balance: 10000,
                },
            ],
            false,
        )
        .unwrap();
        let p = std::env::temp_dir().join("aging_tpl_test.xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut book = open_workbook_auto(&p).unwrap();
        let names = book.sheet_names();
        assert_eq!(names.len(), 1, "模板只允许一张工作表");
        assert_eq!(names[0], "期初账龄表");
        let data = book.worksheet_range(&names[0]).unwrap();
        let header: Vec<String> = data
            .rows()
            .next()
            .unwrap()
            .iter()
            .map(|v| v.get_string().unwrap_or("").trim().to_string())
            .collect();
        let labels = b.labels();
        let want = base_headers(&labels);
        assert_eq!(header, want, "模板表头须由分档规则生成：{want:?}");
        // 预填行：起算日、科目、单位、方向、余额已带出，档位留空
        let row1: Vec<String> = data.rows().nth(1).unwrap().iter().map(|v| v.to_string()).collect();
        assert_eq!(row1[0], D2025);
        assert_eq!(row1[1], "0112", "科目编码须按文本保留前导零");
        assert_eq!(row1[3], "江城建设集团有限公司");
        assert_eq!(row1[4], "借");
        assert_eq!(row1[5], "4326");
        // 档位列留空供填写
        assert!(row1[6..].iter().all(|v| v.is_empty()), "档位金额须留空");
        std::fs::remove_file(&p).ok();
    }

    // 2. 导入正常路径：四位小数、千分位、空档、日期、来源信息
    #[test]
    fn aging_import_ok() {
        let b = six();
        let labels = b.labels();
        let mut h: Vec<String> = base_headers(&labels);
        h.push("客商编码".into());
        let hs: Vec<&str> = h.iter().map(|s| s.as_str()).collect();
        let mut m = SheetMaker::new("期初账龄表", &hs);
        let kc = 6 + labels.len() as u16; // 客商编码列位置随分档列数而定
        // 行1：四位小数 12.3456 + 空档
        m.text(1, 0, D2025);
        m.text(1, 1, "1122");
        m.text(1, 2, "应收账款");
        m.text(1, 3, "甲公司");
        m.text(1, 4, "借");
        m.num(1, 5, 12.3456);
        m.num(1, 6, 12.3456);
        m.text(1, kc, "C9");
        // 行2：千分位、档位拆分、空档列留空
        m.text(2, 0, D2025);
        m.text(2, 1, "1122");
        m.text(2, 2, "应收账款");
        m.text(2, 3, "乙公司");
        m.text(2, 4, "贷");
        m.text(2, 5, "1,234.5");
        m.num(2, 6, 1000.0);
        m.num(2, 7, 234.5);
        let p = m.save("aging", "import_ok");
        let import = read_opening(&p, &b, Some(d(D2025))).unwrap();
        assert_eq!(import.rows.len(), 2);
        let r1 = &import.rows[0];
        assert_eq!(r1.balance, 123456, "四位小数须精确到万分之一元");
        assert_eq!(r1.amounts[0], 123456);
        assert!(r1.amounts[1..].iter().all(|&x| x == 0), "空档按 0 处理");
        assert_eq!(r1.party_key, "C9");
        assert_eq!(r1.source.file, p.file_name().unwrap().to_string_lossy());
        assert_eq!(r1.source.sheet, "期初账龄表");
        assert_eq!(r1.source.line, 2);
        let r2 = &import.rows[1];
        assert_eq!(r2.balance, 12345000, "千分位金额正确");
        let mut want = vec![0i64; labels.len()];
        want[0] = 10000000;
        want[1] = 2345000;
        assert_eq!(r2.amounts, want);
        assert_eq!(r2.source.line, 3);
        assert_eq!(import.start_date, d(D2025));
        std::fs::remove_file(&p).ok();
    }

    // 3. 严校验：多工作表、表头不符、列数不符
    #[test]
    fn aging_import_strict_structure() {
        let b = six();
        let labels = b.labels();
        // 多工作表
        let mut wb = Workbook::new();
        let h: Vec<String> = base_headers(&labels);
        let hs: Vec<&str> = h.iter().map(|s| s.as_str()).collect();
        let ws1 = wb.add_worksheet();
        ws1.set_name("期初账龄表").unwrap();
        ws1.write_row(0, 0, hs.iter().copied()).unwrap();
        let ws2 = wb.add_worksheet();
        ws2.set_name("说明").unwrap();
        ws2.write_string(0, 0, "备注").unwrap();
        let p1 = std::env::temp_dir().join("aging_multi_sheet.xlsx");
        wb.save(&p1).unwrap();
        let err = read_opening(&p1, &b, None).unwrap_err().to_string();
        assert!(err.contains("一张工作表"), "多表须拒绝：{err}");
        // 表头档位列数与当前规则不符
        let mut m = SheetMaker::new("期初账龄表", &["起算日", "科目编码", "科目名称", "往来单位", "方向", "期初余额", "0–365天"]);
        m.text(1, 0, D2025);
        m.text(1, 1, "1122");
        m.text(1, 2, "应收账款");
        m.text(1, 3, "甲公司");
        m.text(1, 4, "借");
        m.num(1, 5, 100.0);
        m.num(1, 6, 100.0);
        let p2 = m.save("aging", "strict_header");
        let err = read_opening(&p2, &b, None).unwrap_err().to_string();
        assert!(err.contains("分档") || err.contains("列"), "档位列数不符须拒绝：{err}");
        std::fs::remove_file(&p1).ok();
        std::fs::remove_file(&p2).ok();
    }

    // 4. 严校验：行级错误都定位到行
    #[test]
    fn aging_import_row_errors() {
        let b = six();
        let labels = b.labels();
        let h: Vec<String> = base_headers(&labels);
        let hs: Vec<&str> = h.iter().map(|s| s.as_str()).collect();
        let mk = |name: &str, fill: &dyn Fn(&mut SheetMaker)| -> std::path::PathBuf {
            let mut m = SheetMaker::new("期初账龄表", &hs);
            fill(&mut m);
            m.save("aging", name)
        };
        let row = |m: &mut SheetMaker, r: u32, code: &str, dir: &str, bal: f64, b0: f64, b1: f64| {
            m.text(r, 0, D2025);
            m.text(r, 1, code);
            m.text(r, 2, "应收账款");
            m.text(r, 3, "甲公司");
            m.text(r, 4, dir);
            m.num(r, 5, bal);
            m.num(r, 6, b0);
            m.num(r, 7, b1);
        };
        // 方向错误
        let p = mk("err_dir", &|m| row(m, 1, "1122", "借方", 100.0, 100.0, 0.0));
        let err = read_opening(&p, &b, None).unwrap_err().to_string();
        assert!(err.contains("第2行") && err.contains("方向"), "方向错误定位到行：{err}");
        // 分档合计与期初余额不一致
        let p = mk("err_sum", &|m| row(m, 1, "1122", "借", 100.0, 60.0, 30.0));
        let err = read_opening(&p, &b, None).unwrap_err().to_string();
        assert!(err.contains("第2行") && err.contains("合计"), "分档不平定位到行：{err}");
        // 负数金额
        let p = mk("err_neg", &|m| row(m, 1, "1122", "借", -100.0, -100.0, 0.0));
        let err = read_opening(&p, &b, None).unwrap_err().to_string();
        assert!(err.contains("第2行"), "负数金额定位到行：{err}");
        // 起算日不符
        let p = mk("err_date", &|m| {
            m.text(1, 0, "2024-06-30");
            m.text(1, 1, "1122");
            m.text(1, 2, "应收账款");
            m.text(1, 3, "甲公司");
            m.text(1, 4, "借");
            m.num(1, 5, 100.0);
            m.num(1, 6, 100.0);
        });
        let err = read_opening(&p, &b, Some(d(D2025))).unwrap_err().to_string();
        assert!(err.contains("第2行") && err.contains("起算日"), "起算日不符定位到行：{err}");
        // 科目编码数字单元格（丢失前导零风险）
        let p = mk("err_code", &|m| {
            m.text(1, 0, D2025);
            m.num(1, 1, 1122.0);
            m.text(1, 2, "应收账款");
            m.text(1, 3, "甲公司");
            m.text(1, 4, "借");
            m.num(1, 5, 100.0);
            m.num(1, 6, 100.0);
        });
        let err = read_opening(&p, &b, None).unwrap_err().to_string();
        assert!(err.contains("第2行") && (err.contains("文本") || err.contains("前导零")), "编码须文本：{err}");
        // 重复行：已附客商编码仍同科目、单位、方向 → 硬性重复
        let labels2 = b.labels();
        let mut h2: Vec<String> = base_headers(&labels2);
        h2.push("客商编码".into());
        let hs2: Vec<&str> = h2.iter().map(|s| s.as_str()).collect();
        let kc2 = 6 + labels2.len() as u16;
        let mut m = SheetMaker::new("期初账龄表", &hs2);
        for r in [1u32, 2] {
            m.text(r, 0, D2025);
            m.text(r, 1, "1122");
            m.text(r, 2, "应收账款");
            m.text(r, 3, "甲公司");
            m.text(r, 4, "借");
            m.num(r, 5, 100.0);
            m.num(r, 6, 100.0);
            m.text(r, kc2, "A1");
        }
        let p = m.save("aging", "err_dup");
        let err = read_opening(&p, &b, None).unwrap_err().to_string();
        assert!(err.contains("重复"), "重复行须拒绝：{err}");
        for f in ["err_dir", "err_sum", "err_neg", "err_date", "err_code", "err_dup"] {
            std::fs::remove_file(std::env::temp_dir().join(format!("aging_{f}.xlsx"))).ok();
        }
    }

    // 5. 核对：同名异户待确认、附客商编码后通过、金额差异/漏户/控制数不平
    #[test]
    fn aging_import_match_ledger() {
        let b = six();
        // 构造导入：with_key 控制是否带客商编码列；rows 为 (单位名, 余额, 客商编码)
        let mk_import = |rows: &[( &str, f64, &str )], with_key: bool| -> OpeningImport {
            let labels = b.labels();
            let mut h = base_headers(&labels);
            if with_key {
                h.push("客商编码".into());
            }
            let hs: Vec<&str> = h.iter().map(|s| s.as_str()).collect();
            let kc = 6 + labels.len() as u16;
            let mut m = SheetMaker::new("期初账龄表", &hs);
            for (i, (party, bal, key)) in rows.iter().enumerate() {
                let r = i as u32 + 1;
                m.text(r, 0, D2025);
                m.text(r, 1, "1122");
                m.text(r, 2, "应收账款");
                m.text(r, 3, party);
                m.text(r, 4, "借");
                m.num(r, 5, *bal);
                m.num(r, 6, *bal);
                if with_key {
                    m.text(r, kc, key);
                }
            }
            let p = m.save("aging", "match");
            let imp = read_opening(&p, &b, None).unwrap();
            std::fs::remove_file(&p).ok();
            imp
        };
        let id = |key: &str, name: &str, bal: i64| IdentityBalance {
            subject_code: "1122".into(),
            subject_name: "应收账款".into(),
            party_key: key.into(),
            party_name: name.into(),
            direction: Direction::Debit,
            balance: bal,
        };
        let ctrl = |total: i64| ControlTotal { subject_code: "1122".into(), direction: Direction::Debit, total };
        // 账套里“同名贸易”是两个不同客商：不附编码 → 两行待确认，不硬性判错也不放行
        let expect = OpeningExpectation {
            identities: vec![id("A1", "同名贸易", 1000000), id("A2", "同名贸易", 500000)],
            controls: vec![ctrl(1500000)],
        };
        let report = match_opening(&mk_import(&[("同名贸易", 100.0, ""), ("同名贸易", 50.0, "")], false), &expect).unwrap();
        assert_eq!(report.rows.len(), 0);
        assert_eq!(report.pending.len(), 2, "同名异户须待确认");
        assert!(
            report.pending[0].reason.contains("客商编码") || report.pending[0].reason.contains("同名"),
            "待确认原因：{:?}",
            report.pending[0].reason
        );
        // 附客商编码 → 通过并保留来源
        let report = match_opening(&mk_import(&[("同名贸易", 100.0, "A1"), ("同名贸易", 50.0, "A2")], true), &expect).unwrap();
        assert_eq!(report.pending.len(), 0);
        assert_eq!(report.rows.len(), 2);
        assert_eq!(report.rows[0].party_key, "A1");
        assert_eq!(report.rows[0].source.kind, "期初导入");
        // 金额差异定位到行
        let bad_balance = OpeningExpectation {
            identities: vec![id("A1", "同名贸易", 990000)],
            controls: vec![ctrl(990000)],
        };
        let err = match_opening(&mk_import(&[("同名贸易", 100.0, "")], false), &bad_balance).unwrap_err().to_string();
        assert!(err.contains("第2行") && err.contains("余额"), "金额差异定位到行：{err}");
        // 漏户：账套有另一户有余额，导入没带
        let missing = OpeningExpectation {
            identities: vec![id("B1", "同名贸易", 1000000), id("B2", "另一户", 80000)],
            controls: vec![ctrl(1080000)],
        };
        let err = match_opening(&mk_import(&[("同名贸易", 100.0, "")], false), &missing).unwrap_err().to_string();
        assert!(err.contains("另一户"), "漏户须报出单位：{err}");
        // 控制数不平
        let bad_ctrl = OpeningExpectation {
            identities: vec![id("C1", "同名贸易", 1000000)],
            controls: vec![ctrl(1200000)],
        };
        let err = match_opening(&mk_import(&[("同名贸易", 100.0, "")], false), &bad_ctrl).unwrap_err().to_string();
        assert!(err.contains("控制数"), "控制数不平须报出：{err}");
    }

    // 6. 导出完整工作簿：动态档位、四位精度、编码前导零、证据、核对、期初来源、参数说明
    #[test]
    fn aging_export_workbook() {
        // 合法上限 3 个对应 4 档（末档不封顶），按规则动态生成列
        let b = Buckets::from_limits(&[365, 730, 1095]).unwrap();
        let labels = b.labels();
        assert_eq!(labels.len(), 4, "上限个数+1 才是档数");
        assert_eq!(labels.last().unwrap(), "1096天以上", "末档不封顶");
        let meta = ExportMeta {
            start_date: d("2025-01-01"),
            cutoff_date: d("2025-12-31"),
            preview: false,
            trial: false,
            result_id: "R001".into(),
            finished_at: "2027-01-01 23:59:59".into(),
            opening_basis: "2025-01-01 日初余额".into(),
            subject_scope: "八类标准往来科目".into(),
            include_bills: false,
            notes: vec![],
        };
        let summary = vec![SummaryRow {
            subject_code: "0112".into(),
            subject_name: "应收账款".into(),
            party_name: "甲公司".into(),
            party_key: "A1".into(),
            direction: Direction::Debit,
            buckets: vec![123455, 0, 0, 0], // 12.3455 元
            negative: 0,
            opening_carry: 123455,
            closing: 123455,
            remark: "含期初带入".into(),
        }, SummaryRow {
            subject_code: "2203".into(),
            subject_name: "预收账款".into(),
            party_name: "乙公司".into(),
            party_key: "".into(),
            direction: Direction::Credit,
            buckets: vec![0, 20000, 0, 0],
            negative: 0,
            opening_carry: 0,
            closing: 20000,
            remark: "".into(),
        }];
        let evidence = vec![EvidenceRow {
            raw_code: String::new(),
            raw_name: String::new(),
            subject_code: "0112".into(),
            subject_name: "应收账款".into(),
            party_name: "甲公司".into(),
            source: "默认起算".into(),
            source_date: Some(d("2025-01-01")),
            amount: 123455,
            days: Some(364),
            bucket: "0–365天".into(),
            remark: "2025-01-01 期初带入，未收回".into(),
        }, EvidenceRow {
            raw_code: String::new(),
            raw_name: String::new(),
            subject_code: "2203".into(),
            subject_name: "预收账款".into(),
            party_name: "乙公司".into(),
            source: "记-001 凭证".into(),
            source_date: Some(d("2025-06-30")),
            amount: 20000,
            days: Some(184),
            bucket: "0–365天".into(),
            remark: "摘要：预收货款（摘要按文本写入）".into(),
        }];
        let checks = vec![CheckRow {
            subject_code: "0112".into(),
            subject_name: "应收账款".into(),
            party_name: "甲公司".into(),
            direction: Direction::Debit,
            opening: 123455,
            debit: 0,
            credit: 0,
            engine_closing: 123455,
        }, CheckRow {
            subject_code: "2203".into(),
            subject_name: "预收账款".into(),
            party_name: "乙公司".into(),
            direction: Direction::Credit,
            opening: 0,
            debit: 0,
            credit: 20000,
            engine_closing: 20000,
        }];
        let opening_sources = vec![OpeningSourceRow {
            subject_code: "0112".into(),
            subject_name: "应收账款".into(),
            party_name: "甲公司".into(),
            party_key: "A1".into(),
            direction: Direction::Debit,
            balance: 123455,
            amounts: vec![123455, 0, 0, 0],
            kind: "期初导入".into(),
            file: "期初账龄表.xlsx".into(),
            sheet: "期初账龄表".into(),
            line: 2,
        }];
        let book = AgingWorkbook {
            meta: meta.clone(),
            buckets: b,
            cutoffs: vec![CutoffReport { cutoff: d("2025-12-31"), rows: summary }],
            evidence,
            checks,
            opening_sources,
            extras: vec![],
            rows_per_sheet: 0,
        };
        let bytes = build_workbook(&book, |_| Ok(())).unwrap();
        assert!(!bytes.is_empty());
        let p = std::env::temp_dir().join("aging_export_test.xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut x = open_workbook_auto(&p).unwrap();
        let names = x.sheet_names();
        assert!(names.contains(&"账龄计算结果".to_string()), "结果页：{names:?}");
        assert!(names.contains(&"期末余额构成及账龄依据".to_string()), "证据页：{names:?}");
        assert!(names.contains(&"原账勾稽".to_string()), "核对页：{names:?}");
        assert!(names.contains(&"期初账龄表来源".to_string()), "期初来源页：{names:?}");
        assert!(names.contains(&"参数说明".to_string()), "参数说明页：{names:?}");
        // 结果页表头为动态档位 + 期末余额 + 其中期初带入
        let s = x.worksheet_range("账龄计算结果").unwrap();
        let header: Vec<String> = s.rows().next().unwrap().iter().map(|v| v.get_string().unwrap_or("").to_string()).collect();
        let mut want: Vec<String> = ["方向", "科目编码", "科目名称", "往来单位", "客商编码"].iter().map(|s| s.to_string()).collect();
        want.extend(labels.iter().cloned());
        want.push("负余额单列".into());
        want.extend(["期末余额", "其中期初带入", "备注"].iter().map(|s| s.to_string()));
        assert_eq!(header, want, "结果页表头随分档规则：{want:?}");
        // 行值：科目编码保留前导零、金额四位精度、合计行
        let rows: Vec<Vec<String>> = s.rows().map(|r| r.iter().map(|v| v.to_string()).collect()).collect();
        let data = &rows[1];
        assert_eq!(data[1], "0112");
        assert_eq!(data[5], "12.3455", "四位小数精度可见");
        // 证据页：来源、日期、档位名、摘要文本
        let e = x.worksheet_range("期末余额构成及账龄依据").unwrap();
        let er: Vec<Vec<String>> = e.rows().map(|r| r.iter().map(|v| v.to_string()).collect()).collect();
        assert_eq!(er[1][3], "默认起算");
        assert_eq!(er[1][5], "12.3455");
        assert_eq!(er[1][7], "0–365天", "档位名按规则文本");
        assert!(er[2][8].contains("预收货款"), "摘要按文本写入：{:?}", er[2][8]);
        // 勾稽页：期初＋借－贷＝期末，差异列为 0
        let c = x.worksheet_range("原账勾稽").unwrap();
        let cr: Vec<Vec<String>> = c.rows().map(|r| r.iter().map(|v| v.to_string()).collect()).collect();
        assert_eq!(cr[1][9], "0", "勾稽差异为 0：{:?}", cr[1]);
        // 期初来源页含来源类别、文件名、原行
        let o = x.worksheet_range("期初账龄表来源").unwrap();
        let or_: Vec<Vec<String>> = o.rows().map(|r| r.iter().map(|v| v.to_string()).collect()).collect();
        assert_eq!(or_[1][0], "期初导入");
        assert_eq!(or_[1][1], "期初账龄表.xlsx");
        assert_eq!(or_[1][3], "2");
        // 参数说明含起止日、结果编号、分档、金额单位
        let q = x.worksheet_range("参数说明").unwrap();
        let qv: Vec<Vec<String>> = q.rows().map(|r| r.iter().map(|v| v.to_string()).collect()).collect();
        let kv: BTreeMap<String, String> = qv.iter().filter(|r| r.len() >= 2 && !r[0].is_empty()).map(|r| (r[0].clone(), r[1].clone())).collect();
        assert_eq!(kv.get("起算日").unwrap(), "2025-01-01");
        assert_eq!(kv.get("截止日").unwrap(), "2025-12-31");
        assert_eq!(kv.get("结果编号").unwrap(), "R001");
        assert!(kv.get("分档规则").unwrap().contains("0–365天"));
        assert_eq!(kv.get("金额单位").unwrap(), "元（精确到万分之一）");
        std::fs::remove_file(&p).ok();
    }

    // 7. 勾稽有差异且未标预览 → 拒绝导出完整稿；标预览 → 可导出并在参数说明注明
    #[test]
    fn aging_export_preview_gate() {
        let meta_ok = ExportMeta {
            start_date: d("2025-01-01"),
            cutoff_date: d("2025-12-31"),
            preview: false,
            trial: false,
            result_id: "R".into(),
            finished_at: "".into(),
            opening_basis: "".into(),
            subject_scope: "".into(),
            include_bills: false,
            notes: vec![],
        };
        let mk = |preview: bool| AgingWorkbook {
            meta: ExportMeta { preview, ..meta_ok.clone() },
            buckets: Buckets::from_limits(&[365]).unwrap(),
            cutoffs: vec![CutoffReport {
                cutoff: d("2025-12-31"),
                rows: vec![SummaryRow {
                    subject_code: "1122".into(),
                    subject_name: "应收账款".into(),
                    party_name: "甲".into(),
                    party_key: "".into(),
                    direction: Direction::Debit,
                    buckets: vec![1000000, 0],
                    negative: 0,
                    opening_carry: 0,
                    closing: 1000000,
                    remark: "".into(),
                }],
            }],
            evidence: vec![],
            checks: vec![CheckRow {
                subject_code: "1122".into(),
                subject_name: "应收账款".into(),
                party_name: "甲".into(),
                direction: Direction::Debit,
                opening: 900000,
                debit: 100000,
                credit: 0,
                engine_closing: 1000000,
            }],
            opening_sources: vec![],
            extras: vec![],
            rows_per_sheet: 0,
        };
        // 差异 900000+100000-0-1000000=0，无差异 → 正常导出
        build_workbook(&mk(false), |_| Ok(())).unwrap();
        // 人为制造差异：期初 500000+借100000 与引擎期末 1000000 差 400000
        let mut w = mk(false);
        w.checks[0].opening = 500000;
        let err = build_workbook(&w, |_| Ok(())).unwrap_err().to_string();
        assert!(err.contains("勾稽") || err.contains("差异"), "未解决差异须拒绝完整导出：{err}");
        // 标预览后可导出，参数说明注明预览稿
        w.meta.preview = true;
        let bytes = build_workbook(&w, |_| Ok(())).unwrap();
        let p = std::env::temp_dir().join("aging_preview.xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut x = open_workbook_auto(&p).unwrap();
        let q = x.worksheet_range("参数说明").unwrap();
        let qv: Vec<String> = q.rows().map(|r| r.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("|")).collect();
        assert!(qv.iter().any(|r| r.contains("预览")), "预览稿须注明：{qv:?}");
        std::fs::remove_file(&p).ok();
    }

    // 8. 大表按需分页：rows_per_sheet 生效，续写页列明起止范围与合计
    #[test]
    fn aging_export_paged_big_table() {
        let b = Buckets::from_limits(&[365]).unwrap();
        assert_eq!(b.labels().len(), 2, "1 个上限对应 2 档");
        let meta = ExportMeta {
            start_date: d("2025-01-01"),
            cutoff_date: d("2025-12-31"),
            preview: false,
            trial: false,
            result_id: "".into(),
            finished_at: "".into(),
            opening_basis: "".into(),
            subject_scope: "".into(),
            include_bills: false,
            notes: vec![],
        };
        let rows: Vec<SummaryRow> = (0..120)
            .map(|i| SummaryRow {
                subject_code: format!("{i:04}"),
                subject_name: format!("科目{i}"),
                party_name: format!("户{i}"),
                party_key: "".into(),
                direction: if i % 2 == 0 { Direction::Debit } else { Direction::Credit },
                buckets: vec![10000, 0],
                negative: 0,
                opening_carry: 0,
                closing: 10000,
                remark: "".into(),
            })
            .collect();
        let book = AgingWorkbook {
            meta,
            buckets: b,
            cutoffs: vec![CutoffReport { cutoff: d("2025-12-31"), rows }],
            evidence: vec![],
            checks: vec![],
            opening_sources: vec![],
            extras: vec![],
            rows_per_sheet: 50,
        };
        let bytes = build_workbook(&book, |_| Ok(())).unwrap();
        let p = std::env::temp_dir().join("aging_pages.xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut x = open_workbook_auto(&p).unwrap();
        let names = x.sheet_names();
        assert!(names.contains(&"账龄计算结果".to_string()));
        assert!(names.iter().any(|n| n.starts_with("账龄计算结果(续")), "须续写：{names:?}");
        // 各页行数：首页 50 行数据 + 表头 + 范围/合计行
        let s1 = x.worksheet_range("账龄计算结果").unwrap();
        let r1: Vec<Vec<String>> = s1.rows().map(|r| r.iter().map(|v| v.to_string()).collect()).collect();
        let note = r1.iter().find(|r| r[0].contains("第1–50行")).expect("首页须列明起止范围");
        assert!(note[0].contains("共120行"), "范围行：{:?}", note[0]);
        let total = r1.iter().find(|r| r[0].contains("本页合计")).expect("首页须有合计行");
        assert_eq!(total.iter().filter(|c| c.as_str() == "50").count() >= 2, true, "合计行金额：{total:?}");
        let s3 = x.worksheet_range("账龄计算结果(续3)").unwrap();
        let r3: Vec<Vec<String>> = s3.rows().map(|r| r.iter().map(|v| v.to_string()).collect()).collect();
        assert!(r3.iter().any(|r| r[0].contains("第101–120行")), "末页范围：{:?}", r3.last());
        std::fs::remove_file(&p).ok();
    }

    // 9. 取消：进度回调返回 Err 时导出中止
    #[test]
    fn aging_export_cancel() {
        let b = Buckets::from_limits(&[365]).unwrap();
        let book = AgingWorkbook {
            meta: ExportMeta {
                start_date: d("2025-01-01"),
                cutoff_date: d("2025-12-31"),
                preview: false,
                trial: false,
                result_id: "".into(),
                finished_at: "".into(),
                opening_basis: "".into(),
                subject_scope: "".into(),
                include_bills: false,
                notes: vec![],
            },
            buckets: b,
            cutoffs: vec![CutoffReport {
                cutoff: d("2025-12-31"),
                rows: (0..10)
                    .map(|i| SummaryRow {
                        subject_code: format!("{i:04}"),
                        subject_name: "应收账款".into(),
                        party_name: format!("户{i}"),
                        party_key: "".into(),
                        direction: Direction::Debit,
                        buckets: vec![10000, 0],
                        negative: 0,
                        opening_carry: 0,
                        closing: 10000,
                        remark: "".into(),
                    })
                    .collect(),
            }],
            evidence: vec![],
            checks: vec![],
            opening_sources: vec![],
            extras: vec![],
            rows_per_sheet: 0,
        };
        let mut calls = 0;
        let r = build_workbook(&book, |_| {
            calls += 1;
            if calls >= 3 {
                bail!("用户取消")
            }
            Ok(())
        });
        assert!(r.is_err(), "取消须以 Err 中止");
        assert!(r.unwrap_err().to_string().contains("取消"));
    }

    // 10. 临时试算标注：参数说明注明“临时试算，未写回”
    #[test]
    fn aging_export_trial_note() {
        let b = Buckets::from_limits(&[365]).unwrap();
        let book = AgingWorkbook {
            meta: ExportMeta {
                start_date: d("2025-01-01"),
                cutoff_date: d("2025-12-31"),
                preview: false,
                trial: true,
                result_id: "".into(),
                finished_at: "".into(),
                opening_basis: "".into(),
                subject_scope: "".into(),
                include_bills: false,
                notes: vec![],
            },
            buckets: b,
            cutoffs: vec![CutoffReport { cutoff: d("2025-12-31"), rows: vec![] }],
            evidence: vec![],
            checks: vec![],
            opening_sources: vec![],
            extras: vec![],
            rows_per_sheet: 0,
        };
        let bytes = build_workbook(&book, |_| Ok(())).unwrap();
        let p = std::env::temp_dir().join("aging_trial.xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut x = open_workbook_auto(&p).unwrap();
        let q = x.worksheet_range("参数说明").unwrap();
        let qv: Vec<String> = q.rows().map(|r| r.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("|")).collect();
        assert!(qv.iter().any(|r| r.contains("临时试算") && r.contains("未写回")), "试算须注明：{qv:?}");
        std::fs::remove_file(&p).ok();
    }

    // 11. 适配层：store 载荷 → 工作簿（证据档位文本、负余额单列、专项表、待核实并入说明）
    #[test]
    fn aging_adapter_payload_workbook() {
        let buckets = Buckets::from_limits(&[365, 730, 1095]).unwrap();
        let labels = buckets.labels();
        assert_eq!(labels.len(), 4);
        let entry = |source: &str, sd: Option<&str>, amount: i64, days: i64, bucket: i32| EngineEntry {
            raw_code: String::new(),
            raw_name: String::new(),
            source: source.into(),
            source_date: sd.map(|s| s.into()),
            amount,
            days,
            bucket,
            reclassified_from: String::new(),
            reclassification_total: 0,
            bill_note: String::new(),
            continuity_parts: Vec::new(),
            continuity_origin: String::new(),
            continuity_pending: Vec::new(),
            source_id: String::new(),
            batch: String::new(),
        };
        let result = |code: &str, name: &str, unit: &str, closing: i64, mut buckets: Vec<i64>, negative: i64, opening: i64, entries: Vec<EngineEntry>, origin: Option<&str>| {
            buckets.resize(4, 0);
            EngineResult {
                code: code.into(), name: name.into(), unit: unit.into(),
                direction: "debit".into(),
                opening, debit: 0, credit: opening - closing, closing,
                entries, buckets, negative,
                opening_buckets: vec![opening],
                opening_date: None,
                origin_start: origin.map(|s| s.into()),
            }
        };
        let results = vec![
            result("0112", "应收账款", "甲公司", 123455, vec![123455], 0, 123455,
                vec![entry("期初余额", None, 123455, 364, 0)],
                Some("默认自 2025-01-01 起算，实际账龄可能更长")),
            // 真实引擎形状：正余额档 40000、负余额单列 -10000、期末 30000（档和+负余额=期末）
            result("0112", "应收账款", "丙公司", 30000, vec![0, 0, 40000], -10000, 40000,
                vec![entry("记-003", Some("2025-03-01"), 40000, 2000, 2),
                     entry("期初余额", None, -10000, 0, -1)],
                None),
        ];
        let payload = StorePayload {
            header: None,
            results,
            records: vec![FlowRecord {
                id: "T1".into(), kind: "暂估转正式".into(),
                from_unit: "甲公司".into(), from_code: "1122".into(),
                to_unit: "甲公司".into(), to_code: "1403".into(),
                amount: 60000, origin_date: Some("2023-06-01".into()),
                basis: "同一凭证".into(), status: "已确认".into(), path: "L1→L2".into(),
            }],
            pending: vec![FlowPending {
                id: "P1".into(), reason: "转移证据不足".into(),
                rows: vec![12, 13], keys: vec![("1122".into(), "丙公司".into())], amount: 200000,
            }],
            reclass: vec![ReclassRecord {
                unit: "乙公司".into(), from_subject: "应收账款".into(),
                from_balance: 30000, to_subject: "预收账款".into(), amount: 30000,
            }],
            offsets: vec![OffsetRecord {
                pair: "应收账款↔预收账款".into(), unit: "乙公司".into(),
                asset: 100000, liability: 30000, offset: 30000, net: 70000,
            }],
            reconcile: serde_json::json!({}),
            warnings: vec!["甲公司 属暂估往来，归属尚未确认".into()],
        };
        let header = StoreHeader {
            id: "R9".into(), version: "2.2.0-1".into(),
            start_date: "2025-01-01".into(), cutoff_date: "2025-12-31".into(),
            limits_days: vec![365, 730, 1095], include_bills: false,
            scope: vec![super::super::classify::ScopeItem { level: "1122".into(), category: "应收账款".into() }],
            input_revision: 3, import_history: 7,
            finished_at: "2027-01-01 23:00:00".into(),
            preview: false, pending_count: 1, chunks: 1, rows: 2,
            opening_source: "默认起算".into(),
        };
        let meta = meta_from_header(&header, false).unwrap();
        assert_eq!(meta.subject_scope, "1122 应收账款");
        // 期初分配 → 来源行
        let allocs = vec![
            Allocation { code: "0112".into(), unit: "甲公司".into(), direction: "debit".into(), buckets: vec![123455, 0, 0, 0], source: "导入".into(), file: "期初.xlsx".into(), sheet: "期初账龄表".into(), row: 2, party_key: "A1".into(), confirmed: false },
            Allocation { code: "0112".into(), unit: "丙公司".into(), direction: "debit".into(), buckets: vec![40000, 0, 0, 0], source: "手工".into(), file: String::new(), sheet: String::new(), row: 0, party_key: String::new(), confirmed: false },
        ];
        let mut names = HashMap::new();
        names.insert("0112".to_string(), "应收账款".to_string());
        let opening = opening_rows_from_allocations(&allocs, &names).unwrap();
        assert_eq!(opening[0].kind, "期初导入");
        assert_eq!(opening[0].subject_name, "应收账款");
        assert_eq!(opening[0].balance, 123455);
        assert_eq!(opening[1].kind, "手工指定");
        let book = workbook_from_payload(&payload, &meta, &buckets, opening, 0).unwrap();
        // 计算警告与待核实并入导出说明
        assert!(book.meta.notes.iter().any(|s| s.contains("暂估")));
        assert!(book.meta.notes.iter().any(|s| s.contains("待核实") && s.contains("20.0000")));
        let bytes = build_workbook(&book, |_| Ok(())).unwrap();
        let p = std::env::temp_dir().join("aging_adapter.xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut x = open_workbook_auto(&p).unwrap();
        let names = x.sheet_names();
        for want in ["账龄计算结果", "期末余额构成及账龄依据", "原账勾稽", "期初账龄表来源", "处理与承接记录", "待核实事项", "重分类记录", "对抵记录", "参数说明"] {
            assert!(names.contains(&want.to_string()), "缺少工作表 {want}：{names:?}");
        }
        let s = x.worksheet_range("账龄计算结果").unwrap();
        let sr: Vec<Vec<String>> = s.rows().map(|r| r.iter().map(|v| v.to_string()).collect()).collect();
        assert!(sr[1].last().unwrap().contains("实际账龄可能更长"), "备注来自计龄起点说明：{:?}", sr[1]);
        let bing = sr.iter().find(|r| r.get(3).map(String::as_str) == Some("丙公司")).expect("丙公司行");
        assert_eq!(bing[5 + labels.len()], "-1", "负余额单列：{:?}", bing);
        assert_eq!(bing[5 + labels.len() + 1], "3", "期末余额：{:?}", bing);
        let e = x.worksheet_range("期末余额构成及账龄依据").unwrap();
        let er: Vec<Vec<String>> = e.rows().map(|r| r.iter().map(|v| v.to_string()).collect()).collect();
        assert!(er.iter().any(|r| r.iter().any(|c| c == "负余额单列")), "负余额单列有档位文本：{er:?}");
        assert!(er.iter().any(|r| r[7] == labels[2]), "末档档位文本：{er:?}");
        // 勾稽：期初＋借－贷＝期末（丙公司 40000－10000＝30000）
        let c = x.worksheet_range("原账勾稽").unwrap();
        let cr: Vec<Vec<String>> = c.rows().map(|r| r.iter().map(|v| v.to_string()).collect()).collect();
        assert!(
            cr.iter().skip(1).filter(|r| !r[0].starts_with("本页")).all(|r| r.get(9).map(|v| v == "0").unwrap_or(true)),
            "勾稽差异全为 0：{cr:?}"
        );
        std::fs::remove_file(&p).ok();
    }

    // 12. 适配层：日初分户 → 核对依据 → 导入匹配通过
    #[test]
    fn aging_adapter_day_open_expectation() {
        let buckets = Buckets::from_limits(&[365, 730, 1095, 1460, 1825]).unwrap();
        let open = DayOpen {
            unnumbered_bill: false,
            bills: BTreeMap::new(),
            controls: [("1122".to_string(), (1000000i64, 500000i64))].into_iter().collect(),
            parts: [
                (("1122".to_string(), "甲公司".to_string()), 1000000i64),
                (("1122".to_string(), "乙公司".to_string()), -500000i64),
            ].into_iter().collect(),
            gaps: vec![],
            identities: BTreeMap::new(),
        };
        let expect = expectation_from_day_open(&open);
        assert_eq!(expect.identities.len(), 2);
        let by_unit = |u: &str| expect.identities.iter().find(|i| i.party_name == u).unwrap();
        assert_eq!(by_unit("甲公司").direction, Direction::Debit);
        assert_eq!(by_unit("甲公司").balance, 1000000);
        assert_eq!(by_unit("乙公司").direction, Direction::Credit);
        assert_eq!(by_unit("乙公司").balance, 500000);
        assert_eq!(expect.controls.len(), 2);
        // 构造与日初相符的导入
        let n = buckets.labels().len();
        let row = |unit: &str, dir: Direction, bal: i64| OpeningRow {
            start_date: d(D2025),
            subject_code: "1122".into(), subject_name: "应收账款".into(),
            party_name: unit.into(), party_key: String::new(),
            direction: dir, balance: bal,
            amounts: { let mut v = vec![0i64; n]; v[0] = bal; v },
            source: OpeningSource { kind: "期初导入".into(), file: "期初.xlsx".into(), sheet: "期初账龄表".into(), line: 2 },
            extra: false,
        };
        let import = OpeningImport {
            start_date: d(D2025),
            rows: vec![row("甲公司", Direction::Debit, 1000000), row("乙公司", Direction::Credit, 500000)],
            file: "期初.xlsx".into(), sheet: "期初账龄表".into(),
        };
        let report = match_opening(&import, &expect).unwrap();
        assert_eq!(report.pending.len(), 0);
        assert_eq!(report.rows.len(), 2);
        // 控制数不平 → 报错
        let mut bad = expect.clone();
        bad.controls[0].total = 1100000;
        let err = match_opening(&import, &bad).unwrap_err().to_string();
        assert!(err.contains("控制数"), "控制数核对生效：{err}");
    }

    // ── 生产入口测试：真实账套导入、真实存储与完整计算，不用桩 ──

    fn xl_dir() -> std::path::PathBuf {
        // 每次测试进程在 work 下新建此前不存在的隔离产物目录，不清理旧文件。
        static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        DIR.get_or_init(|| {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir()
            .join(format!("三阶表格第三轮回读_{}_{}", std::process::id(), stamp));
            std::fs::create_dir_all(&dir).unwrap();
            dir
        })
        .clone()
    }

    fn xl_path(tag: &str, ext: &str) -> std::path::PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        xl_dir().join(format!("{tag}-{}-{}.{ext}", std::process::id(), n))
    }

    fn xl_book(tag: &str) -> Connection {
        let p = xl_path(tag, "auditbook");
        crate::db::open(&p).expect("打开合成账套")
    }

    fn xl_sheet(file: &str, text: &str) -> crate::importer::read::Sheet {
        crate::importer::read::Sheet {
            file: file.into(),
            sheet: "表一".into(),
            format: "CSV".into(),
            merges: vec![],
            rows: text
                .lines()
                .map(|l| l.split(',').map(str::to_owned).collect())
                .collect(),
            ..Default::default()
        }
    }

    fn xl_import(c: &mut Connection, sheets: Vec<crate::importer::read::Sheet>) {
        let mut b = crate::importer::Batch::new(c, sheets).unwrap();
        b.preview(c).unwrap();
        b.commit(c, "更新").unwrap();
    }

    fn xl_template_book(tag: &str) -> Connection {
        let mut c = xl_book(tag);
        xl_import(
            &mut c,
            vec![
                xl_sheet(
                    "科目余额表",
                    "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n\
                     202501,1122,应收账款,312.3456,,,312.3456\n\
                     202501,1486,合同资产,100,,,100",
                ),
                xl_sheet(
                    "辅助余额",
                    "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n\
                     202501,1122,应收账款,甲公司,300,,,300\n\
                     202501,1122,应收账款,乙公司,12.3456,,,12.3456\n\
                     202501,1486,合同资产,丁公司,100,,,100",
                ),
            ],
        );
        c
    }

    fn xl_full_book_with(tag: &str, transfer: bool) -> Connection {
        let mut c = xl_book(tag);
        let control = if transfer {
            "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n\
             202501,1122,应收账款,300,90,20,370\n\
             202501,112201,应收账款—A,300,90,20,370\n\
             202501,1486,合同资产,100,,,100"
        } else {
            "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n\
             202501,1122,应收账款,300,70,,370\n\
             202501,112201,应收账款—A,300,70,,370\n\
             202501,1486,合同资产,100,,,100"
        };
        let aux = if transfer {
            "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n\
             202501,112201,应收账款—A,甲公司,300,70,20,350\n\
             202501,112201,应收账款—A,乙公司,0,20,,20\n\
             202501,1486,合同资产,丁公司,100,,,100"
        } else {
            "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n\
             202501,112201,应收账款—A,甲公司,300,70,,370\n\
             202501,1486,合同资产,丁公司,100,,,100"
        };
        let mut journal = String::from(
            "期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户\n\
             202501,2025-01-10,记,1,112201,应收账款—A,赊销,50,,甲公司\n\
             202501,2025-01-10,记,1,6001,主营业务收入,销售,,50,\n\
             202501,2025-01-25,记,2,112201,应收账款—A,赊销,20,,甲公司\n\
             202501,2025-01-25,记,2,6001,主营业务收入,销售,,20,\n\
             202501,2025-01-15,记,3,1001,银行存款,预收,30,,\n\
             202501,2025-01-15,记,3,2204,合同负债,预收,,30,丁公司",
        );
        if transfer {
            // 真实转户分录：同凭证一借一贷、双方摘要均为具名路线（甲公司→乙公司），自动承接并生成承接记录。
            journal.push_str(
                "\n202501,2025-01-15,记,4,112201,应收账款—A,将甲公司的应收账款转给乙公司,20,,乙公司\n\
                 202501,2025-01-15,记,4,112201,应收账款—A,将甲公司的应收账款转给乙公司,,20,甲公司",
            );
        }
        xl_import(
            &mut c,
            vec![
                xl_sheet("科目余额表", control),
                xl_sheet("辅助余额", aux),
                xl_sheet("序时账", &journal),
            ],
        );
        c
    }

    fn xl_full_book(tag: &str) -> Connection {
        xl_full_book_with(tag, false)
    }

    fn xl_transfer_book(tag: &str) -> Connection {
        xl_full_book_with(tag, true)
    }

    fn xl_write_table(path: &std::path::Path, sheet: &str, headers: &[String], rows: &[Vec<Cell>]) {
        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name(sheet).unwrap();
        let hs: Vec<&str> = headers.iter().map(String::as_str).collect();
        ws.write_row(0, 0, hs).unwrap();
        for (i, row) in rows.iter().enumerate() {
            let r = i as u32 + 1;
            for (j, cell) in row.iter().enumerate() {
                let c = j as u16;
                match cell {
                    Cell::Text(s) => ws.write_string(r, c, s).unwrap(),
                    Cell::Amount(v) => ws.write_number(r, c, *v as f64 / 10000.).unwrap(),
                    Cell::Number(v) => ws.write_number(r, c, *v as f64).unwrap(),
                    Cell::Date(d) => ws.write_datetime(r, c, *d).unwrap(),
                };
            }
        }
        wb.save(path).unwrap();
    }

    fn xl_rows(range: &calamine::Range<Data>) -> Vec<Vec<String>> {
        range
            .rows()
            .map(|r| r.iter().map(|v| v.to_string()).collect())
            .collect()
    }

    fn xl_kv(range: &calamine::Range<Data>) -> BTreeMap<String, String> {
        xl_rows(range)
            .into_iter()
            .filter(|r| r.len() >= 2 && !r[0].is_empty())
            .map(|r| (r[0].clone(), r[1].clone()))
            .collect()
    }

    // 13. 真实账套：完整期初模板（动态三档）→ 填入 → 导入预览 → 保存 → 计算 → 保存结果导出回读
    #[test]
    fn 生产入口_模板预览保存导出闭环() {
        let mut c = xl_template_book("闭环");
        crate::aging::save_settings(
            &c,
            &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-01-31", "limitsDays": [100, 200]}),
        )
        .unwrap();
        let b = Buckets::from_limits(&[100, 200]).unwrap();
        let labels = b.labels();
        let tpl = template_bytes(&c, &json!({})).unwrap();
        let tpl_path = xl_path("期初模板", "xlsx");
        std::fs::write(&tpl_path, &tpl).unwrap();
        let mut x = open_workbook_auto(&tpl_path).unwrap();
        assert_eq!(x.sheet_names(), vec!["期初账龄表".to_string()]);
        let mut head_expected = vec![
            "起算日", "科目编码", "科目名称", "往来单位", "方向", "期初余额",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
        head_expected.extend(labels.clone());
        let tpl_data = x.worksheet_range("期初账龄表").unwrap();
        let tpl_rows = xl_rows(&tpl_data);
        let head: Vec<String> = tpl_rows[0].iter().map(|s| s.trim().to_owned()).collect();
        assert_eq!(head, head_expected, "模板表头来自已存动态三档");
        assert_eq!(tpl_rows.len(), 4, "带出真实日初三户");
        // 真实排序按身份（科目编码、往来单位）核对，不依赖行号顺序。
        let tpl_by = |code: &str, party: &str| -> &Vec<String> {
            tpl_rows
                .iter()
                .skip(1)
                .find(|r| r[1] == code && r[3] == party)
                .unwrap_or_else(|| panic!("模板缺少 {code} {party}：{tpl_rows:?}"))
        };
        let tpl_jia = tpl_by("1122", "甲公司");
        assert_eq!(tpl_jia[0], "2025-01-01");
        assert_eq!(tpl_jia[2], "应收账款");
        assert_eq!(tpl_jia[4], "借");
        assert_eq!(tpl_jia[5], "300");
        let tpl_yi = tpl_by("1122", "乙公司");
        assert_eq!(tpl_yi[5], "12.3456");
        let tpl_ding = tpl_by("1486", "丁公司");
        assert_eq!(tpl_ding[0], "2025-01-01");
        let mut identities: Vec<(String, String)> = tpl_rows
            .iter()
            .skip(1)
            .map(|r| (r[1].clone(), r[3].clone()))
            .collect();
        assert_eq!(identities.len(), 3);
        identities.sort();
        identities.dedup();
        assert_eq!(identities.len(), 3, "三户身份各自独立不重复：{tpl_rows:?}");
        // 按模板填三档，另存一份导入用工作簿
        let mut import_rows: Vec<Vec<Cell>> = Vec::new();
        for r in tpl_rows.iter().skip(1) {
            let party = &r[3];
            let bands: Vec<i64> = if party == "甲公司" {
                vec![1000000, 1000000, 1000000]
            } else if party == "乙公司" {
                vec![123456, 0, 0]
            } else {
                vec![0, 1000000, 0]
            };
            let mut cells = vec![
                Cell::Text(r[0].clone()),
                Cell::Text(r[1].clone()),
                Cell::Text(r[2].clone()),
                Cell::Text(r[3].clone()),
                Cell::Text(r[4].clone()),
                Cell::Amount(money::parse(&r[5]).unwrap()),
            ];
            cells.extend(bands.into_iter().map(Cell::Amount));
            import_rows.push(cells);
        }
        let import_path = xl_path("期初导入", "xlsx");
        xl_write_table(&import_path, "期初账龄表", &head_expected, &import_rows);
        let preview = import_preview(&c, &json!({"preview": true}), &import_path).unwrap();
        assert_eq!(preview["file"], import_path.file_name().unwrap().to_string_lossy().as_ref());
        assert_eq!(preview["sheet"], "期初账龄表");
        assert_eq!(preview["issues"].as_array().unwrap().len(), 0);
        let rows = preview["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        let prow = |code: &str, party: &str| -> &serde_json::Value {
            rows.iter()
                .find(|r| r["code"] == code && r["party"] == party)
                .unwrap_or_else(|| panic!("预览缺少 {code} {party}：{rows:?}"))
        };
        let jia_prev = prow("1122", "甲公司");
        assert_eq!(jia_prev["name"], "应收账款");
        assert_eq!(jia_prev["dir"], "借");
        assert_eq!(jia_prev["balance"], "300.0000");
        assert_eq!(
            jia_prev["bands"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect::<Vec<_>>(),
            vec!["100.0000", "100.0000", "100.0000"]
        );
        assert_eq!(jia_prev["source"], "期初导入");
        let row_no = |party: &str| tpl_rows.iter().skip(1).position(|r| r[3] == party).unwrap() as i64 + 2;
        assert_eq!(jia_prev["row"].as_i64(), Some(row_no("甲公司")), "原行号随模板真实排序保留");
        assert_eq!(prow("1122", "乙公司")["balance"], "12.3456", "四位小数金额一致");
        assert_eq!(prow("1486", "丁公司")["balance"], "100.0000");
        // 预览只读：此时未保存任何分配
        assert!(crate::aging::input::allocations_raw(&c).unwrap().0.is_empty());
        // 用预览行保存并计算、发布、导出
        crate::aging::save_settings(&c, &json!({"save": true, "opening": preview["rows"]})).unwrap();
        let done = crate::aging::publish(
            &mut c,
            &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"}),
        )
        .unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        let bytes = export_bytes(&c, &json!({"resultId": rid}), None, &|| false).unwrap();
        let out_path = xl_path("闭环导出", "xlsx");
        std::fs::write(&out_path, &bytes).unwrap();
        let mut ox = open_workbook_auto(&out_path).unwrap();
        let names = ox.sheet_names();
        for want in [
            "账龄计算结果",
            "期末余额构成及账龄依据",
            "原账勾稽",
            "期初账龄表来源",
            "余额批次与核销来源",
            "原账科目核对",
            "参数说明",
        ] {
            assert!(names.contains(&want.to_string()), "缺少工作表 {want}：{names:?}");
        }
        // 该账套无任何序时账发生：无发生不造空表。
        assert!(!names.contains(&"原始凭证与科目".to_string()), "无发生不生成凭证表：{names:?}");
        assert!(!names.contains(&"处理与承接记录".to_string()), "无承接不生成记录表：{names:?}");
        let result = xl_rows(&ox.worksheet_range("账龄计算结果").unwrap());
        let head2: Vec<String> = result[0].iter().map(|s| s.trim().to_owned()).collect();
        let mut want_head = vec!["方向", "科目编码", "科目名称", "往来单位", "客商编码"]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        want_head.extend(labels.iter().cloned());
        want_head.push("负余额单列".into());
        want_head.extend(["期末余额", "其中期初带入", "备注"].into_iter().map(str::to_owned));
        assert_eq!(head2, want_head);
        let jia = result
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("甲公司"))
            .unwrap();
        // 起算日 01-01 至截止日 01-31 经过 30 天：期初指定档按区间顺延，与多个结果档相交取较老档。
        // 甲的 100/100/100 顺延后依次落第 2、3、3 档 → [0, 100, 200]，合计仍为 300。
        assert_eq!(jia[5], "0");
        assert_eq!(jia[6], "100");
        assert_eq!(jia[7], "200");
        assert_eq!(jia[8], "0");
        assert_eq!(jia[9], "300");
        let yi = result
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("乙公司"))
            .unwrap();
        assert_eq!(yi[5], "0");
        assert_eq!(yi[6], "12.3456", "导出回读四位小数精确");
        assert_eq!(yi[9], "12.3456");
        let ding = result
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1486") && r.get(3).map(String::as_str) == Some("丁公司"))
            .unwrap();
        assert_eq!(ding[5], "0");
        assert_eq!(ding[6], "0");
        assert_eq!(ding[7], "100");
        assert_eq!(ding[8], "0");
        assert_eq!(ding[9], "100");
        let src = xl_rows(&ox.worksheet_range("期初账龄表来源").unwrap());
        let jia_src = src.iter().find(|r| r.get(6).map(String::as_str) == Some("甲公司")).unwrap();
        assert_eq!(jia_src[0], "期初导入");
        assert_eq!(jia_src[1], import_path.file_name().unwrap().to_string_lossy());
        assert_eq!(jia_src[2], "期初账龄表");
        assert_eq!(jia_src[3], row_no("甲公司").to_string());
        let one = src.iter().find(|r| r.get(6).map(String::as_str) == Some("乙公司")).unwrap();
        assert_eq!(one[3], row_no("乙公司").to_string());
        let detail = xl_rows(&ox.worksheet_range("余额批次与核销来源").unwrap());
        let opening_detail = detail
            .iter()
            .find(|r| r.get(0).map(String::as_str) == Some("1122") && r.get(4).map(String::as_str) == Some("期初余额(0-100天)"))
            .expect("应有期初档批次");
        assert!(opening_detail[24].contains("期初导入"), "期初依据保留：{:?}", opening_detail[24]);
        assert!(opening_detail[24].contains("期初账龄表"), "期初依据行号来源：{:?}", opening_detail[24]);
    }

    // 14. 真实账套：导入预览严校验——金额、漏户、表头档位、日期、方向、重复都拒绝且不落库
    #[test]
    fn 生产入口_导入预览严校验() {
        let c = xl_template_book("严校验");
        crate::aging::save_settings(
            &c,
            &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-01-31", "limitsDays": [100, 200]}),
        )
        .unwrap();
        let labels = Buckets::from_limits(&[100, 200]).unwrap().labels();
        let mut head = vec!["起算日", "科目编码", "科目名称", "往来单位", "方向", "期初余额"]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        head.extend(labels);
        let mk = |rows: Vec<Vec<Cell>>, headers: Vec<String>| {
            let p = xl_path("严校验表", "xlsx");
            xl_write_table(&p, "期初账龄表", &headers, &rows);
            p
        };
        let row_sub = |date: &str, code: &str, name: &str, party: &str, dir: &str, bal: i64, bands: [i64; 3]| -> Vec<Cell> {
            vec![
                Cell::Text(date.into()),
                Cell::Text(code.into()),
                Cell::Text(name.into()),
                Cell::Text(party.into()),
                Cell::Text(dir.into()),
                Cell::Amount(bal),
                Cell::Amount(bands[0]),
                Cell::Amount(bands[1]),
                Cell::Amount(bands[2]),
            ]
        };
        let row = |date: &str, party: &str, dir: &str, bal: i64, bands: [i64; 3]| -> Vec<Cell> {
            row_sub(date, "1122", "应收账款", party, dir, bal, bands)
        };
        // 金额与日初不符
        let p = mk(
            vec![
                row("2025-01-01", "甲公司", "借", 3000000, [1000000, 1000000, 1000000]),
                row("2025-01-01", "乙公司", "借", 9000000, [9000000, 0, 0]),
                row_sub("2025-01-01", "1486", "合同资产", "丁公司", "借", 1000000, [0, 1000000, 0]),
            ],
            head.clone(),
        );
        let err = import_preview(&c, &json!({}), &p).unwrap_err().to_string();
        assert!(err.contains("第3行") && err.contains("余额"), "金额差异须定位到行：{err}");
        // 漏户
        let p = mk(
            vec![
                row("2025-01-01", "甲公司", "借", 3000000, [1000000, 1000000, 1000000]),
                row_sub("2025-01-01", "1486", "合同资产", "丁公司", "借", 1000000, [0, 1000000, 0]),
            ],
            head.clone(),
        );
        let err = import_preview(&c, &json!({}), &p).unwrap_err().to_string();
        assert!(err.contains("乙公司") && err.contains("不能只导入一部分"), "漏户须拒绝：{err}");
        // 档位规则与当前设置不符
        let mut bad_head = head.clone();
        bad_head[6] = "0–365天".into();
        let p = mk(vec![row("2025-01-01", "甲公司", "借", 3000000, [1000000, 1000000, 1000000])], bad_head);
        let err = import_preview(&c, &json!({}), &p).unwrap_err().to_string();
        assert!(err.contains("分档"), "档位不符须拒绝：{err}");
        // 起算日不符
        let p = mk(
            vec![
                row("2024-12-31", "甲公司", "借", 3000000, [1000000, 1000000, 1000000]),
                row("2024-12-31", "乙公司", "借", 123456, [123456, 0, 0]),
                row_sub("2024-12-31", "1486", "合同资产", "丁公司", "借", 1000000, [0, 1000000, 0]),
            ],
            head.clone(),
        );
        let err = import_preview(&c, &json!({}), &p).unwrap_err().to_string();
        assert!(err.contains("起算日"), "错日期须拒绝：{err}");
        // 方向不符
        let p = mk(
            vec![
                row("2025-01-01", "甲公司", "贷", 3000000, [1000000, 1000000, 1000000]),
                row("2025-01-01", "乙公司", "借", 123456, [123456, 0, 0]),
                row_sub("2025-01-01", "1486", "合同资产", "丁公司", "借", 1000000, [0, 1000000, 0]),
            ],
            head.clone(),
        );
        let err = import_preview(&c, &json!({}), &p).unwrap_err().to_string();
        assert!(err.contains("第2行") && err.contains("方向"), "错方向须定位到行：{err}");
        // 重复行（无客商编码区分）
        let p = mk(
            vec![
                row("2025-01-01", "甲公司", "借", 3000000, [1000000, 1000000, 1000000]),
                row("2025-01-01", "甲公司", "借", 3000000, [1000000, 1000000, 1000000]),
                row("2025-01-01", "乙公司", "借", 123456, [123456, 0, 0]),
                row_sub("2025-01-01", "1486", "合同资产", "丁公司", "借", 1000000, [0, 1000000, 0]),
            ],
            head,
        );
        let err = import_preview(&c, &json!({}), &p).unwrap_err().to_string();
        assert!(err.contains("重复"), "重复行须拒绝：{err}");
        // 校验失败全程预览只读：既有分配仍为空
        assert!(crate::aging::input::allocations_raw(&c).unwrap().0.is_empty());
    }

    // 15. 真实账套保存结果导出：结果编号校验、原账勾稽、对抵、原件凭证/原科目、默认与手工期初来源
    #[test]
    fn 生产入口_保存结果导出与凭证勾稽() {
        let mut c = xl_transfer_book("导出");
        crate::aging::save_settings(
            &c,
            &json!({
                "save": true,
                "startDate": "2025-01-01",
                "cutoffDate": "2025-01-31",
                "opening": [{
                    "code": "1122", "party": "甲公司", "dir": "借", "balance": "300.0000",
                    "bands": ["100.0000", "200.0000", "0.0000", "0.0000", "0.0000", "0.0000"],
                    "source": "手工"
                }]
            }),
        )
        .unwrap();
        let done = crate::aging::publish(
            &mut c,
            &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"}),
        )
        .unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        // 结果编号校验
        let err = export_bytes(&c, &json!({"resultId": "旧结果编号"}), None, &|| false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("不符"), "旧结果编号须拒绝：{err}");
        let err = export_bytes(&c, &json!({}), None, &|| false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("resultId") || err.contains("结果编号"), "缺编号须拒绝：{err}");
        let err = export_bytes(
            &c,
            &json!({"resultId": rid, "cutoffDate": "2025-02-01"}),
            None,
            &|| false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("未计算截止日"), "未计算截止日须拒绝：{err}");
        let err = export_bytes(&c, &json!({"resultId": rid}), None, &|| true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("取消"), "取消须中止：{err}");
        let bytes = export_bytes(
            &c,
            &json!({"jobId": "tab1", "resultId": rid, "cutoffDate": "2025-01-31"}),
            None,
            &|| false,
        )
        .unwrap();
        let out_path = xl_path("保存导出", "xlsx");
        std::fs::write(&out_path, &bytes).unwrap();
        let mut x = open_workbook_auto(&out_path).unwrap();
        let names = x.sheet_names();
        for want in [
            "账龄计算结果",
            "期末余额构成及账龄依据",
            "原账勾稽",
            "期初账龄表来源",
            "处理与承接记录",
            "对抵记录",
            "余额批次与核销来源",
            "原始凭证与科目",
            "原账科目核对",
            "参数说明",
        ] {
            assert!(names.contains(&want.to_string()), "缺少工作表 {want}：{names:?}");
        }
        // 真实转户分录生成承接记录（已承接），并非空表。
        let trows = xl_rows(&x.worksheet_range("处理与承接记录").unwrap());
        assert!(
            trows.iter().skip(1).any(|r| r.get(1).map(String::as_str) == Some(crate::aging::flow::CROSS_UNIT)
                && r.get(6).map(String::as_str) == Some("20")
                && r.get(9).map(String::as_str) == Some("已承接")),
            "须含已承接的跨单位转移记录：{trows:?}"
        );
        // 原账勾稽：对抵前 1486 100、2204 30 均勾稽平，差异列全为 0
        let checks = xl_rows(&x.worksheet_range("原账勾稽").unwrap());
        let data_checks: Vec<&Vec<String>> = checks
            .iter()
            .skip(1)
            .filter(|r| !r[0].starts_with("本页"))
            .collect();
        assert!(!data_checks.is_empty());
        for r in &data_checks {
            assert_eq!(r.get(9).map(String::as_str), Some("0"), "勾稽差异须为 0：{r:?}");
        }
        assert!(data_checks.iter().any(|r| r[0] == "2204" && r[8] == "30"), "对抵前原账含合同负债：{data_checks:?}");
        assert!(data_checks.iter().any(|r| r[0] == "1486" && r[8] == "100"), "对抵前原账含合同资产：{data_checks:?}");
        // 结果页：对抵后 1486 丁公司 70（100-30）
        let result = xl_rows(&x.worksheet_range("账龄计算结果").unwrap());
        let ding = result
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1486") && r.get(3).map(String::as_str) == Some("丁公司"))
            .expect("对抵后合同资产丁公司");
        assert_eq!(ding[11], "0", "负余额单列");
        assert_eq!(ding[12], "70");
        let offs = xl_rows(&x.worksheet_range("对抵记录").unwrap());
        assert!(offs.iter().any(|r| r.get(1).map(String::as_str) == Some("丁公司")
            && r.get(4).map(String::as_str) == Some("30")
            && r.get(5).map(String::as_str) == Some("70")), "对抵记录：{offs:?}");
        // 期初来源：默认起算与手工指定都在
        let src = xl_rows(&x.worksheet_range("期初账龄表来源").unwrap());
        let jia = src.iter().find(|r| r.get(6).map(String::as_str) == Some("甲公司")).unwrap();
        assert_eq!(jia[0], "手工指定");
        let ding_src = src.iter().find(|r| r.get(6).map(String::as_str) == Some("丁公司")).unwrap();
        assert_eq!(ding_src[0], "默认起算");
        assert_eq!(ding_src[9], "100");
        // 余额批次与核销来源：原始科目 112201、凭证字号/唯一键/摘要、期初依据
        let detail = xl_rows(&x.worksheet_range("余额批次与核销来源").unwrap());
        let v2 = detail
            .iter()
            .find(|r| r.get(0).map(String::as_str) == Some("1122")
                && r.get(3).map(String::as_str) == Some("借")
                && r.get(4).map(String::as_str) == Some("2025-01-25"))
            .expect("1月25日凭证批次");
        assert_eq!(v2[10], "112201", "原科目编码");
        assert_eq!(v2[11], "应收账款—A", "原科目名称");
        assert_eq!(v2[12], "记");
        assert_eq!(v2[13], "2");
        assert!(!v2[14].is_empty(), "凭证唯一键");
        assert_eq!(v2[15], "赊销");
        assert_eq!(v2[16], "20", "原借方发生额");
        assert!(v2[24].contains("手工指定"), "期初依据：{:?}", v2[24]);
        let open_detail = detail
            .iter()
            .find(|r| r.get(0).map(String::as_str) == Some("1122")
                && r.get(2).map(String::as_str) == Some("甲公司")
                && r.get(4).map(String::as_str).is_some_and(|s| s.starts_with("期初余额")))
            .expect("期初批次");
        assert!(open_detail[24].contains("手工指定"), "期初来源类别：{:?}", open_detail[24]);
        assert_eq!(&open_detail[10..12], ["112201", "应收账款—A"]);
        let proof = xl_rows(&x.worksheet_range("期末余额构成及账龄依据").unwrap());
        let op = proof.iter().find(|row| row[0] == "1122" && row[2] == "甲公司"
            && row[3].starts_with("期初余额")).expect("按批次回查期初原码");
        assert_eq!(&op[9..11], ["112201", "应收账款—A"]);
        // 原始凭证与科目索引保留原件行
        let raw = xl_rows(&x.worksheet_range("原始凭证与科目").unwrap());
        assert!(raw.iter().any(|r| r.get(4).map(String::as_str) == Some("112201")
            && r.get(5).map(String::as_str) == Some("应收账款—A")
            && r.get(6).map(String::as_str) == Some("赊销")
            && r.get(7).map(String::as_str) == Some("20")), "原始凭证明细：{raw:?}");
        // 参数说明：正式结果且预览/试算分开
        let kv = xl_kv(&x.worksheet_range("参数说明").unwrap());
        assert_eq!(kv.get("导出性质").map(String::as_str), Some("正式结果"));
        assert_eq!(kv.get("试算标记").map(String::as_str), Some("否"));
        assert_eq!(kv.get("预览标记").map(String::as_str), Some("否"));
        assert_eq!(kv.get("结果编号").map(String::as_str), Some(rid.as_str()));
    }

    // 16. 试算导出：仅用 calculate 完整载荷、绝不自动试算；试算与预览两个标记同时保留
    #[test]
    fn 生产入口_试算导出与预览标记分开() {
        let mut c = xl_full_book("试算");
        let a = json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"});
        let trial = crate::aging::calculate(&c, &a).unwrap();
        assert_eq!(trial["trial"], true);
        let tid = trial["resultId"].as_str().unwrap().to_owned();
        assert!(crate::aging::store::read_header(&c).unwrap().is_none(), "试算不得写回保存结果");
        // 非试算载荷（缺 trial 标识）拒绝
        let mut fake = trial.clone();
        fake.as_object_mut().unwrap().remove("trial");
        let err = export_bytes(&c, &json!({}), Some(&fake), &|| false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("trial") || err.contains("试算"), "缺 trial 标识须拒绝：{err}");
        // 错误结果编号拒绝
        let err = export_bytes(&c, &json!({"resultId": "错编号"}), Some(&trial), &|| false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("不符"), "试算编号不符须拒绝：{err}");
        // 正常试算导出
        let bytes = export_bytes(&c, &json!({"resultId": tid}), Some(&trial), &|| false).unwrap();
        let p = xl_path("试算导出", "xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut x = open_workbook_auto(&p).unwrap();
        let kv = xl_kv(&x.worksheet_range("参数说明").unwrap());
        assert!(kv.get("导出性质").unwrap().contains("临时试算") && kv.get("导出性质").unwrap().contains("未写回"));
        assert_eq!(kv.get("试算标记").map(String::as_str), Some("是（临时试算，未写回）"));
        assert_eq!(kv.get("预览标记").map(String::as_str), Some("否"));
        // 试算仍不写库，不自动试算成已保存结果
        assert!(crate::aging::store::read_header(&c).unwrap().is_none());
        // 试算同时有未核实事项：试算与预览两个标记都保留，导出仍为临时试算
        let mut with_pending = trial.clone();
        with_pending["pending"] = json!([{
            "id": "往来:1", "reason": "转移证据不足", "rows": [1],
            "keys": [["1122", "甲公司"]], "amount": 10000
        }]);
        with_pending["header"]["preview"] = json!(false);
        let bytes = export_bytes(&c, &json!({}), Some(&with_pending), &|| false).unwrap();
        let p2 = xl_path("试算预览导出", "xlsx");
        std::fs::write(&p2, &bytes).unwrap();
        let mut x2 = open_workbook_auto(&p2).unwrap();
        let kv2 = xl_kv(&x2.worksheet_range("参数说明").unwrap());
        let nature = kv2.get("导出性质").unwrap();
        assert!(nature.contains("临时试算") && nature.contains("未写回"), "保留试算标记：{nature}");
        assert!(nature.contains("预览稿"), "同时保留预览标记：{nature}");
        assert_eq!(kv2.get("试算标记").map(String::as_str), Some("是（临时试算，未写回）"));
        assert_eq!(kv2.get("预览标记").map(String::as_str), Some("是（存在未核实事项）"));
        let notes: Vec<String> = xl_rows(&x2.worksheet_range("参数说明").unwrap())
            .into_iter()
            .filter(|r| r.first().map(String::as_str) == Some("未核实事项"))
            .map(|r| r[1].clone())
            .collect();
        assert!(notes.iter().any(|n| n.contains("转移证据不足")), "待核实事项须列入说明：{notes:?}");
        assert!(crate::aging::store::read_header(&c).unwrap().is_none());
    }

    // 17. 多截止日：每个截止日独立结果表与明细页，各期引用该期表头；试算多截止日同样适用
    #[test]
    fn 生产入口_多截止日每期独立表头() {
        let mut c = xl_full_book("多截止日");
        let done = crate::aging::publish(
            &mut c,
            &json!({"startDate": "2025-01-01", "cutoffDates": ["2025-01-20", "2025-01-31"]}),
        )
        .unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        let err = export_bytes(
            &c,
            &json!({"resultId": rid, "cutoffDate": "2025-02-01"}),
            None,
            &|| false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("未计算截止日"), "未计算日期须拒绝：{err}");
        // 指定其中一期导出仍覆盖整本多期结果
        let bytes = export_bytes(
            &c,
            &json!({"resultId": rid, "cutoffDate": "2025-01-20"}),
            None,
            &|| false,
        )
        .unwrap();
        let p = xl_path("多期导出", "xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut x = open_workbook_auto(&p).unwrap();
        let names = x.sheet_names();
        for want in [
            "账龄计算结果",
            "账龄计算结果(2025-01-31)",
            "期末余额构成及账龄依据(2025-01-20)",
            "期末余额构成及账龄依据(2025-01-31)",
            "原账勾稽(2025-01-20)",
            "原账勾稽(2025-01-31)",
            "余额批次与核销来源(2025-01-20)",
            "余额批次与核销来源(2025-01-31)",
            "原始凭证与科目(2025-01-20)",
            "原始凭证与科目(2025-01-31)",
        ] {
            assert!(names.contains(&want.to_string()), "多期缺少工作表 {want}：{names:?}");
        }
        let first = xl_rows(&x.worksheet_range("账龄计算结果").unwrap());
        let second = xl_rows(&x.worksheet_range("账龄计算结果(2025-01-31)").unwrap());
        let jia1 = first
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("甲公司"))
            .unwrap();
        let jia2 = second
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("甲公司"))
            .unwrap();
        assert_eq!(jia1[11], "0", "负余额单列");
        assert_eq!(jia1[12], "350", "1月20日只含1月10日发生");
        assert_eq!(jia2[12], "370", "1月31日含两笔发生");
        // 每期勾稽表都引用该期计算（均为0差异）
        for name in ["原账勾稽(2025-01-20)", "原账勾稽(2025-01-31)"] {
            let rows = xl_rows(&x.worksheet_range(name).unwrap());
            for r in rows.iter().skip(1).filter(|r| !r[0].starts_with("本页")) {
                assert_eq!(r.get(9).map(String::as_str), Some("0"), "{name} 差异须为0：{r:?}");
            }
        }
        let kv = xl_kv(&x.worksheet_range("参数说明").unwrap());
        let notes: Vec<String> = xl_rows(&x.worksheet_range("参数说明").unwrap())
            .into_iter()
            .filter(|r| r.len() >= 2 && r[0] == "说明事项")
            .map(|r| r[1].clone())
            .collect();
        assert!(
            notes.iter().any(|n| n.contains("多截止日")
                && n.contains("账龄计算结果对应截止日 2025-01-20")
                && n.contains("账龄计算结果(2025-01-31)对应截止日 2025-01-31")),
            "参数说明须逐期列明结果页与截止日对应：{notes:?}"
        );
        assert_eq!(kv.get("结果编号").map(String::as_str), Some(rid.as_str()));
        assert_eq!(kv.get("起算日").map(String::as_str), Some("2025-01-01"));
        assert_eq!(kv.get("截止日").map(String::as_str), Some("2025-01-20"), "参数说明截止日对应首张结果页账龄计算结果");
        // 试算多截止日同样每期独立表
        let trial = crate::aging::calculate(
            &c,
            &json!({"startDate": "2025-01-01", "cutoffDates": ["2025-01-20", "2025-01-31"]}),
        )
        .unwrap();
        let tbytes = export_bytes(&c, &json!({}), Some(&trial), &|| false).unwrap();
        let tp = xl_path("多期试算导出", "xlsx");
        std::fs::write(&tp, &tbytes).unwrap();
        let mut tx = open_workbook_auto(&tp).unwrap();
        let tnames = tx.sheet_names();
        assert!(tnames.contains(&"账龄计算结果".to_string()), "{tnames:?}");
        assert!(tnames.contains(&"账龄计算结果(2025-01-31)".to_string()), "多期试算须每期一张：{tnames:?}");
        let tsecond = xl_rows(&tx.worksheet_range("账龄计算结果(2025-01-31)").unwrap());
        let tjia2 = tsecond
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("甲公司"))
            .unwrap();
        assert_eq!(tjia2[12], "370");
        let tkv = xl_kv(&tx.worksheet_range("参数说明").unwrap());
        assert!(tkv.get("导出性质").unwrap().contains("临时试算"));
        assert_eq!(tkv.get("截止日").map(String::as_str), Some("2025-01-20"), "试算多截止日参数截止日同样对应首张结果页");
    }

    // 18. 同名异编码两户与多末级同户：模板预填真实身份、预览回传客商编码、保存发布导出回读
    #[test]
    fn 生产入口_同名异编码与多末级同户() {
        let mut c = xl_book("同名多末级");
        xl_import(
            &mut c,
            vec![
                xl_sheet(
                    "科目余额表",
                    "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n\
                     202501,1122,应收账款,100,,,100\n\
                     202501,1123,预付账款,50,,,50\n\
                     202501,112301,预付账款—A,30,,,30\n\
                     202501,112302,预付账款—B,20,,,20",
                ),
                xl_sheet(
                    "辅助余额",
                    "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n\
                     202501,1122,应收账款,01 甲,60,,,60\n\
                     202501,1122,应收账款,02 甲,40,,,40\n\
                     202501,112301,预付账款—A,乙,30,,,30\n\
                     202501,112302,预付账款—B,乙,20,,,20",
                ),
            ],
        );
        crate::aging::save_settings(
            &c,
            &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-01-31", "limitsDays": [100, 200]}),
        )
        .unwrap();
        let labels = Buckets::from_limits(&[100, 200]).unwrap().labels();
        let mut head: Vec<String> = ["起算日", "科目编码", "科目名称", "往来单位", "方向", "期初余额"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        head.extend(labels.clone());
        head.push("客商编码".into());
        let tpl = template_bytes(&c, &json!({"withPartyKey": true})).unwrap();
        let tpl_path = xl_path("同名模板", "xlsx");
        std::fs::write(&tpl_path, &tpl).unwrap();
        let mut x = open_workbook_auto(&tpl_path).unwrap();
        let tpl_rows = xl_rows(&x.worksheet_range("期初账龄表").unwrap());
        assert_eq!(tpl_rows[0], head, "模板带客商编码列");
        assert_eq!(tpl_rows.len(), 4, "两户同名异编码 + 同户两末级合并为一户");
        let find_tpl = |code: &str, party: &str| -> &Vec<String> {
            tpl_rows
                .iter()
                .skip(1)
                .find(|r| r[1] == code && r[3] == party)
                .unwrap_or_else(|| panic!("模板缺少 {code} {party}：{tpl_rows:?}"))
        };
        let r01 = find_tpl("1122", "01 甲");
        let r02 = find_tpl("1122", "02 甲");
        let ryi = find_tpl("1123", "乙");
        assert_eq!(r01[5], "60");
        assert_eq!(r02[5], "40");
        assert_eq!(ryi[5], "50", "112301 与 112302 同户两末级合并为一条期初");
        assert_eq!(r01[9], "2025:客户:01 甲");
        assert_eq!(r02[9], "2025:客户:02 甲");
        assert_eq!(ryi[9], "2025:客户:乙");
        assert_ne!(r01[9], r02[9], "同名异编码身份不同");
        let mut import_rows: Vec<Vec<Cell>> = Vec::new();
        for r in tpl_rows.iter().skip(1) {
            let bands: Vec<i64> = match (r[1].as_str(), r[3].as_str()) {
                ("1122", "01 甲") => vec![600000, 0, 0],
                ("1122", "02 甲") => vec![400000, 0, 0],
                ("1123", "乙") => vec![500000, 0, 0],
                other => panic!("意外模板行 {other:?} {r:?}"),
            };
            let mut cells = vec![
                Cell::Text(r[0].clone()),
                Cell::Text(r[1].clone()),
                Cell::Text(r[2].clone()),
                Cell::Text(r[3].clone()),
                Cell::Text(r[4].clone()),
                Cell::Amount(money::parse(&r[5]).unwrap()),
            ];
            cells.extend(bands.into_iter().map(Cell::Amount));
            cells.push(Cell::Text(r[9].clone()));
            import_rows.push(cells);
        }
        let import_path = xl_path("同名导入", "xlsx");
        xl_write_table(&import_path, "期初账龄表", &head, &import_rows);
        let preview = import_preview(&c, &json!({}), &import_path).unwrap();
        assert_eq!(preview["issues"].as_array().unwrap().len(), 0);
        let pv = preview["rows"].as_array().unwrap();
        assert_eq!(pv.len(), 3);
        let pfind = |code: &str, party: &str| -> &serde_json::Value {
            pv.iter()
                .find(|r| r["code"] == code && r["party"] == party)
                .unwrap_or_else(|| panic!("预览缺少 {code} {party}：{pv:?}"))
        };
        assert_eq!(pfind("1122", "01 甲")["partyKey"], "2025:客户:01 甲");
        assert_eq!(pfind("1122", "02 甲")["partyKey"], "2025:客户:02 甲");
        assert_eq!(pfind("1123", "乙")["partyKey"], "2025:客户:乙");
        assert_eq!(pfind("1123", "乙")["balance"], "50.0000");
        crate::aging::save_settings(&c, &json!({"save": true, "opening": preview["rows"]})).unwrap();
        let done = crate::aging::publish(
            &mut c,
            &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"}),
        )
        .unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        let bytes = export_bytes(&c, &json!({"resultId": rid}), None, &|| false).unwrap();
        let out_path = xl_path("同名导出", "xlsx");
        std::fs::write(&out_path, &bytes).unwrap();
        let mut ox = open_workbook_auto(&out_path).unwrap();
        let res = xl_rows(&ox.worksheet_range("账龄计算结果").unwrap());
        let find_res = |code: &str, party: &str| -> &Vec<String> {
            res.iter()
                .find(|r| r.get(1).map(String::as_str) == Some(code) && r.get(3).map(String::as_str) == Some(party))
                .unwrap_or_else(|| panic!("结果缺少 {code} {party}：{res:?}"))
        };
        let a01 = find_res("1122", "01 甲");
        let a02 = find_res("1122", "02 甲");
        let ayi = find_res("1123", "乙");
        assert_eq!(a01[9], "60");
        assert_eq!(a02[9], "40");
        assert_eq!(ayi[9], "50");
        assert_eq!(a01[4], "2025:客户:01 甲");
        assert_eq!(a02[4], "2025:客户:02 甲");
        assert_eq!(ayi[4], "2025:客户:乙");
        let src = xl_rows(&ox.worksheet_range("期初账龄表来源").unwrap());
        let sfind = |party: &str| -> &Vec<String> {
            src.iter()
                .skip(1)
                .find(|r| r.get(6).map(String::as_str) == Some(party))
                .unwrap_or_else(|| panic!("来源缺少 {party}：{src:?}"))
        };
        assert_eq!(sfind("01 甲")[7], "2025:客户:01 甲");
        assert_eq!(sfind("02 甲")[7], "2025:客户:02 甲");
        assert_eq!(sfind("乙")[7], "2025:客户:乙");
    }

    // 19. 甲借乙贷控制数方向口径 + 真实负余额万分之一精度导出回读
    #[test]
    fn 生产入口_甲借乙贷控制数与负余额精度() {
        let mut c = xl_book("借贷负余额");
        xl_import(
            &mut c,
            vec![
                xl_sheet(
                    "科目余额表",
                    "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
                     202501,1122,应收账款,250,100,12.3456,337.6544",
                ),
                xl_sheet(
                    "辅助余额",
                    "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额
                     202501,1122,应收账款,甲公司,300,,,300
                     202501,1122,应收账款,乙公司,-50,,,-50
                     202501,1122,应收账款,丙公司,0,100,12.3456,87.6544",
                ),
                xl_sheet(
                    "序时账",
                    "期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户
                     202501,2025-01-10,记,1,1001,银行存款,收款,12.3456,,
                     202501,2025-01-10,记,1,1122,应收账款,收款,,12.3456,丙公司
                     202501,2025-01-20,记,2,1122,应收账款,赊销,100,,丙公司
                     202501,2025-01-20,记,2,6001,主营业务收入,销售,,100,",
                ),
            ],
        );
        crate::aging::save_settings(
            &c,
            &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-01-31", "limitsDays": [100, 200]}),
        )
        .unwrap();
        let labels = Buckets::from_limits(&[100, 200]).unwrap().labels();
        let mut head: Vec<String> = ["起算日", "科目编码", "科目名称", "往来单位", "方向", "期初余额"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        head.extend(labels.clone());
        let tpl = template_bytes(&c, &json!({})).unwrap();
        let tpl_path = xl_path("借贷模板", "xlsx");
        std::fs::write(&tpl_path, &tpl).unwrap();
        let mut x = open_workbook_auto(&tpl_path).unwrap();
        let tpl_rows = xl_rows(&x.worksheet_range("期初账龄表").unwrap());
        assert_eq!(tpl_rows.len(), 3, "期初有余额两户（甲借、乙贷），丙户期初为零不进模板");
        let mut import_rows: Vec<Vec<Cell>> = Vec::new();
        for r in tpl_rows.iter().skip(1) {
            let bands: Vec<i64> = match r[3].as_str() {
                "甲公司" => vec![3000000, 0, 0],
                "乙公司" => vec![500000, 0, 0],
                other => panic!("意外模板往来单位 {other:?}"),
            };
            if r[3] == "甲公司" {
                assert_eq!(r[4], "借");
            } else {
                assert_eq!(r[4], "贷");
            }
            let mut cells = vec![
                Cell::Text(r[0].clone()),
                Cell::Text(r[1].clone()),
                Cell::Text(r[2].clone()),
                Cell::Text(r[3].clone()),
                Cell::Text(r[4].clone()),
                Cell::Amount(money::parse(&r[5]).unwrap()),
            ];
            cells.extend(bands.into_iter().map(Cell::Amount));
            import_rows.push(cells);
        }
        let import_path = xl_path("借贷导入", "xlsx");
        xl_write_table(&import_path, "期初账龄表", &head, &import_rows);
        let preview = import_preview(&c, &json!({}), &import_path).unwrap();
        assert_eq!(preview["issues"].as_array().unwrap().len(), 0, "甲借乙贷按真实方向控制数整表应通过");
        let pv = preview["rows"].as_array().unwrap();
        assert_eq!(pv.len(), 2);
        let pr = |party: &str| -> &serde_json::Value {
            pv.iter().find(|r| r["party"] == party).unwrap()
        };
        assert_eq!(pr("甲公司")["dir"], "借");
        assert_eq!(pr("乙公司")["dir"], "贷");
        crate::aging::save_settings(&c, &json!({"save": true, "opening": preview["rows"]})).unwrap();
        let done = crate::aging::publish(
            &mut c,
            &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"}),
        )
        .unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        let bytes = export_bytes(&c, &json!({"resultId": rid}), None, &|| false).unwrap();
        let out_path = xl_path("借贷导出", "xlsx");
        std::fs::write(&out_path, &bytes).unwrap();
        let mut ox = open_workbook_auto(&out_path).unwrap();
        assert!(ox.sheet_names().contains(&"重分类记录".to_string()), "乙公司贷余50重分类");
        let res = xl_rows(&ox.worksheet_range("账龄计算结果").unwrap());
        let jia = res
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("甲公司"))
            .unwrap_or_else(|| panic!("甲行：{res:?}"));
        assert_eq!(jia[9], "300");
        let yi = res
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("2203") && r.get(3).map(String::as_str) == Some("乙公司"))
            .unwrap_or_else(|| panic!("乙重分类行：{res:?}"));
        assert_eq!(yi[9], "50");
        let bing = res
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("丙公司"))
            .unwrap_or_else(|| panic!("丙公司行：{res:?}"));
        assert_eq!(bing[9], "87.6544", "丙公司期末=100-12.3456");
        let kv = xl_kv(&ox.worksheet_range("参数说明").unwrap());
        assert_eq!(kv.get("导出性质").map(String::as_str), Some("正式结果"));
    }

    // 19b. 真实应收票据贷方余额保留负余额单列（万分之一精度），不被对抵或空表过滤吞掉
    #[test]
    fn 生产入口_真实负余额单列精度回读() {
        let mut c = xl_book("真实负余额");
        xl_import(
            &mut c,
            vec![
                xl_sheet(
                    "科目余额表",
                    "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额
                     202501,1121,应收票据,-0.0050,,,-0.0050",
                ),
                xl_sheet(
                    "辅助余额",
                    "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额
                     202501,1121,应收票据,甲公司,-0.0050,,,-0.0050",
                ),
            ],
        );
        crate::aging::save_settings(
            &c,
            &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-01-31", "limitsDays": [100, 200], "includeBills": true}),
        )
        .unwrap();
        let done = crate::aging::publish(
            &mut c,
            &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31", "includeBills": true}),
        )
        .unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        let bytes = export_bytes(&c, &json!({"resultId": rid}), None, &|| false).unwrap();
        let p = xl_path("真实负余额导出", "xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut x = open_workbook_auto(&p).unwrap();
        let res = xl_rows(&x.worksheet_range("账龄计算结果").unwrap());
        let row = res
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1121") && r.get(3).map(String::as_str) == Some("甲公司"))
            .unwrap_or_else(|| panic!("应收票据负余额行：{res:?}"));
        assert_eq!(row[5], "0");
        assert_eq!(row[6], "0");
        assert_eq!(row[7], "0");
        assert_eq!(row[8], "-0.005", "负余额单列真实回读精确到万分之一（去末尾零）");
        assert_eq!(row[9], "-0.005", "期末余额等于负余额单列");
        let ev = xl_rows(&x.worksheet_range("期末余额构成及账龄依据").unwrap());
        assert!(ev.iter().skip(1).any(|r| r.iter().any(|c| c == "负余额单列") && r.iter().any(|c| c == "-0.005")), "证据页标负余额：{ev:?}");
    }

    // 20. 试算导出校验本次期初分配快照、输入修订号与原账导入历史，防来源错配
    #[test]
    fn 生产入口_试算快照来源与时效防错配() {
        let mut c = xl_full_book("试算防错配");
        crate::aging::save_settings(
            &c,
            &json!({
                "save": true,
                "startDate": "2025-01-01",
                "cutoffDate": "2025-01-31",
                "limitsDays": [100, 200],
                "opening": [{
                    "code": "1122", "party": "甲公司", "dir": "借", "balance": "300.0000",
                    "bands": ["100.0000", "200.0000", "0.0000"], "source": "手工"
                }]
            }),
        )
        .unwrap();
        let trial = crate::aging::calculate(
            &c,
            &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"}),
        )
        .unwrap();
        let allocs = trial["openingAllocations"].as_array().expect("试算载荷须带本次期初分配快照");
        assert_eq!(allocs.len(), 1);
        assert_eq!(allocs[0]["buckets"], json!([1000000, 2000000, 0]));
        let bytes = export_bytes(&c, &json!({}), Some(&trial), &|| false).unwrap();
        let p = xl_path("试算来源快照", "xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut x = open_workbook_auto(&p).unwrap();
        let src = xl_rows(&x.worksheet_range("期初账龄表来源").unwrap());
        let jia = src
            .iter()
            .skip(1)
            .find(|r| r.get(6).map(String::as_str) == Some("甲公司"))
            .unwrap();
        assert_eq!(jia[0], "手工指定");
        assert_eq!(jia[10], "100", "来源分档取本次试算快照");
        assert_eq!(jia[11], "200");
        assert_eq!(jia[12], "0");
        // 缺快照拒绝
        let mut missing = trial.clone();
        missing.as_object_mut().unwrap().remove("openingAllocations");
        let err = export_bytes(&c, &json!({}), Some(&missing), &|| false).unwrap_err().to_string();
        assert!(err.contains("期初分配快照"), "缺本次快照须拒绝：{err}");
        // 快照与当前分户金额不符拒绝
        let mut bad_alloc = trial.clone();
        bad_alloc["openingAllocations"][0]["buckets"] = json!([1000000, 0, 0]);
        let err = export_bytes(&c, &json!({}), Some(&bad_alloc), &|| false).unwrap_err().to_string();
        assert!(err.contains("试算期初分配") && err.contains("分档合计"), "快照错配须拒绝：{err}");
        // 输入修订号变化拒绝
        let mut stale_rev = trial.clone();
        let rev = stale_rev["header"]["inputRevision"].as_i64().unwrap();
        stale_rev["header"]["inputRevision"] = json!(rev + 1);
        let err = export_bytes(&c, &json!({}), Some(&stale_rev), &|| false).unwrap_err().to_string();
        assert!(err.contains("账龄输入已变化"), "修订号变化须拒绝：{err}");
        // 导入历史变化拒绝
        let mut stale_hist = trial.clone();
        let hist = stale_hist["header"]["importHistory"].as_i64().unwrap();
        stale_hist["header"]["importHistory"] = json!(hist + 1);
        let err = export_bytes(&c, &json!({}), Some(&stale_hist), &|| false).unwrap_err().to_string();
        assert!(err.contains("导入历史已变化"), "导入历史变化须拒绝：{err}");
    }

    // 21. 核查阻断项即使待核实为空也必须标记预览（正式与试算分别验证）
    #[test]
    fn 生产入口_阻断项预览不被空待核实覆盖() {
        let mut c = xl_template_book("阻断预览");
        crate::aging::save_settings(
            &c,
            &json!({
                "save": true,
                "startDate": "2025-01-01",
                "cutoffDate": "2025-01-31",
                "limitsDays": [100, 200],
                "opening": [{
                    "code": "1122", "party": "甲公司", "dir": "借", "balance": "300.0000",
                    "bands": ["100.0000", "200.0000", "0.0000"], "source": "手工"
                }]
            }),
        )
        .unwrap();
        let over = json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31", "limitsDays": [90, 180]});
        // 正式发布：条件与期初分配保存时不同 → 阻断项，无待核实
        let done = crate::aging::publish(&mut c, &over).unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        let sec = crate::aging::store::read_section(&c, "2025-01-31").unwrap();
        assert!(sec.pending.is_empty(), "本场景无待核实项：{:?}", sec.pending);
        assert!(
            !crate::aging::payload_blockers(&sec).is_empty(),
            "须有期初分配未套用阻断：{:?}",
            sec.reconcile
        );
        let hdr = crate::aging::store::read_header(&c).unwrap().unwrap();
        assert!(hdr.preview, "阻断项存在时结果头须为预览");
        let bytes = export_bytes(&c, &json!({"resultId": rid}), None, &|| false).unwrap();
        let p = xl_path("阻断正式导出", "xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut x = open_workbook_auto(&p).unwrap();
        let kv = xl_kv(&x.worksheet_range("参数说明").unwrap());
        assert!(kv["导出范围"].contains("全部截止日"));
        assert!(kv["核对差异"].contains("待核查"), "阻断预览不能显示核对无差异");
        assert!(kv.get("导出性质").unwrap().contains("预览稿"), "阻断项须标预览：{kv:?}");
        assert_eq!(kv.get("预览标记").map(String::as_str), Some("是（存在未核实事项）"));
        assert_eq!(kv.get("试算标记").map(String::as_str), Some("否"));
        // 试算：同样不得被 pending 空覆盖阻断
        let trial = crate::aging::calculate(&c, &over).unwrap();
        let tp = trial["pending"].as_array().map(Vec::len).unwrap_or(0);
        assert_eq!(tp, 0, "试算载荷待核实为空：{}", trial["pending"]);
        let tbytes = export_bytes(&c, &json!({}), Some(&trial), &|| false).unwrap();
        let p2 = xl_path("阻断试算导出", "xlsx");
        std::fs::write(&p2, &tbytes).unwrap();
        let mut tx = open_workbook_auto(&p2).unwrap();
        let tkv = xl_kv(&tx.worksheet_range("参数说明").unwrap());
        assert!(tkv.get("导出性质").unwrap().contains("临时试算"));
        assert!(tkv.get("导出性质").unwrap().contains("预览稿"), "试算阻断同样标预览：{tkv:?}");
        assert_eq!(tkv.get("预览标记").map(String::as_str), Some("是（存在未核实事项）"));
        assert_eq!(tkv.get("试算标记").map(String::as_str), Some("是（临时试算，未写回）"));
    }

    // 22. 补正：客商编码与户名交叉、等价客商编码重复定位拒绝；不同末级科目真实归并允许
    #[test]
    fn 补正_身份交叉与等义编码重复拒绝() {
        let b = Buckets::from_limits(&[100, 200]).unwrap();
        let labels = b.labels();
        let mut head = base_headers(&labels);
        head.push("客商编码".into());
        let row = |code: &str, sname: &str, party: &str, bal: i64, key: &str| -> Vec<Cell> {
            vec![
                Cell::Text(D2025.to_owned()),
                Cell::Text(code.to_owned()),
                Cell::Text(sname.to_owned()),
                Cell::Text(party.to_owned()),
                Cell::Text("借".to_owned()),
                Cell::Amount(bal),
                Cell::Amount(bal),
                Cell::Amount(0),
                Cell::Amount(0),
                Cell::Text(key.to_owned()),
            ]
        };
        // 等价编码写法（完整写法 vs 去年份前缀）同科目、单位、方向重复 → 读入即定位拒绝
        let path = xl_path("等价重复", "xlsx");
        xl_write_table(
            &path,
            "期初账龄表",
            &head,
            &[
                row("1122", "应收账款", "甲公司", 100_0000, "2025:客户:甲"),
                row("1122", "应收账款", "甲公司", 100_0000, "客户:甲"),
            ],
        );
        let err = read_opening(&path, &b, None).unwrap_err().to_string();
        assert!(err.contains("重复") && err.contains("第3行") && err.contains("第2行"), "等价编码重复须定位：{err}");
        // 编码与户名交叉错位：A2 是乙公司，行却填往来单位甲公司 → 定位拒绝
        let path2 = xl_path("户名交叉", "xlsx");
        xl_write_table(
            &path2,
            "期初账龄表",
            &head,
            &[row("1122", "应收账款", "甲公司", 100_0000, "A2")],
        );
        let imp = read_opening(&path2, &b, None).unwrap();
        let id = |key: &str, name: &str, bal: i64| IdentityBalance {
            subject_code: "1122".into(),
            subject_name: "应收账款".into(),
            party_key: key.into(),
            party_name: name.into(),
            direction: Direction::Debit,
            balance: bal,
        };
        let expect = OpeningExpectation {
            identities: vec![id("A1", "甲公司", 100_0000), id("A2", "乙公司", 100_0000)],
            controls: vec![],
        };
        let err = match_opening(&imp, &expect).unwrap_err().to_string();
        assert!(
            err.contains("第2行") && err.contains("不一致") && err.contains("乙公司") && err.contains("甲公司"),
            "编码与户名交叉须定位拒绝：{err}"
        );
        // 不同原始末级码归到同户同身份允许真实归并（112201/112202 同户同客户）
        let mkrow = |code: &str, name: &str, key: &str, bal: i64, line: usize| OpeningRow {
            start_date: d(D2025),
            subject_code: code.into(),
            subject_name: name.into(),
            party_name: "甲公司".into(),
            party_key: key.into(),
            direction: Direction::Debit,
            balance: bal,
            amounts: vec![bal, 0, 0],
            source: OpeningSource {
                kind: "期初导入".into(),
                file: "x.xlsx".into(),
                sheet: "期初账龄表".into(),
                line,
            },
            extra: false,
        };
        let expect2 = OpeningExpectation {
            identities: vec![id("2025:客户:甲", "甲公司", 100_0000)],
            controls: vec![ControlTotal {
                subject_code: "1122".into(),
                direction: Direction::Debit,
                total: 100_0000,
            }],
        };
        let imp2 = OpeningImport {
            start_date: d(D2025),
            rows: vec![
                mkrow("112201", "应收账款—A", "2025:客户:甲", 60_0000, 2),
                mkrow("112202", "应收账款—B", "客户:甲", 40_0000, 3),
            ],
            file: "x.xlsx".into(),
            sheet: "期初账龄表".into(),
        };
        let rep = match_opening(&imp2, &expect2).unwrap();
        assert_eq!(rep.rows.len(), 1, "不同末级码同户应归并为一行：{:?}", rep.rows);
        assert_eq!(rep.rows[0].balance, 100_0000);
        assert_eq!(rep.rows[0].party_name, "甲公司");
        assert_eq!(rep.rows[0].subject_code, "1122");
        // 同户同原科目码重复（即使编码写法不同）→ 定位拒绝，不能相加合并
        let imp3 = OpeningImport {
            start_date: d(D2025),
            rows: vec![
                mkrow("112201", "应收账款—A", "2025:客户:甲", 60_0000, 2),
                mkrow("112201", "应收账款—A", "客户:甲", 40_0000, 3),
            ],
            file: "x.xlsx".into(),
            sheet: "期初账龄表".into(),
        };
        let err = match_opening(&imp3, &expect2).unwrap_err().to_string();
        assert!(err.contains("第3行") && err.contains("第2行") && err.contains("重复"), "同户同原科目重复须定位：{err}");
    }

    // 23. 补正：有控制数但分户缺 → 模板带已知户、缺口预览稿导出、显式身份受控分解整表核平与保存/核销/导出
    #[test]
    fn 补正_缺口模板预览受控分解闭环() {
        let mut c = xl_book("缺口分解");
        xl_import(
            &mut c,
            vec![
                xl_sheet(
                    "科目余额表",
                    "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,100,,,100",
                ),
                xl_sheet(
                    "辅助余额",
                    "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,甲公司,60,,,60",
                ),
            ],
        );
        crate::aging::save_settings(
            &c,
            &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-01-31", "limitsDays": [100, 200]}),
        )
        .unwrap();
        // 期初视图列示控制数与缺口（供界面提示，不自动补分户）
        let ov = crate::aging::query(&c, &json!({"view": "opening"})).unwrap();
        let gaps = ov["gaps"].as_array().unwrap();
        let gap = gaps.iter().find(|g| g["code"] == "1122" && g["dir"] == "借").expect("缺口行");
        assert_eq!(gap["bookTotal"], "60.0000");
        assert_eq!(gap["controlTotal"], "100.0000");
        assert_eq!(gap["gap"], "-40.0000");
        assert_eq!(gap["balanced"], false);
        // 模板不阻断：带出已知分户并因缺口带“客商编码”列
        let tpl = template_bytes(&c, &json!({})).unwrap();
        let tpl_path = xl_path("缺口模板", "xlsx");
        std::fs::write(&tpl_path, &tpl).unwrap();
        let mut tx = open_workbook_auto(&tpl_path).unwrap();
        let trows = xl_rows(&tx.worksheet_range("期初账龄表").unwrap());
        assert!(trows[0].iter().any(|h| h == "客商编码"), "缺口模板须带客商编码列：{:?}", trows[0]);
        assert_eq!(trows.len(), 2, "模板仅带已知户一行：{trows:?}");
        assert_eq!(trows[1][1], "1122");
        assert_eq!(trows[1][3], "甲公司");
        // 缺口未分解也可导出，但必须是带说明的预览稿
        let trial0 = crate::aging::calculate(
            &c,
            &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"}),
        )
        .unwrap();
        let bytes0 = export_bytes(&c, &json!({}), Some(&trial0), &|| false).unwrap();
        let p0 = xl_path("缺口预览", "xlsx");
        std::fs::write(&p0, &bytes0).unwrap();
        let mut x0 = open_workbook_auto(&p0).unwrap();
        let kv0 = xl_kv(&x0.worksheet_range("参数说明").unwrap());
        assert!(kv0.get("导出性质").unwrap().contains("预览稿"), "缺口导出须标预览：{kv0:?}");
        let notes0: Vec<String> = xl_rows(&x0.worksheet_range("参数说明").unwrap())
            .into_iter()
            .filter(|r| r.len() >= 2 && r[0] == "说明事项")
            .map(|r| r[1].clone())
            .collect();
        assert!(
            notes0.iter().any(|n| n.contains("期初缺口") && n.contains("100.0000") && n.contains("60.0000")),
            "参数说明须写明缺口依据：{notes0:?}"
        );
        let labels = Buckets::from_limits(&[100, 200]).unwrap().labels();
        let mut head = base_headers(&labels);
        head.push("客商编码".into());
        let make_row = |party: &str, bal: i64, key: &str| -> Vec<Cell> {
            vec![
                Cell::Text(D2025.to_owned()),
                Cell::Text("1122".into()),
                Cell::Text("应收账款".into()),
                Cell::Text(party.to_owned()),
                Cell::Text("借".into()),
                Cell::Amount(bal),
                Cell::Amount(bal),
                Cell::Amount(0),
                Cell::Amount(0),
                Cell::Text(key.to_owned()),
            ]
        };
        // 只导入已知户，未补控制数差额 → 拒绝整表，不自动凑差额
        let miss = xl_path("缺口缺分解", "xlsx");
        xl_write_table(&miss, "期初账龄表", &head, &[make_row("甲公司", 60_0000, "")]);
        let err = import_preview(&c, &json!({}), &miss).unwrap_err().to_string();
        assert!(err.contains("控制数") && err.contains("不一致"), "未核平控制数须拒绝：{err}");
        // 补充分户未填显式身份（客商编码）→ 拒绝
        let nokey = xl_path("缺口无身份", "xlsx");
        xl_write_table(
            &nokey,
            "期初账龄表",
            &head,
            &[make_row("甲公司", 60_0000, ""), make_row("乙公司", 40_0000, "")],
        );
        let err = import_preview(&c, &json!({}), &nokey).unwrap_err().to_string();
        assert!(err.contains("无对应分户") && err.contains("客商编码"), "缺显式身份须拒绝：{err}");
        // 显式身份且控制数全部核平 → 预览通过并标明分解依据
        let import_path = xl_path("缺口分解导入", "xlsx");
        xl_write_table(
            &import_path,
            "期初账龄表",
            &head,
            &[
                make_row("甲公司", 60_0000, ""),
                make_row("乙公司", 40_0000, "2025:客户:乙公司"),
            ],
        );
        let preview = import_preview(&c, &json!({}), &import_path).unwrap();
        assert_eq!(preview["issues"].as_array().unwrap().len(), 0);
        let rows_json = preview["rows"].clone();
        let pv = rows_json.as_array().unwrap();
        assert_eq!(pv.len(), 2);
        let yi = pv.iter().find(|r| r["party"] == "乙公司").unwrap();
        assert_eq!(yi["extra"], true, "分解行须标 extra：{yi}");
        assert_eq!(yi["confirmed"], true);
        let basis = yi["basis"].as_str().unwrap();
        assert!(basis.contains("核平") && basis.contains("第3行") && basis.contains("2025:客户:乙公司"), "分解依据须明确：{basis}");
        // 提交前重验：金额不核平、缺显式身份、非期初导入整表分解均拒绝且不改已用设置
        let mut bad_amt = rows_json.clone();
        for r in bad_amt.as_array_mut().unwrap() {
            if r["party"] == "乙公司" {
                r["balance"] = json!("30.0000");
                r["bands"] = json!(["30.0000", "0.0000", "0.0000"]);
            }
        }
        let err = crate::aging::save_settings(&c, &json!({"save": true, "opening": bad_amt}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("控制数") && err.contains("不一致"), "保存前须重验控制数核平：{err}");
        let mut bad_key = rows_json.clone();
        for r in bad_key.as_array_mut().unwrap() {
            if r["party"] == "乙公司" {
                r["partyKey"] = json!("");
            }
        }
        let err = crate::aging::save_settings(&c, &json!({"save": true, "opening": bad_key}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("显式"), "保存前须校验显式身份：{err}");
        let mut bad_src = rows_json.clone();
        for r in bad_src.as_array_mut().unwrap() {
            if r["party"] == "乙公司" {
                r["source"] = json!("手工");
                r["file"] = json!("");
                r["sheet"] = json!("");
            }
        }
        let err = crate::aging::save_settings(&c, &json!({"save": true, "opening": bad_src}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("非期初导入") || err.contains("整表分解"), "非期初导入不得新增分户：{err}");
        // 合法整表分解保存并保留显式身份、来源文件表行
        crate::aging::save_settings(&c, &json!({"save": true, "opening": rows_json})).unwrap();
        let file_name = import_path.file_name().unwrap().to_string_lossy().to_string();
        let saved = crate::aging::input::allocations(&c).unwrap();
        let ex_alloc = saved.iter().find(|a| a.unit == "乙公司").expect("分解行须落库");
        assert_eq!(ex_alloc.party_key, "2025:客户:乙公司");
        assert_eq!(ex_alloc.file, file_name);
        assert_eq!(ex_alloc.row, 3);
        // 计算/核销/导出：分解行进入期初并保留来源，缺口仍按预览稿导出
        let done = crate::aging::publish(
            &mut c,
            &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"}),
        )
        .unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        let bytes = export_bytes(&c, &json!({"resultId": rid}), None, &|| false).unwrap();
        let out_path = xl_path("缺口分解导出", "xlsx");
        std::fs::write(&out_path, &bytes).unwrap();
        let mut ox = open_workbook_auto(&out_path).unwrap();
        let res = xl_rows(&ox.worksheet_range("账龄计算结果").unwrap());
        let yi_res = res
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("乙公司"))
            .expect("结果应含受控分解户乙公司");
        assert_eq!(yi_res[4], "2025:客户:乙公司");
        assert_eq!(yi_res[9], "40", "分解行合计 40 计入结果：{yi_res:?}");
        let jia_res = res
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("甲公司"))
            .unwrap();
        assert_eq!(jia_res[9], "60");
        let kv = xl_kv(&ox.worksheet_range("参数说明").unwrap());
        assert!(kv.get("导出性质").unwrap().contains("预览稿"), "未自动补齐缺口须标预览稿：{kv:?}");
        let notes: Vec<String> = xl_rows(&ox.worksheet_range("参数说明").unwrap())
            .into_iter()
            .filter(|r| r.len() >= 2 && r[0] == "说明事项")
            .map(|r| r[1].clone())
            .collect();
        assert!(
            notes.iter().any(|n| n.contains("期初缺口") && n.contains("60.0000") && n.contains("100.0000")),
            "缺口说明须保留：{notes:?}"
        );
        assert!(
            notes.iter().any(|n| n.contains("期初分解") && n.contains("核平已套用") && n.contains("2025:客户:乙公司")),
            "分解依据须入参数说明：{notes:?}"
        );
        let src = xl_rows(&ox.worksheet_range("期初账龄表来源").unwrap());
        let yi_src = src
            .iter()
            .skip(1)
            .find(|r| r.get(6).map(String::as_str) == Some("乙公司"))
            .expect("期初来源须列示受控分解行");
        assert_eq!(yi_src[0], "期初导入");
        assert_eq!(yi_src[1], file_name);
        assert_eq!(yi_src[2], "期初账龄表");
        assert_eq!(yi_src[3], "3");
        assert_eq!(yi_src[7], "2025:客户:乙公司");
        assert_eq!(yi_src[9], "40");
        let dtl = xl_rows(&ox.worksheet_range("余额批次与核销来源").unwrap());
        let yi_dtl = dtl
            .iter()
            .skip(1)
            .find(|r| r.get(2).map(String::as_str) == Some("乙公司"))
            .expect("凭证明细应含分解户");
        let basis_text = yi_dtl[24].clone();
        assert!(
            basis_text.contains("期初导入") && basis_text.contains(&file_name) && basis_text.contains("第3行"),
            "凭证明细期初依据须指向分解行来源：{basis_text}"
        );
        // 试算导出同样接受受控分解快照并标预览
        let trial = crate::aging::calculate(
            &c,
            &json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"}),
        )
        .unwrap();
        let tbytes = export_bytes(&c, &json!({}), Some(&trial), &|| false).unwrap();
        assert!(!tbytes.is_empty(), "试算导出受控分解须通过校验");
        let tp = xl_path("缺口分解试算", "xlsx");
        std::fs::write(&tp, &tbytes).unwrap();
        let mut tox = open_workbook_auto(&tp).unwrap();
        let tkv = xl_kv(&tox.worksheet_range("参数说明").unwrap());
        assert!(tkv.get("导出性质").unwrap().contains("预览稿"));
    }

    // 24. 补正：无余额表控制数时不得用导入表补充分户（匹配与保存前重验均拒绝）
    #[test]
    fn 补正_无控制数不得用导入表补充分户() {
        let b = Buckets::from_limits(&[100, 200]).unwrap();
        let n = b.labels().len();
        let row = OpeningRow {
            start_date: d(D2025),
            subject_code: "1122".into(),
            subject_name: "应收账款".into(),
            party_name: "乙公司".into(),
            party_key: "2025:客户:乙公司".into(),
            direction: Direction::Debit,
            balance: 40_0000,
            amounts: { let mut v = vec![0i64; n]; v[0] = 40_0000; v },
            source: OpeningSource {
                kind: "期初导入".into(),
                file: "x.xlsx".into(),
                sheet: "期初账龄表".into(),
                line: 2,
            },
            extra: false,
        };
        let imp = OpeningImport {
            start_date: d(D2025),
            rows: vec![row],
            file: "x.xlsx".into(),
            sheet: "期初账龄表".into(),
        };
        let expect = OpeningExpectation::default();
        let err = match_opening(&imp, &expect).unwrap_err().to_string();
        assert!(
            err.contains("缺少余额表控制数") && (err.contains("不能用导入表补充分户") || err.contains("不能自动凑差额")),
            "无控制数分解须拒绝：{err}"
        );
        // 保存前重验同样拒绝
        let mut c = xl_template_book("无控制拒绝");
        crate::aging::save_settings(
            &c,
            &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-01-31", "limitsDays": [100, 200]}),
        )
        .unwrap();
        let err = crate::aging::save_settings(
            &c,
            &json!({
                "save": true,
                "opening": [{
                    "code": "9999", "party": "丙公司", "dir": "借", "balance": "40.0000",
                    "bands": ["40.0000", "0.0000", "0.0000"], "source": "期初导入",
                    "file": "x.xlsx", "sheet": "期初账龄表", "row": 2, "partyKey": "2025:客户:丙公司"
                }]
            }),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("缺少余额表控制数") && err.contains("不能自动凑差额"), "保存前重验无控制数须拒绝：{err}");
    }

    // 25. 补正：开口档指定档导出账龄为“X天以上”区间文本，不出现 i64::MAX 假天数；区间筛选保留
    #[test]
    fn 补正_开口档天数文本不出现哨兵() {
        let mut c = xl_template_book("开口档天数");
        crate::aging::save_settings(
            &c,
            &json!({
                "save": true,
                "startDate": "2025-01-01",
                "cutoffDate": "2025-12-31",
                "opening": [{
                    "code": "1122", "party": "甲公司", "dir": "借", "balance": "300.0000",
                    "bands": ["0.0000", "0.0000", "0.0000", "0.0000", "0.0000", "300.0000"],
                    "source": "手工"
                }]
            }),
        )
        .unwrap();
        let done = crate::aging::publish(
            &mut c,
            &json!({"startDate": "2025-01-01", "cutoffDate": "2025-12-31"}),
        )
        .unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        let bytes = export_bytes(&c, &json!({"resultId": rid}), None, &|| false).unwrap();
        let path = xl_path("开口档导出", "xlsx");
        std::fs::write(&path, &bytes).unwrap();
        let mut x = open_workbook_auto(&path).unwrap();
        let names = x.sheet_names();
        for name in &names {
            let range = x.worksheet_range(name).unwrap();
            for row in range.rows() {
                for v in row {
                    let t = v.to_string();
                    assert!(!t.contains("9223372036854775807"), "工作表 {name} 出现哨兵假天数：{t}");
                }
            }
        }
        let ev = xl_rows(&x.worksheet_range("期末余额构成及账龄依据").unwrap());
        let open_row = ev
            .iter()
            .skip(1)
            .find(|r| r.get(3).is_some_and(|s| s.contains("天以上")))
            .expect("开口档证据行须存在");
        let days_text = open_row[6].clone();
        assert!(days_text.ends_with("天以上"), "开口档账龄须为区间文本：{days_text}");
        let num = days_text.trim_end_matches("天以上").parse::<i64>().expect("X天以上须有具体下限");
        assert!(num >= 1826, "顺延后开口档下限应不小于原开口档起点：{num}");
        let bd = xl_rows(&x.worksheet_range("余额批次与核销来源").unwrap());
        let drow = bd
            .iter()
            .skip(1)
            .find(|r| r.get(4).is_some_and(|s| s.contains("天以上")))
            .expect("凭证明细开口档行须存在");
        assert!(drow[7].ends_with("天以上"), "凭证明细开口档账龄须为区间文本：{}", drow[7]);
        let qv = crate::aging::query(
            &c,
            &json!({"view": "sources", "code": "1122", "party": "甲公司", "band": -2}),
        )
        .unwrap();
        let txt = qv.to_string();
        assert!(txt.contains("天以上"), "查询来源须显示区间文本：{txt}");
        assert!(!txt.contains("9223372036854775807"), "查询来源不得出现哨兵：{txt}");
    }

    // 26. 补正：续表全量回读（120 行每页 50，证据/核对/来源/voucher/多期 extras 全部分页）+ 错误金额拒绝
    #[test]
    fn 补正_全量分页回读与错误金额拒绝() {
        let mut c = xl_book("多期续页全量");
        let mut aux = String::from(
            "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n",
        );
        for i in 0..120 {
            aux.push_str(&format!("202501,1122,应收账款,客户{i:03},10,,,10\n"));
        }
        xl_import(
            &mut c,
            vec![
                xl_sheet(
                    "科目余额表",
                    "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,1200,,,1200",
                ),
                xl_sheet("辅助余额", &aux),
            ],
        );
        let done = crate::aging::publish(
            &mut c,
            &json!({"startDate": "2025-01-01", "cutoffDates": ["2025-01-20", "2025-01-31"]}),
        )
        .unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        let bytes = export_bytes(
            &c,
            &json!({"resultId": rid, "rowsPerSheet": 50}),
            None,
            &|| false,
        )
        .unwrap();
        let path = xl_path("多期续页导出", "xlsx");
        std::fs::write(&path, &bytes).unwrap();
        let mut x = open_workbook_auto(&path).unwrap();
        let names = x.sheet_names();
        for want in [
            "账龄计算结果",
            "账龄计算结果(续2)",
            "账龄计算结果(续3)",
            "账龄计算结果(2025-01-31)(续3)",
            "期末余额构成及账龄依据(2025-01-20)(续3)",
            "期末余额构成及账龄依据(2025-01-31)(续3)",
            "原账勾稽(2025-01-20)(续3)",
            "原账勾稽(2025-01-31)(续3)",
            "期初账龄表来源(续3)",
            "余额批次与核销来源(2025-01-20)(续3)",
            "余额批次与核销来源(2025-01-31)(续3)",
        ] {
            assert!(names.contains(&want.to_string()), "多期续页缺少工作表 {want}：{names:?}");
        }
        let ev_pages: Vec<&String> = names
            .iter()
            .filter(|n| n.starts_with("期末余额构成及账龄依据(2025-01-31)"))
            .collect();
        assert_eq!(ev_pages.len(), 3, "多期证据页须 3 页：{ev_pages:?}");
        let last_page = xl_rows(&x.worksheet_range("期末余额构成及账龄依据(2025-01-31)(续3)").unwrap());
        assert!(
            last_page.iter().any(|r| r.first().is_some_and(|c| c.contains("本页第101–120行") && c.contains("共120行"))),
            "续页范围行须列明起止与总数：{last_page:?}"
        );
        assert!(
            last_page.iter().any(|r| r.first().is_some_and(|c| c == "本页合计")),
            "续页须有本页合计行：{last_page:?}"
        );
        // 错误金额拒绝：证据金额合计与结果页期末合计不一致 → 回读跨表核对拒绝导出
        let b = Buckets::from_limits(&[365, 730, 1095]).unwrap();
        let meta = ExportMeta {
            start_date: d("2025-01-01"),
            cutoff_date: d("2025-12-31"),
            preview: false,
            trial: false,
            result_id: "R1".into(),
            finished_at: "2027-01-01 00:00:00".into(),
            opening_basis: "期初".into(),
            subject_scope: "1122 应收账款".into(),
            include_bills: false,
            notes: vec![],
        };
        let mk = |close: i64, ev_amount: i64| AgingWorkbook {
            meta: meta.clone(),
            buckets: b.clone(),
            cutoffs: vec![CutoffReport {
                cutoff: d("2025-12-31"),
                rows: vec![SummaryRow {
                    subject_code: "1122".into(),
                    subject_name: "应收账款".into(),
                    party_name: "甲公司".into(),
                    party_key: "A1".into(),
                    direction: Direction::Debit,
                    buckets: vec![close, 0, 0, 0],
                    negative: 0,
                    opening_carry: close,
                    closing: close,
                    remark: "".into(),
                }],
            }],
            evidence: vec![EvidenceRow {
                raw_code: String::new(),
                raw_name: String::new(),
                subject_code: "1122".into(),
                subject_name: "应收账款".into(),
                party_name: "甲公司".into(),
                source: "期初余额".into(),
                source_date: Some(d("2025-01-01")),
                amount: ev_amount,
                days: Some(0),
                bucket: "0–365天".into(),
                remark: "".into(),
            }],
            checks: vec![],
            opening_sources: vec![],
            extras: vec![],
            rows_per_sheet: 0,
        };
        build_workbook(&mk(123455, 123455), |_| Ok(())).unwrap();
        let err = build_workbook(&mk(123455, 100000), |_| Ok(())).unwrap_err().to_string();
        assert!(err.contains("跨表合计"), "错误金额跨表不一致须拒绝：{err}");
    }

    // 26. 补正：期初核平统一校验——同码不同户、同户不同码、户名当编码、未明确确认在预览与保存均定位拒绝
    #[test]
    fn 补正_期初核平_身份冲突与确认() {
        let mut c = xl_book("期初核平身份");
        xl_import(
            &mut c,
            vec![
                xl_sheet(
                    "科目余额表",
                    "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,100,,,100",
                ),
                xl_sheet(
                    "辅助余额",
                    "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,甲公司,60,,,60",
                ),
            ],
        );
        crate::aging::save_settings(
            &c,
            &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-01-31", "limitsDays": [100, 200]}),
        )
        .unwrap();
        let labels = Buckets::from_limits(&[100, 200]).unwrap().labels();
        let mut head = base_headers(&labels);
        head.push("客商编码".into());
        let row = |party: &str, bal: i64, key: &str| -> Vec<Cell> {
            vec![
                Cell::Text(D2025.to_owned()),
                Cell::Text("1122".into()),
                Cell::Text("应收账款".into()),
                Cell::Text(party.to_owned()),
                Cell::Text("借".into()),
                Cell::Amount(bal),
                Cell::Amount(bal),
                Cell::Amount(0),
                Cell::Amount(0),
                Cell::Text(key.to_owned()),
            ]
        };
        let save_rows = |rows: &[(&str, i64, &str, bool)]| -> serde_json::Value {
            let arr: Vec<serde_json::Value> = rows
                .iter()
                .enumerate()
                .map(|(i, (party, bal, key, confirmed))| {
                    let tx = money::fmt(*bal);
                    json!({
                        "code": "1122", "party": party, "dir": "借", "balance": tx,
                        "bands": [tx, "0.0000", "0.0000"], "source": "期初导入",
                        "file": "x.xlsx", "sheet": "期初账龄表", "row": i + 2,
                        "partyKey": key, "confirmed": confirmed
                    })
                })
                .collect();
            json!({"save": true, "opening": arr})
        };
        // 1) 同码不同户：同一编码 K-01 同时给乙、丙两个新户
        let p1 = xl_path("同码不同户", "xlsx");
        xl_write_table(
            &p1,
            "期初账龄表",
            &head,
            &[
                row("甲公司", 60_0000, ""),
                row("乙公司", 20_0000, "K-01"),
                row("丙公司", 20_0000, "K-01"),
            ],
        );
        let err = import_preview(&c, &json!({}), &p1).unwrap_err().to_string();
        assert!(
            err.contains("同码不同户") && err.contains("乙公司") && err.contains("丙公司"),
            "预览须定位同码不同户：{err}"
        );
        let err = crate::aging::save_settings(
            &c,
            &save_rows(&[
                ("甲公司", 60_0000, "", true),
                ("乙公司", 20_0000, "K-01", true),
                ("丙公司", 20_0000, "K-01", true),
            ]),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("同码不同户") && err.contains("乙公司") && err.contains("丙公司"),
            "保存须定位同码不同户：{err}"
        );
        // 2) 同户不同码：乙公司分别填写 K-01 与 K-02
        let p2 = xl_path("同户不同码", "xlsx");
        xl_write_table(
            &p2,
            "期初账龄表",
            &head,
            &[
                row("甲公司", 60_0000, ""),
                row("乙公司", 20_0000, "K-01"),
                row("乙公司", 20_0000, "K-02"),
            ],
        );
        let err = import_preview(&c, &json!({}), &p2).unwrap_err().to_string();
        assert!(
            err.contains("同户不同码")
                && err.contains("乙公司")
                && err.contains("K-01")
                && err.contains("K-02"),
            "预览须定位同户不同码：{err}"
        );
        let err = crate::aging::save_settings(
            &c,
            &save_rows(&[
                ("甲公司", 60_0000, "", true),
                ("乙公司", 20_0000, "K-01", true),
                ("乙公司", 20_0000, "K-02", true),
            ]),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("同户不同码")
                && err.contains("乙公司")
                && err.contains("K-01")
                && err.contains("K-02"),
            "保存须定位同户不同码：{err}"
        );
        // 3) 以户名冒充编码
        let p3 = xl_path("户名当编码", "xlsx");
        xl_write_table(
            &p3,
            "期初账龄表",
            &head,
            &[row("甲公司", 60_0000, ""), row("乙公司", 40_0000, "乙公司")],
        );
        let err = import_preview(&c, &json!({}), &p3).unwrap_err().to_string();
        assert!(err.contains("不能以户名") && err.contains("乙公司"), "预览须拒绝户名当编码：{err}");
        let err = crate::aging::save_settings(
            &c,
            &save_rows(&[("甲公司", 60_0000, "", true), ("乙公司", 40_0000, "乙公司", true)]),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("不能以户名") && err.contains("乙公司"), "保存须拒绝户名当编码：{err}");
        // 4) 合法显式编码且全表核平：预览通过；未明确确认保存拒绝，确认后保存成功
        let p4 = xl_path("未确认保存", "xlsx");
        xl_write_table(
            &p4,
            "期初账龄表",
            &head,
            &[
                row("甲公司", 60_0000, ""),
                row("乙公司", 40_0000, "2025:客户:乙公司"),
            ],
        );
        let preview = import_preview(&c, &json!({}), &p4).unwrap();
        let rows_json = preview["rows"].clone();
        let pv = rows_json.as_array().unwrap();
        let yi = pv.iter().find(|r| r["party"] == "乙公司").unwrap();
        assert_eq!(yi["extra"], true, "分解行须标 extra：{yi}");
        assert_eq!(yi["confirmed"], true, "已填显式编码的分解行给确认标记：{yi}");
        let mut unconfirmed = rows_json.clone();
        for r in unconfirmed.as_array_mut().unwrap() {
            if r["party"] == "乙公司" {
                r["confirmed"] = json!(false);
            }
        }
        let err = crate::aging::save_settings(&c, &json!({"save": true, "opening": unconfirmed}))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("明确确认") && err.contains("confirmed=true"),
            "未明确确认的分解行保存须拒绝：{err}"
        );
        assert!(
            crate::aging::input::allocations(&c).unwrap().is_empty(),
            "拒绝时不得落库"
        );
        crate::aging::save_settings(&c, &json!({"save": true, "opening": rows_json})).unwrap();
        let saved = crate::aging::input::allocations(&c).unwrap();
        assert!(
            saved
                .iter()
                .any(|a| a.unit == "乙公司" && a.party_key == "2025:客户:乙公司"),
            "确认后分解行落库：{saved:?}"
        );
    }

    // 27. 补正：受控分解核平且截止日有独立原账依据 → 正式结果不预览；期初视图返回分解户并可再次打开
    #[test]
    fn 补正_期初核平_全平非预览与期初视图() {
        let mut c = xl_book("期初核平全平");
        xl_import(
            &mut c,
            vec![
                xl_sheet(
                    "科目余额表",
                    "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n\
                     202501,1122,应收账款,100,,,100\n\
                     202502,1122,应收账款,100,,,100\n\
                     202501,2202,应付账款,-30,,,-30\n\
                     202502,2202,应付账款,-30,,,-30",
                ),
                xl_sheet(
                    "辅助余额",
                    "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n\
                     202501,1122,应收账款,甲公司,60,,,60\n\
                     202502,1122,应收账款,甲公司,60,,,60\n\
                     202502,1122,应收账款,乙公司,40,,,40\n\
                     202501,2202,应付账款,丙公司,-30,,,-30\n\
                     202502,2202,应付账款,丙公司,-30,,,-30",
                ),
            ],
        );
        crate::aging::save_settings(
            &c,
            &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-02-28", "limitsDays": [100, 200]}),
        )
        .unwrap();
        // 保存前：期初视图分方向列示控制数与缺口（1122 借 60/100，2202 贷 30/30）
        let ov0 = crate::aging::query(&c, &json!({"view": "opening"})).unwrap();
        let gaps0 = ov0["gaps"].as_array().unwrap();
        let g0 = gaps0
            .iter()
            .find(|g| g["code"] == "1122" && g["dir"] == "借")
            .expect("1122 借方缺口行");
        assert_eq!(g0["bookTotal"], "60.0000");
        assert_eq!(g0["controlTotal"], "100.0000");
        assert_eq!(g0["gap"], "-40.0000");
        assert_eq!(g0["balanced"], false);
        assert!(
            !gaps0.iter().any(|g| g["code"] == "2202"),
            "2202 贷方已平不得列缺口：{gaps0:?}"
        );
        let ctrls0 = ov0["controls"].as_array().unwrap();
        let c2202 = ctrls0
            .iter()
            .find(|x| x["code"] == "2202" && x["dir"] == "贷")
            .expect("2202 贷方控制数分列");
        assert_eq!(c2202["bookTotal"], "30.0000");
        assert_eq!(c2202["controlTotal"], "30.0000");
        assert_eq!(c2202["balanced"], true);
        // 导入预览：已知户甲借60、丙贷30 + 受控分解户乙借40
        let labels = Buckets::from_limits(&[100, 200]).unwrap().labels();
        let mut head = base_headers(&labels);
        head.push("客商编码".into());
        let row = |code: &str, sname: &str, party: &str, dir: &str, bal: i64, key: &str| -> Vec<Cell> {
            vec![
                Cell::Text(D2025.to_owned()),
                Cell::Text(code.to_owned()),
                Cell::Text(sname.to_owned()),
                Cell::Text(party.to_owned()),
                Cell::Text(dir.to_owned()),
                Cell::Amount(bal),
                Cell::Amount(bal),
                Cell::Amount(0),
                Cell::Amount(0),
                Cell::Text(key.to_owned()),
            ]
        };
        let p = xl_path("全平分解导入", "xlsx");
        xl_write_table(
            &p,
            "期初账龄表",
            &head,
            &[
                row("1122", "应收账款", "甲公司", "借", 60_0000, ""),
                row("1122", "应收账款", "乙公司", "借", 40_0000, "2025:客户:乙公司"),
                row("2202", "应付账款", "丙公司", "贷", 30_0000, ""),
            ],
        );
        let preview = import_preview(&c, &json!({}), &p).unwrap();
        assert_eq!(preview["issues"].as_array().unwrap().len(), 0, "全表核平预览应通过：{preview}");
        let rows_json = preview["rows"].clone();
        crate::aging::save_settings(&c, &json!({"save": true, "opening": rows_json})).unwrap();
        // 期初视图：已保存分解户正确返回，方向分列，缺口消失；再次打开结果一致
        let ov1 = crate::aging::query(&c, &json!({"view": "opening"})).unwrap();
        let rows1 = ov1["rows"].as_array().unwrap();
        let yi = rows1
            .iter()
            .find(|r| r["party"] == "乙公司")
            .expect("期初视图须返回已保存分解户乙公司");
        assert_eq!(yi["code"], "1122");
        assert_eq!(yi["dir"], "借");
        assert_eq!(yi["balance"], "40.0000");
        assert_eq!(yi["saved"], true);
        assert_eq!(yi["extra"], true);
        assert_eq!(yi["decomposed"], true);
        assert_eq!(yi["partyKey"], "2025:客户:乙公司");
        assert!(
            yi["basis"].as_str().unwrap_or("").contains("核平")
                && yi["basis"].as_str().unwrap_or("").contains("第3行"),
            "分解依据须可回查：{}",
            yi["basis"]
        );
        let bing = rows1.iter().find(|r| r["party"] == "丙公司").unwrap();
        assert_eq!(bing["code"], "2202");
        assert_eq!(bing["dir"], "贷");
        assert_eq!(bing["balance"], "30.0000");
        assert!(
            ov1["gaps"].as_array().unwrap().is_empty(),
            "分解核平后缺口应清空：{}",
            ov1["gaps"]
        );
        let ctrls1 = ov1["controls"].as_array().unwrap();
        let c1122 = ctrls1
            .iter()
            .find(|x| x["code"] == "1122" && x["dir"] == "借")
            .unwrap();
        assert_eq!(c1122["bookTotal"], "100.0000");
        assert_eq!(c1122["controlTotal"], "100.0000");
        assert_eq!(c1122["balanced"], true);
        let ov2 = crate::aging::query(&c, &json!({"view": "opening"})).unwrap();
        assert_eq!(ov1, ov2, "已保存分解户再次打开期初视图须一致");
        // 重算与发布：起算日缺口已核平、期末有独立原账分户依据 → 正式结果非预览
        let cond = json!({"startDate": "2025-01-01", "cutoffDate": "2025-02-28"});
        let calc = crate::aging::calculate(&c, &cond).unwrap();
        assert_eq!(calc["preview"], json!(false), "{}", calc["reconcile"]);
        assert_eq!(calc["exportable"], json!(true), "{}", calc["reconcile"]);
        assert!(
            calc["reconcile"]["partyCutoff"].as_array().unwrap().is_empty(),
            "分户截止日勾稽不得虚报差异：{}",
            calc["reconcile"]
        );
        let notes = calc["reconcile"]["notes"].as_array().unwrap();
        assert!(
            notes
                .iter()
                .all(|n| !n.as_str().unwrap_or("").contains("起算日有")
                    && !n.as_str().unwrap_or("").contains("缺少独立原账分户依据")),
            "全部核平后不得留缺口或缺少依据说明：{notes:?}"
        );
        let done = crate::aging::publish(&mut c, &cond).unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        let st = crate::aging::query(&c, &json!({"view": "status"})).unwrap();
        assert_eq!(st["preview"], json!(false));
        assert_eq!(st["exportable"], json!(true));
        let bytes = export_bytes(&c, &json!({"resultId": rid}), None, &|| false).unwrap();
        let out = xl_path("全平分解导出", "xlsx");
        std::fs::write(&out, &bytes).unwrap();
        let mut ox = open_workbook_auto(&out).unwrap();
        let kv = xl_kv(&ox.worksheet_range("参数说明").unwrap());
        assert_eq!(kv.get("导出性质").map(String::as_str), Some("正式结果"), "核平且有期末依据应正式导出：{kv:?}");
        let res = xl_rows(&ox.worksheet_range("账龄计算结果").unwrap());
        let yi_rows: Vec<&Vec<String>> = res
            .iter()
            .filter(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("乙公司"))
            .collect();
        assert_eq!(yi_rows.len(), 1, "分解户结果不得重复计分户：{res:?}");
        assert_eq!(yi_rows[0][9], "40", "分解户期末余额 40：{:?}", yi_rows[0]);
        let jia = res
            .iter()
            .find(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("甲公司"))
            .expect("甲行");
        assert_eq!(jia[9], "60");
    }

    // 28. 补正：分解核平但截止日缺独立原账依据 → 仍为预览且不虚报分户截止日差异
    #[test]
    fn 补正_期初核平_缺期末依据仍预览不虚报() {
        let mut c = xl_book("期初核平缺期末");
        xl_import(
            &mut c,
            vec![
                xl_sheet(
                    "科目余额表",
                    "期间,科目编码,科目名称,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,100,,,100",
                ),
                xl_sheet(
                    "辅助余额",
                    "期间,科目编码,科目名称,客户,期初余额,借方发生额,贷方发生额,期末余额\n202501,1122,应收账款,甲公司,60,,,60",
                ),
            ],
        );
        crate::aging::save_settings(
            &c,
            &json!({"save": true, "startDate": "2025-01-01", "cutoffDate": "2025-01-31", "limitsDays": [100, 200]}),
        )
        .unwrap();
        let labels = Buckets::from_limits(&[100, 200]).unwrap().labels();
        let mut head = base_headers(&labels);
        head.push("客商编码".into());
        let row = |party: &str, bal: i64, key: &str| -> Vec<Cell> {
            vec![
                Cell::Text(D2025.to_owned()),
                Cell::Text("1122".into()),
                Cell::Text("应收账款".into()),
                Cell::Text(party.to_owned()),
                Cell::Text("借".into()),
                Cell::Amount(bal),
                Cell::Amount(bal),
                Cell::Amount(0),
                Cell::Amount(0),
                Cell::Text(key.to_owned()),
            ]
        };
        let p = xl_path("缺期末分解导入", "xlsx");
        xl_write_table(
            &p,
            "期初账龄表",
            &head,
            &[
                row("甲公司", 60_0000, ""),
                row("乙公司", 40_0000, "2025:客户:乙公司"),
            ],
        );
        let preview = import_preview(&c, &json!({}), &p).unwrap();
        crate::aging::save_settings(&c, &json!({"save": true, "opening": preview["rows"]})).unwrap();
        // 期初视图：分解户已返回且缺口清空（起算控制数已核平）
        let ov = crate::aging::query(&c, &json!({"view": "opening"})).unwrap();
        assert!(
            ov["rows"].as_array().unwrap().iter().any(|r| r["party"] == "乙公司" && r["dir"] == "借" && r["balance"] == "40.0000"),
            "期初视图须含分解户：{}",
            ov["rows"]
        );
        assert!(ov["gaps"].as_array().unwrap().is_empty(), "起算核平后缺口应清空：{}", ov["gaps"]);
        let cond = json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31"});
        let calc = crate::aging::calculate(&c, &cond).unwrap();
        assert_eq!(calc["preview"], json!(true), "缺期末独立原账依据仍须预览：{}", calc["reconcile"]);
        assert_eq!(calc["exportable"], json!(false), "{}", calc["reconcile"]);
        assert!(
            calc["reconcile"]["partyCutoff"].as_array().unwrap().is_empty(),
            "不得把分解户当作期末余额 0 虚报分户差异：{}",
            calc["reconcile"]
        );
        assert!(
            calc["reconcile"]["startGaps"].as_array().unwrap().is_empty(),
            "起算缺口已由确认分解核平不得再列起算缺口：{}",
            calc["reconcile"]
        );
        let notes = calc["reconcile"]["notes"].as_array().unwrap();
        assert!(
            notes.iter().any(|n| {
                let t = n.as_str().unwrap_or("");
                t.contains("期初分解户 1122 乙公司") && t.contains("无独立原账分户依据")
            }),
            "须写明期末缺独立依据：{notes:?}"
        );
        assert!(
            notes.iter().all(|n| !n.as_str().unwrap_or("").contains("缺口未分摊")),
            "不得再按原缺口写缺口未分摊：{notes:?}"
        );
        let done = crate::aging::publish(&mut c, &cond).unwrap();
        let rid = done["resultId"].as_str().unwrap().to_owned();
        let bytes = export_bytes(&c, &json!({"resultId": rid}), None, &|| false).unwrap();
        let out = xl_path("缺期末分解导出", "xlsx");
        std::fs::write(&out, &bytes).unwrap();
        let mut ox = open_workbook_auto(&out).unwrap();
        let kv = xl_kv(&ox.worksheet_range("参数说明").unwrap());
        assert!(kv.get("导出性质").unwrap().contains("预览稿"), "缺期末依据须预览稿：{kv:?}");
        let res = xl_rows(&ox.worksheet_range("账龄计算结果").unwrap());
        let yi_rows: Vec<&Vec<String>> = res
            .iter()
            .filter(|r| r.get(1).map(String::as_str) == Some("1122") && r.get(3).map(String::as_str) == Some("乙公司"))
            .collect();
        assert_eq!(yi_rows.len(), 1, "分解户结果只计一次：{res:?}");
        assert_eq!(yi_rows[0][9], "40");
        let pnotes: Vec<String> = xl_rows(&ox.worksheet_range("参数说明").unwrap())
            .into_iter()
            .filter(|r| r.len() >= 2 && r[0] == "说明事项")
            .map(|r| r[1].clone())
            .collect();
        assert!(
            pnotes
                .iter()
                .any(|n| n.contains("缺少独立原账分户依据") && n.contains("不能以分解代替原账")),
            "导出说明须保留期末缺依据：{pnotes:?}"
        );
    }

    // 29. 补正：分页跨借贷方向时按方向分列本页合计，不混加借贷冒充余额；总计仍按全表分方向
    #[test]
    fn 补正_期初核平分页按方向分列() {
        let b = Buckets::from_limits(&[365]).unwrap();
        let meta = ExportMeta {
            start_date: d("2025-01-01"),
            cutoff_date: d("2025-12-31"),
            preview: false,
            trial: false,
            result_id: "".into(),
            finished_at: "".into(),
            opening_basis: "".into(),
            subject_scope: "".into(),
            include_bills: false,
            notes: vec![],
        };
        let rows: Vec<SummaryRow> = (0..120)
            .map(|i| {
                let (dir, amt) = if i % 2 == 0 {
                    (Direction::Debit, 10_000)
                } else {
                    (Direction::Credit, 20_000)
                };
                SummaryRow {
                    subject_code: format!("{i:04}"),
                    subject_name: format!("科目{i}"),
                    party_name: format!("户{i}"),
                    party_key: "".into(),
                    direction: dir,
                    buckets: vec![amt, 0],
                    negative: 0,
                    opening_carry: amt,
                    closing: amt,
                    remark: "".into(),
                }
            })
            .collect();
        let book = AgingWorkbook {
            meta,
            buckets: b,
            cutoffs: vec![CutoffReport { cutoff: d("2025-12-31"), rows }],
            evidence: vec![],
            checks: vec![],
            opening_sources: vec![],
            extras: vec![],
            rows_per_sheet: 50,
        };
        let bytes = build_workbook(&book, |_| Ok(())).unwrap();
        let p = std::env::temp_dir().join("aging_pages_direction.xlsx");
        std::fs::write(&p, &bytes).unwrap();
        let mut x = open_workbook_auto(&p).unwrap();
        // 首页 50 行全为借方：单行“本页合计”，金额 50×1元=50
        let r1 = xl_rows(&x.worksheet_range("账龄计算结果").unwrap());
        let t1: Vec<&Vec<String>> = r1
            .iter()
            .filter(|r| r.first().is_some_and(|c| c.contains("本页合计")))
            .collect();
        assert_eq!(t1.len(), 1, "纯借方页保持单行本页合计：{r1:?}");
        assert_eq!(t1[0][5], "50", "纯借方页合计 50：{:?}", t1[0]);
        // 续2 混页：10 行借 + 40 行贷 → 分列“本页合计（借）”与“本页合计（贷）”
        let r2 = xl_rows(&x.worksheet_range("账龄计算结果(续2)").unwrap());
        let t2: Vec<&Vec<String>> = r2
            .iter()
            .filter(|r| r.first().is_some_and(|c| c.contains("本页合计")))
            .collect();
        assert_eq!(t2.len(), 2, "跨方向页须分列两行本页合计：{r2:?}");
        let t2_debit = t2
            .iter()
            .find(|r| r[0].contains("本页合计（借）"))
            .expect("借方本页合计行");
        let t2_credit = t2
            .iter()
            .find(|r| r[0].contains("本页合计（贷）"))
            .expect("贷方本页合计行");
        assert_eq!(t2_debit[5], "10", "借方 10 行×1元=10：{:?}", t2_debit);
        assert_eq!(t2_credit[5], "80", "贷方 40 行×2元=80：{:?}", t2_credit);
        assert!(
            t2.iter().all(|r| r[5] != "90"),
            "不得把借贷混加为 90 冒充一个余额：{:?}",
            t2.iter().map(|r| (&r[0], &r[5])).collect::<Vec<_>>()
        );
        // 续3 20 行全为贷方：单行“本页合计”，金额 20×2元=40；末页总计仍按全表分方向
        let r3 = xl_rows(&x.worksheet_range("账龄计算结果(续3)").unwrap());
        let t3: Vec<&Vec<String>> = r3
            .iter()
            .filter(|r| r.first().is_some_and(|c| c.contains("本页合计")))
            .collect();
        assert_eq!(t3.len(), 1, "纯贷方页保持单行本页合计：{r3:?}");
        assert_eq!(t3[0][5], "40", "纯贷方页合计 40：{:?}", t3[0]);
        let assets = r3.iter().find(|r| r[0] == "资产合计").expect("末页资产合计");
        let liabs = r3.iter().find(|r| r[0] == "负债合计").expect("末页负债合计");
        assert_eq!(assets[5], "60", "资产合计按全表 60 行借方：{assets:?}");
        assert_eq!(liabs[5], "120", "负债合计按全表 60 行贷方：{liabs:?}");
        std::fs::remove_file(&p).ok();
    }


    #[test]
    fn 补正_类型化试算导出复用真实结构并核验篡改() {
        let mut c = xl_full_book("类型化试算");
        let a = json!({
            "startDate": "2025-01-01",
            "cutoffDates": ["2025-01-20", "2025-01-31"]
        });
        let calc = crate::aging::calculate_typed_cancellable(&c, &a, &|| false).unwrap();
        let tid = calc.result_id.clone();
        assert!(crate::aging::store::read_header(&c).unwrap().is_none(), "试算不得写回");
        // 真实类型结构直接导出，不经过整包 JSON 往返，结果与 JSON 试算导出一致。
        let bytes = export_calculated(&c, &json!({"resultId": tid}), &calc, &|| false).unwrap();
        let typed_path = xl_path("类型化试算导出", "xlsx");
        std::fs::write(&typed_path, &bytes).unwrap();
        let json_trial = calc.to_json().unwrap();
        let jbytes = export_bytes(&c, &json!({"resultId": tid}), Some(&json_trial), &|| false).unwrap();
        let json_path = xl_path("JSON试算导出", "xlsx");
        std::fs::write(&json_path, &jbytes).unwrap();
        let mut tx = open_workbook_auto(&typed_path).unwrap();
        let mut jx = open_workbook_auto(&json_path).unwrap();
        assert_eq!(tx.sheet_names(), jx.sheet_names(), "两条导出路径工作表一致");
        let trows = xl_rows(&tx.worksheet_range("账龄计算结果(2025-01-31)").unwrap());
        let jrows = xl_rows(&jx.worksheet_range("账龄计算结果(2025-01-31)").unwrap());
        assert_eq!(trows, jrows, "类型化与 JSON 试算导出的结果页逐格一致");
        let kv = xl_kv(&tx.worksheet_range("参数说明").unwrap());
        assert!(kv.get("导出性质").unwrap().contains("临时试算") && kv.get("导出性质").unwrap().contains("未写回"));
        assert_eq!(kv.get("试算标记").map(String::as_str), Some("是（临时试算，未写回）"));
        assert_eq!(kv.get("结果编号").map(String::as_str), Some(tid.as_str()));
        // 编号不符、分段篡改、输入修订变化、取消与空分段均拒绝。
        let err = export_calculated(&c, &json!({"resultId": "错编号"}), &calc, &|| false).unwrap_err().to_string();
        assert!(err.contains("不符"), "{err}");
        let mut bad = calc.clone();
        bad.result_id = "篡改编号".into();
        let err = export_calculated(&c, &json!({}), &bad, &|| false).unwrap_err().to_string();
        assert!(err.contains("不一致"), "{err}");
        let mut bad = calc.clone();
        bad.sections[1].header.as_mut().unwrap().cutoff_date = "2025-02-01".into();
        let err = export_calculated(&c, &json!({}), &bad, &|| false).unwrap_err().to_string();
        assert!(err.contains("截止日列表") || err.contains("不一致"), "{err}");
        let mut bad = calc.clone();
        let rev = bad.sections[0].header.as_ref().unwrap().input_revision;
        bad.sections[0].header.as_mut().unwrap().input_revision = rev + 1;
        let err = export_calculated(&c, &json!({}), &bad, &|| false).unwrap_err().to_string();
        assert!(err.contains("输入已变化") && err.contains("重新试算"), "{err}");
        let mut bad = calc.clone();
        bad.sections[0].header.as_mut().unwrap().limits_days = vec![30];
        let err = export_calculated(&c, &json!({}), &bad, &|| false).unwrap_err().to_string();
        assert!(err.contains("分档规则"), "{err}");
        let mut bad = calc.clone();
        bad.sections.clear();
        let err = export_calculated(&c, &json!({}), &bad, &|| false).unwrap_err().to_string();
        assert!(err.contains("没有结果段"), "{err}");
        let err = export_calculated(&c, &json!({}), &calc, &|| true).unwrap_err().to_string();
        assert!(err.contains("取消"), "{err}");
        assert!(crate::aging::store::read_header(&c).unwrap().is_none(), "试算导出不得写回");
    }

    #[test]
    fn 补正_导出日期参数严格校验() {
        let dates = vec!["2025-01-20".to_string(), "2025-01-31".to_string()];
        // 合法：省略日期、合法单日期（在已算列表内）、合法完整列表（顺序一致）与起算日。
        for ok in [
            json!({}),
            json!({"startDate": "2025-01-01"}),
            json!({"cutoffDate": "2025-01-20"}),
            json!({"cutoffDate": "2025-01-31"}),
            json!({"cutoffDates": ["2025-01-20", "2025-01-31"]}),
            json!({"startDate": "2025-01-01", "cutoffDate": "2025-01-31", "resultId": "r"}),
        ] {
            validate_export_request(&ok, "2025-01-01", &dates)
                .unwrap_or_else(|e| panic!("合法导出参数被拒 {ok}：{e}"));
        }
        // 非法：空白、带首尾空白、数字、null、布尔、对象、数组、非法真实日期、格式错。
        for bad in [
            "",
            " ",
            " 2025-01-01",
            "2025-01-01 ",
            "2025-01-01\n",
            "2025-1-1",
            "2025-02-30",
            "2025-13-01",
        ] {
            let a = json!({"startDate": bad});
            assert!(validate_export_request(&a, "2025-01-01", &dates).is_err(), "startDate={bad:?} 须拒绝");
        }
        for bad in [json!(null), json!(20250101), json!(true), json!([]), json!({})] {
            let a = json!({"startDate": bad});
            assert!(validate_export_request(&a, "2025-01-01", &dates).is_err(), "startDate={bad} 须拒绝");
        }
        for bad in [
            "",
            " ",
            " 2025-01-31",
            "2025-01-31 ",
            "2025-1-31",
            "2025-02-30",
            "2025-02-01",
        ] {
            let a = json!({"cutoffDate": bad});
            let err = validate_export_request(&a, "2025-01-01", &dates).unwrap_err().to_string();
            assert!( !err.is_empty(), "cutoffDate={bad:?} 须拒绝");
        }
        for bad in [json!(null), json!(20250131), json!(true), json!([]), json!({})] {
            let a = json!({"cutoffDate": bad});
            assert!(validate_export_request(&a, "2025-01-01", &dates).is_err(), "cutoffDate={bad} 须拒绝");
        }
        for bad in [
            json!("2025-01-20"),
            json!("2025-01-20,2025-01-31"),
            json!(20250120),
            json!(null),
            json!(true),
            json!({}),
            json!([]),
            json!([""]),
            json!([" "]),
            json!(["2025-01-20"]),
            json!(["2025-01-31", "2025-01-20"]),
            json!(["2025-01-20", "2025-01-31", "2025-02-28"]),
            json!(["2025-01-20", "2025-01-20"]),
            json!([20250120, 20250131]),
            json!(["2025-01-20", null]),
            json!(["2025-01-20", "2025-01-31 "]),
            json!(["2025-01-20", "2025-02-30"]),
            json!(["2025-01-20", "2025-01-20", "2025-01-31"]),
        ] {
            let a = json!({"cutoffDates": bad});
            assert!(validate_export_request(&a, "2025-01-01", &dates).is_err(), "cutoffDates={bad} 须拒绝");
        }
        // 单日期与列表冲突：即使两者各自合法也拒绝。
        for a in [
            json!({"cutoffDate": "2025-01-20", "cutoffDates": ["2025-01-20", "2025-01-31"]}),
            json!({"cutoffDate": "2025-01-20", "cutoffDates": []}),
            json!({"cutoffDate": null, "cutoffDates": ["2025-01-20", "2025-01-31"]}),
        ] {
            let err = validate_export_request(&a, "2025-01-01", &dates).unwrap_err().to_string();
            assert!(err.contains("二选一") || err.contains("冲突"), "{err}");
        }
        // 导出入口预检只作用于账龄导出，且按对象内字段优先的合并规则取值。
        assert!(validate_aging_export_date_args(&json!({"aging": {"cutoffDate": " "}})).is_err());
        assert!(validate_aging_export_date_args(&json!({"aging": true, "cutoffDates": "2025-01-31"})).is_err());
        assert!(validate_aging_export_date_args(&json!({"aging": true, "cutoffDates": []})).is_err());
        assert!(validate_aging_export_date_args(
            &json!({"aging": {"cutoffDate": "2025-01-31"}, "cutoffDate": 20250131})
        )
        .is_err());
        assert!(validate_aging_export_date_args(
            &json!({"aging": {"cutoffDate": "2025-01-31"}, "cutoffDate": "2025-01-31"})
        )
        .is_ok());
        assert!(validate_aging_export_date_args(
            &json!({"aging": {"cutoffDate": "2025-01-31"}, "cutoffDates": ["2025-01-31"]})
        )
        .is_err());
        assert!(validate_aging_export_date_args(&json!({"aging": false, "cutoffDate": 20250131})).is_ok());
    }

    #[test]
    fn 五丙_m7_余额批次原科目独立列() {
        let h = evidence_headers();
        for key in ["原科目编码", "原科目名称"] {
            assert_eq!(h.iter().filter(|v| v.as_str() == key).count(), 1);
        }
    }
}
