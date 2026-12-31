use super::*;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[path = "后台导出.rs"]
mod export;

const QUERY_PAGES: &[&str] = &[
    "余额",
    "序时账",
    "明细",
    "辅助余额",
    "辅助明细",
    "凭证",
    "凭证清单",
    "分录清单",
    "体检",
];
const ALL_PAGES: &[&str] = &[
    "余额",
    "序时账",
    "明细",
    "辅助余额",
    "辅助明细",
    "跨科目汇总",
    "凭证",
    "凭证清单",
    "分录清单",
    "体检",
];
const READ_OPS: &[&str] = &[
    "query",
    "page",
    "stats",
    "copyStart",
    "copyChunk",
    "voucherNav",
    "voucherAt",
    "voucherCatalog",
    "candidates",
    "info",
    "history",
    "originalList",
    "originalRows",
    "original",
    "source",
    "pendingMarks",
    "analysisPrefs",
    "finance",
    "explain",
    "auxDirectory",
    "accountNames",
    "multiDimAccounts",
    "balanceAuxChildren",
    "partyCrossSummary",
    "reports",
    "reportsMultiYear",
    "previewMapping",
    "splitOption",
    "months",
    "benford",
    "auditOverview",
    "auditPage",
    "auditMembers",
    "pairGroups",
    "pairs",
];
const EXPORT_OPS: &[&str] = &["export", "exportOriginal", "pack"];
const QUERY_FIELDS: &[&str] = &[
    "tab_id",
    "tabId",
    "exact_code",
    "exactCode",
    "leading",
    "codes",
    "exact_aux",
    "exactAux",
    "missing_dim",
    "missingDim",
    "unassigned",
    "aux_keys",
    "auxKeys",
    "aux_period_keys",
    "auxPeriodKeys",
    "business_only",
    "businessOnly",
    "red_only",
    "redOnly",
    "amount_mode",
    "amountMode",
    "amount_tol",
    "amountTol",
    "sort_keys",
    "sortKeys",
    "dim_keys",
    "dimKeys",
    "dim_filters",
    "dimFilters",
    "cross_dim",
    "crossDim",
    "page",
    "balance_mode",
    "balanceMode",
    "balance_range_key",
    "balanceRangeKey",
    "running_balance",
    "runningBalance",
    "aux_source",
    "auxSource",
    "raw_period",
    "rawPeriod",
    "audit_item",
    "auditItem",
    "audit_status",
    "auditStatus",
    "adjustments_raw",
    "adjustments",
    "from",
    "to",
    "start",
    "end",
    "code",
    "search",
    "aux",
    "number",
    "include",
    "exclude",
    "excludes",
    "include_whole",
    "includeWhole",
    "side",
    "low",
    "high",
    "voucher",
    "direct",
    "full",
    "level_mode",
    "levelMode",
    "level",
    "expand",
    "zero",
    "idle",
    "hide_all_zero",
    "hideAllZero",
    "sort",
];

#[derive(Default)]
struct StepState {
    epoch: Option<u64>,
    ticket: Option<u64>,
}

struct CliOptions {
    help: bool,
    input: Option<PathBuf>,
    out: Option<PathBuf>,
}

fn error_text(e: &anyhow::Error) -> String {
    format!("{e:#}")
}

fn help_data() -> Value {
    json!({
        "program": "超级小账套后台只读查账",
        "version": env!("CARGO_PKG_VERSION"),
        "queryFields": QUERY_FIELDS,
        "example": {"book":"C:/示例/示例.auditbook","steps":[{"op":"info"},{"op":"query","a":{"q":{"page":"序时账"}}},{"op":"page","a":{"index":0}}]},
        "usage": [
            "超级小账套.exe --cli --help",
            "超级小账套.exe --cli < 请求.json",
            "超级小账套.exe --cli 请求.json",
            "超级小账套.exe --cli 请求.json --out 新结果.json"
        ],
        "request": {
            "book": "单个账套绝对路径，配合 steps",
            "books": ["一批账套绝对路径，配合 steps"],
            "folder": "列出指定目录下的账套文件及占用状态"
        },
        "step": {"op": "只读操作名", "a": {}},
        "pages": QUERY_PAGES,
        "ops": READ_OPS,
        "exports": EXPORT_OPS,
        "notes": [
            "只读拒绝新增、导入、改账、勾选、确认、手工拆分、保存映射、修改配置和后台拆分任务。",
            "班福分析 benford 可传四位整数 year 筛选样本月份，省略时返回全账。",
            "报表强制只读，拒绝保存、编辑和关闭只读标记。",
            "查询条件只接受 Query 字段及别名，未知字段、未知页面和越权写操作会报错。",
            "每个步骤和每本账套分别报告成功或错误；任意错误以非零状态退出。",
            "结果文件只新建不覆盖，带 UTF-8 BOM；请求文件可为 UTF-8 或 UTF-16 BOM。"
        ]
    })
}

fn parse_cli_args(args: Vec<OsString>) -> Result<CliOptions> {
    let mut help = false;
    let mut input = None;
    let mut out = None;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let text = arg.to_str();
        match text {
            Some("--help") | Some("-h") | Some("/?") => help = true,
            Some("--out") => {
                ensure!(out.is_none(), "--out 只能指定一次");
                let value = iter.next().context("--out 后缺少新结果文件路径")?;
                ensure!(
                    !value.to_string_lossy().trim().is_empty(),
                    "结果文件路径不能为空"
                );
                out = Some(PathBuf::from(value));
            }
            Some("-") => {
                ensure!(input.is_none(), "只能指定一个请求文件");
            }
            Some(s) if s.starts_with('-') => anyhow::bail!("不支持的参数：{s}"),
            _ => {
                ensure!(input.is_none(), "只能指定一个请求文件");
                input = Some(PathBuf::from(arg));
            }
        }
    }
    if help && input.is_some() {
        anyhow::bail!("--help 不能与请求文件同时使用");
    }
    Ok(CliOptions { help, input, out })
}

fn decode_utf16(bytes: &[u8], conv: fn([u8; 2]) -> u16) -> Result<String> {
    ensure!(bytes.len() % 2 == 0, "请求内容编码不完整");
    let units = bytes
        .chunks_exact(2)
        .map(|c| conv([c[0], c[1]]))
        .collect::<Vec<_>>();
    String::from_utf16(&units).context("请求内容不是有效的 Unicode 文本")
}

fn decode_text(bytes: &[u8]) -> Result<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(rest.to_vec()).context("请求内容不是有效的 UTF-8 编码");
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, u16::from_be_bytes);
    }
    String::from_utf8(bytes.to_vec()).context("请求内容不是有效的 UTF-8 编码")
}

fn read_request(input: Option<&Path>) -> Result<Value> {
    let bytes = match input {
        Some(path) => {
            ensure!(path.is_file(), "请求文件不存在：{}", path.display());
            std::fs::read(path).with_context(|| format!("无法读取请求文件：{}", path.display()))?
        }
        None => {
            let mut bytes = Vec::new();
            std::io::stdin()
                .read_to_end(&mut bytes)
                .context("无法读取标准输入")?;
            bytes
        }
    };
    let text = decode_text(&bytes)?;
    serde_json::from_str(&text).context("请求不是有效的 JSON")
}

fn absolute_path(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()
            .context("无法取得当前目录")?
            .join(path))
    }
}

fn validate_query(q: &Value, require_page: bool, allowed_pages: &[&str]) -> Result<()> {
    let obj = q.as_object().context("查询条件 q 必须为 JSON 对象")?;
    for key in obj.keys() {
        ensure!(
            QUERY_FIELDS.contains(&key.as_str()),
            "查询条件包含不支持的字段：{key}"
        );
    }
    for field in ["balanceMode", "balance_mode"] {
        if let Some(mode) = obj.get(field) {
            ensure!(
                matches!(mode.as_str(), Some("" | "原表" | "推算" | "辅助汇总")),
                "不支持的余额口径"
            );
        }
    }
    if let Some(side) = obj.get("side") {
        ensure!(
            matches!(side.as_str(), Some("" | "借" | "贷")),
            "方向只能为空、借或贷"
        );
    }
    match obj.get("page") {
        Some(Value::String(page)) => {
            ensure!(ALL_PAGES.contains(&page.as_str()), "未知查询页面：{page}");
            ensure!(
                allowed_pages.contains(&page.as_str()),
                "该操作不支持页面：{page}"
            );
        }
        Some(_) => anyhow::bail!("查询页面格式无效"),
        None if require_page => anyhow::bail!("缺少查询页面"),
        None => {}
    }
    Ok(())
}

fn normalize_args(session: &Session, state: &StepState, raw: Value) -> Result<Value> {
    let mut a = match raw {
        Value::Null => json!({}),
        Value::Object(_) => raw,
        _ => anyhow::bail!("操作参数 a 必须为 JSON 对象"),
    };
    let obj = a.as_object_mut().context("操作参数 a 必须为 JSON 对象")?;
    // 单页签统一使用空 tabId，避免多步之间页签错位。
    obj.insert("tabId".into(), Value::String(String::new()));
    if let Some(Value::Object(q)) = obj.get_mut("q") {
        if q.contains_key("tabId") {
            q.insert("tabId".into(), Value::String(String::new()));
        }
        if q.contains_key("tab_id") {
            q.insert("tab_id".into(), Value::String(String::new()));
        }
    }
    if matches!(obj.get("epoch"), None | Some(Value::Null)) {
        if let Some(epoch) = state.epoch {
            obj.insert("epoch".into(), json!(epoch));
        }
    }
    if matches!(obj.get("revision"), None | Some(Value::Null)) {
        obj.insert("revision".into(), json!(session.revision));
    }
    if matches!(obj.get("ticket"), None | Some(Value::Null)) {
        if let Some(ticket) = state.ticket {
            obj.insert("ticket".into(), json!(ticket));
        }
    }
    Ok(a)
}

fn validate_read_args(op: &str, a: &mut Value) -> Result<()> {
    match op {
        "query" => {
            let q = a.get("q").context("缺少查询条件 q")?;
            if let Some(Value::String(page)) = q.get("page") {
                if page == "跨科目汇总" {
                    anyhow::bail!("跨科目汇总请使用 partyCrossSummary 操作");
                }
            }
            validate_query(q, true, QUERY_PAGES)?;
        }
        "auxDirectory" => {
            let q = a.get("q").context("缺少查询条件 q")?;
            validate_query(q, true, ALL_PAGES)?;
        }
        "partyCrossSummary" => {
            if let Some(q) = a.get("q") {
                validate_query(q, false, ALL_PAGES)?;
            }
        }
        "page" => {
            let obj = a.as_object_mut().context("操作参数格式无效")?;
            if let Some(v) = obj.get("structured") {
                ensure!(
                    v == &Value::Bool(true),
                    "分页仅支持 structured=true 的结构化结果"
                );
            }
            obj.insert("structured".into(), Value::Bool(true));
        }
        "reports" => {
            let obj = a.as_object_mut().context("操作参数格式无效")?;
            if let Some(v) = obj.get("readOnly") {
                ensure!(v == &Value::Bool(true), "只读查账中报表必须保持只读");
            }
            if let Some(v) = obj.get("save") {
                if !v.is_null() && v != &Value::Bool(false) {
                    if v == &Value::Bool(true) {
                        anyhow::bail!("只读查账中报表不能保存");
                    }
                    anyhow::bail!("报表保存参数无效");
                }
            }
            if let Some(v) = obj.get("edits") {
                ensure!(v.is_null(), "只读查账中报表不能提交修改");
            }
            obj.insert("readOnly".into(), Value::Bool(true));
        }
        "previewMapping" => {
            if let Some(v) = a.get("save") {
                if !v.is_null() && v != &Value::Bool(false) {
                    if v == &Value::Bool(true) {
                        anyhow::bail!("只读查账中映射预览不能保存");
                    }
                    anyhow::bail!("映射预览保存参数无效");
                }
            }
            if let Some(v) = a.get("edits") {
                ensure!(v.is_null(), "只读查账中映射预览不能提交修改");
            }
            if a.get("fast") == Some(&Value::Bool(true)) {
                anyhow::bail!("只读查账中映射预览不接受快速保存");
            }
        }
        "analysisPrefs" => {
            if let Some(v) = a.get("save") {
                if !v.is_null() && v != &Value::Bool(false) {
                    if v == &Value::Bool(true) {
                        anyhow::bail!("只读查账不能保存分析偏好");
                    }
                    anyhow::bail!("分析偏好保存参数无效");
                }
            }
        }
        "auditOverview" => {
            if let Some(v) = a.get("retry") {
                if !v.is_null() && v != &Value::Bool(false) {
                    if v == &Value::Bool(true) {
                        anyhow::bail!("只读查账不能执行体检重试");
                    }
                    anyhow::bail!("体检重试参数无效");
                }
            }
        }
        "benford" => {
            if let Some(v) = a.get("year") {
                ensure!(
                    v.as_u64().is_some_and(|y| (1000..=9999).contains(&y)),
                    "year 必须为四位整数年份"
                );
            }
        }
        _ => {}
    }
    Ok(())
}

fn prepare_step(session: &Session, state: &StepState, op: &str, raw: Value) -> Result<Value> {
    if !READ_OPS.contains(&op) && !EXPORT_OPS.contains(&op) {
        anyhow::bail!("只读查账不允许操作：{op}");
    }
    if let Some(fields) = raw.as_object() {
        for key in fields.keys() {
            match op {
                "benford" => ensure!(key == "year", "班福分析不支持参数 {key}"),
                "query" => ensure!(key == "q", "查询条件 {key} 请放在 q 内"),
                "page" => ensure!(
                    matches!(key.as_str(), "index" | "structured" | "epoch"),
                    "不支持的分页参数 {key}"
                ),
                _ => (),
            }
        }
    }
    let mut a = normalize_args(session, state, raw)?;
    if EXPORT_OPS.contains(&op) {
        return Ok(a);
    }
    validate_read_args(op, &mut a)?;
    Ok(a)
}

fn execute_step(
    session: &mut Session,
    state: &StepState,
    op: &str,
    raw: Value,
    desk: &Desk,
) -> Result<Value> {
    let mut a = prepare_step(session, state, op, raw)?;
    if op == "copyStart" {
        if a.get("mode").is_none() {
            a["mode"] = json!("筛选结果");
        }
        if a.get("rects").is_none() {
            a["rects"] = json!([]);
        }
    }
    if matches!(op, "page" | "copyChunk" | "voucherAt" | "explain") {
        if let Some(i) = a.get("index") {
            ensure!(
                i.as_u64().is_some_and(|i| i <= i64::MAX as u64),
                "起始位置无效"
            );
        }
    }
    if EXPORT_OPS.contains(&op) {
        return export::run(session, op, &a);
    }
    let year = if op == "benford" {
        a.get("year").and_then(Value::as_u64)
    } else {
        None
    };
    let mut data = session.act(op, a, desk)?;
    filter_benford_year(&mut data, year);
    Ok(data)
}

fn filter_benford_year(data: &mut Value, year: Option<u64>) {
    let Some(year) = year else { return };
    let prefix = year.to_string();
    if let Some(Value::Object(counts)) = data.get_mut("counts") {
        counts.retain(|key, _| key.starts_with(&prefix));
    }
}

fn update_state(state: &mut StepState, data: &Value) {
    if let Some(epoch) = data.get("epoch").and_then(Value::as_u64) {
        state.epoch = Some(epoch);
    }
    if let Some(ticket) = data.get("ticket").and_then(Value::as_u64) {
        state.ticket = Some(ticket);
    }
}

fn step_error(op: &str, message: impl Into<String>) -> Value {
    json!({"op": op, "ok": false, "error": message.into()})
}

fn run_one_step(session: &mut Session, state: &mut StepState, desk: &Desk, step: &Value) -> Value {
    let Some(obj) = step.as_object() else {
        return step_error("", "步骤必须为 JSON 对象");
    };
    let op_text = obj.get("op").and_then(Value::as_str).unwrap_or("");
    for key in obj.keys() {
        if key != "op" && key != "a" {
            return step_error(op_text, format!("步骤包含不支持的字段：{key}"));
        }
    }
    let Some(op) = obj
        .get("op")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return step_error("", "步骤缺少操作名 op");
    };
    let a = obj.get("a").cloned().unwrap_or(Value::Null);
    match execute_step(session, state, op, a, desk) {
        Ok(data) => {
            update_state(state, &data);
            let mut result = json!({"op": op, "ok": true, "data": data});
            if let Some(args) = step.get("a") {
                result["a"] = args.clone();
            }
            if op == "page" {
                let count = session.tabs[0].table.len();
                let start = step["a"]["index"].as_u64().unwrap_or(0) as usize;
                let n = result["data"]["rows"].as_array().map_or(0, Vec::len);
                result["page"] = json!({"index":start,"returned":n,"total":count,"hasMore":start.saturating_add(n)<count});
            }
            result
        }
        Err(e) => step_error(op, error_text(&e)),
    }
}

fn open_session(path: &Path) -> Result<Session> {
    ensure!(path.is_file(), "账套文件不存在，请重新选择");
    let key = windows::file_key(path, false)?;
    let lease = windows::Lease::acquire(key)?;
    let connection = db::cli_snapshot(path)?;
    let mut session = Session::default();
    session.path = path.to_path_buf();
    session.db = Some(connection);
    session.lease = Some(lease);
    Ok(session)
}

fn run_book(path: &Path, steps: &[Value]) -> Value {
    let book = path.to_string_lossy().to_string();
    match open_session(path) {
        Err(e) => json!({"book": book, "ok": false, "results": [], "error": error_text(&e)}),
        Ok(mut session) => {
            let desk = Desk::default();
            let mut state = StepState::default();
            let mut results = Vec::with_capacity(steps.len());
            let mut all_ok = true;
            for step in steps {
                let result = run_one_step(&mut session, &mut state, &desk, step);
                if result.get("ok") != Some(&Value::Bool(true)) {
                    all_ok = false;
                }
                results.push(result);
                // 前一步失败后不能沿用上一次查询的表格继续导出。
                if !all_ok {
                    break;
                }
            }
            json!({"book": book, "ok": all_ok, "results": results})
        }
    }
}

fn process_request(req: Value) -> Value {
    match process_request_inner(req) {
        Ok(v) => v,
        Err(e) => json!({"ok": false, "error": error_text(&e)}),
    }
}

fn process_request_inner(req: Value) -> Result<Value> {
    let obj = req.as_object().context("请求必须是 JSON 对象")?;
    for key in obj.keys() {
        ensure!(
            matches!(key.as_str(), "book" | "books" | "steps" | "folder"),
            "请求包含不支持的字段：{key}"
        );
    }
    if obj.contains_key("folder") {
        ensure!(obj.len() == 1, "folder 请求不能同时包含其他字段");
        let folder = obj
            .get("folder")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("folder 必须为非空目录路径")?;
        let dir = absolute_path(Path::new(folder))?;
        ensure!(dir.is_dir(), "账套文件夹不存在或不可用：{}", dir.display());
        let mut session = Session::default();
        session.window.folder = dir;
        let data = session.window.list(None)?;
        return Ok(json!({"ok": true, "data": data}));
    }
    let (paths, steps_value) = if let Some(book) = obj.get("book") {
        ensure!(!obj.contains_key("books"), "book 与 books 不能同时指定");
        let book = book
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("book 必须为非空路径字符串")?;
        let steps = obj.get("steps").context("缺少 steps")?;
        (vec![PathBuf::from(book)], steps)
    } else if let Some(books) = obj.get("books") {
        let list = books.as_array().context("books 必须为路径字符串数组")?;
        ensure!(!list.is_empty(), "books 不能为空");
        let mut paths = Vec::with_capacity(list.len());
        for item in list {
            let book = item
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("books 中每项必须为非空路径字符串")?;
            paths.push(PathBuf::from(book));
        }
        let steps = obj.get("steps").context("缺少 steps")?;
        (paths, steps)
    } else {
        anyhow::bail!("请求需指定 book、books 或 folder");
    };
    let steps = steps_value.as_array().context("steps 必须为数组")?;
    ensure!(!steps.is_empty(), "请至少指定一个查账步骤");
    let mut outcomes = Vec::with_capacity(paths.len());
    let mut all_ok = true;
    for raw_path in paths {
        let path = absolute_path(&raw_path)?;
        let outcome = run_book(&path, steps);
        if outcome.get("ok") != Some(&Value::Bool(true)) {
            all_ok = false;
        }
        outcomes.push(outcome);
    }
    Ok(json!({"ok": all_ok, "books": outcomes}))
}

fn write_new_result(path: &Path, value: &Value) -> Result<()> {
    let text = serde_json::to_string(value).context("结果序列化失败")?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("请选用可写目录和未使用的新文件名：{}", path.display()))?;
    let result = (|| -> Result<()> {
        file.write_all(&[0xEF, 0xBB, 0xBF])
            .context("写入结果文件失败")?;
        file.write_all(text.as_bytes())
            .context("写入结果文件失败")?;
        file.write_all(b"\n").context("写入结果文件失败")?;
        file.sync_all().context("保存结果文件失败")?;
        Ok(())
    })();
    result
}

fn write_stdout(value: &Value) -> bool {
    let Ok(text) = serde_json::to_string(value) else {
        return false;
    };
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes()).is_ok() && out.write_all(b"\n").is_ok() && out.flush().is_ok()
}

pub(crate) fn run(args: Vec<std::ffi::OsString>) -> i32 {
    let cli = match parse_cli_args(args) {
        Ok(cli) => cli,
        Err(e) => {
            let value = json!({"ok": false, "error": error_text(&e)});
            let _ = write_stdout(&value);
            return 1;
        }
    };
    if let Some(target) = &cli.out {
        if let Err(e) = export::out_path(&json!({"path":target})).and_then(|p| {
            ensure!(
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("json")),
                "请指定新的 .json 文件"
            );
            Ok(())
        }) {
            write_stdout(&json!({"ok":false,"error":error_text(&e)}));
            return 1;
        }
    }
    let result = if cli.help {
        json!({"ok": true, "data": help_data()})
    } else {
        match read_request(cli.input.as_deref()) {
            Ok(req) => process_request(req),
            Err(e) => {
                let value = json!({"ok": false, "error": error_text(&e)});
                let _ = write_stdout(&value);
                return 1;
            }
        }
    };
    let ok = result.get("ok") == Some(&Value::Bool(true));
    if let Some(out_path) = cli.out.as_deref() {
        if let Err(e) = write_new_result(out_path, &result) {
            let value =
                json!({"ok": false, "error": format!("结果文件写入失败：{}", error_text(&e))});
            let _ = write_stdout(&value);
            return 1;
        }
    }
    if !write_stdout(&result) {
        return 1;
    }
    if ok {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prep(op: &str, a: Value) -> Result<Value> {
        let session = Session::default();
        let state = StepState {
            epoch: Some(9),
            ticket: Some(4),
        };
        prepare_step(&session, &state, op, a)
    }

    fn temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "后台查账-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn 班福年份校验仅接受可选四位整数() {
        assert!(prep("benford", json!({})).is_ok());
        assert_eq!(prep("benford", json!({"year": 2025})).unwrap()["year"], 2025);
        for bad in [
            json!({"year": "2025"}),
            json!({"year": 2025.0}),
            json!({"year": 2025.5}),
            json!({"year": -2025}),
            json!({"year": null}),
            json!({"year": 202}),
            json!({"year": 10000}),
            json!({"year": true}),
            json!({"year": [2025]}),
        ] {
            assert!(prep("benford", bad.clone()).is_err(), "{bad}");
        }
        for field in ["from", "to", "month", "q", "tabId", "revision", "unknown"] {
            assert!(prep("benford", json!({(field): 2025})).is_err(), "{field}");
        }
        assert!(prep("benford", json!({"year": 2025, "month": 1})).is_err());
    }

    #[test]
    fn 班福年份只过滤counts且无年份不改() {
        let full = json!({
            "counts": {
                "202412": {"1002": [1,0,0,0,0,0,0,0,0]},
                "202501": {"1002": [2,0,0,0,0,0,0,0,0]},
                "202512": {"6001": [0,1,0,0,0,0,0,0,0]},
                "202601": {"1002": [3,0,0,0,0,0,0,0,0]}
            },
            "names": {"1002": "银行存款", "6001": "主营业务收入"},
            "parents": {"1002": ""},
            "built": 4,
            "saveNotice": ""
        });
        let mut filtered = full.clone();
        filter_benford_year(&mut filtered, Some(2025));
        assert_eq!(
            filtered["counts"],
            json!({
                "202501": {"1002": [2,0,0,0,0,0,0,0,0]},
                "202512": {"6001": [0,1,0,0,0,0,0,0,0]}
            })
        );
        assert_eq!(filtered["built"], 4);
        assert_eq!(filtered["names"], full["names"]);
        assert_eq!(filtered["parents"], full["parents"]);
        assert_eq!(filtered["saveNotice"], full["saveNotice"]);

        let mut untouched = full.clone();
        filter_benford_year(&mut untouched, None);
        assert_eq!(untouched, full);

        let mut none_hit = full.clone();
        filter_benford_year(&mut none_hit, Some(2030));
        assert_eq!(none_hit["counts"], json!({}));
        assert_eq!(none_hit["built"], 4);
    }

    #[test]
    fn 只读白名单拒绝关键写入和未知操作() {
        for op in [
            "mark",
            "config",
            "commit",
            "new",
            "open",
            "close",
            "startup",
            "folderOpen",
            "chooseFolder",
            "newWindow",
            "pickDir",
            "bulkOpen",
            "restorePending",
            "tags",
            "template",
            "discard",
            "split",
            "auditAck",
            "auditUnack",
            "patchMapping",
            "manual",
            "partyImport",
            "saveTrends",
            "pick",
            "reload",
            "recognize",
            "preview",
            "folderList",
            "未知操作",
        ] {
            let err = prep(op, json!({})).unwrap_err().to_string();
            assert!(err.contains("不允许"), "{op}: {err}");
        }
        for op in [
            "query",
            "page",
            "stats",
            "voucherNav",
            "voucherAt",
            "voucherCatalog",
            "candidates",
            "info",
            "history",
            "originalList",
            "originalRows",
            "original",
            "source",
            "pendingMarks",
            "analysisPrefs",
            "finance",
            "explain",
            "auxDirectory",
            "accountNames",
            "multiDimAccounts",
            "balanceAuxChildren",
            "partyCrossSummary",
            "reports",
            "reportsMultiYear",
            "previewMapping",
            "splitOption",
            "months",
            "benford",
            "auditOverview",
            "auditPage",
            "auditMembers",
            "pairGroups",
            "pairs",
        ] {
            assert!(READ_OPS.contains(&op), "只读白名单缺少 {op}");
        }
    }

    #[test]
    fn 报表只读试算保留但拒绝混写与保存() {
        for (op, a) in [
            (
                "reports",
                json!({"readOnly": false, "from": 202601, "to": 202612}),
            ),
            (
                "reports",
                json!({"readOnly": "true", "from": 202601, "to": 202612}),
            ),
            ("reports", json!({"readOnly": true, "save": true})),
            ("reports", json!({"save": true})),
            ("reports", json!({"readOnly": true, "edits": [{"id": 1}]})),
            ("reports", json!({"edits": []})),
            ("analysisPrefs", json!({"save": true, "alerts": false})),
            ("analysisPrefs", json!({"save": "true"})),
            ("auditOverview", json!({"retry": true})),
            (
                "previewMapping",
                json!({"year": 2026, "version": "一般企业·新准则", "patch": {"1002": "货币资金"}, "save": true}),
            ),
            (
                "previewMapping",
                json!({"year": 2026, "version": "一般企业·新准则", "edits": [{}]}),
            ),
            (
                "previewMapping",
                json!({"year": 2026, "version": "一般企业·新准则", "fast": true}),
            ),
        ] {
            assert!(prep(op, a.clone()).is_err(), "{op} {a}");
        }
        let trial = prep(
            "reports",
            json!({"from": 202601, "to": 202612, "settings": {"forms": {}}}),
        )
        .unwrap();
        assert_eq!(trial["readOnly"], true);
        assert_eq!(trial["settings"]["forms"], json!({}));
        let prefs = prep("analysisPrefs", json!({"save": false})).unwrap();
        assert_eq!(prefs["tabId"], "");
        let overview = prep("auditOverview", json!({"retry": false})).unwrap();
        assert_eq!(overview["revision"], 0);
    }

    #[test]
    fn 查询校验字段页面并自动补全页签状态() {
        assert!(prep("query", json!({})).is_err());
        assert!(prep("query", json!({"from":202501,"q":{"page":"序时账"}})).is_err());
        assert!(prep("query", json!({"q":{"page":"余额","balanceMode":"误写"}})).is_err());
        assert!(prep("query", json!({"q":{"page":"明细","side":"误写"}})).is_err());
        assert!(prep("query", json!({"q": {}})).is_err());
        assert!(prep("query", json!({"q": {"page": "不存在"}})).is_err());
        assert!(prep("query", json!({"q": {"page": 1}})).is_err());
        assert!(prep(
            "query",
            json!({"q": {"page": "序时账", "unknownFilter": true}})
        )
        .is_err());
        let cross = prep("query", json!({"q": {"page": "跨科目汇总"}}))
            .unwrap_err()
            .to_string();
        assert!(cross.contains("partyCrossSummary"), "{cross}");
        let v = prep(
            "query",
            json!({"q": {"page": "序时账", "exactCode": true, "hideAllZero": true, "amountTol": 0}}),
        )
        .unwrap();
        assert_eq!(v["q"]["page"], "序时账");
        assert_eq!(v["tabId"], "");
        assert_eq!(v["revision"], 0);
        assert!(prep("auxDirectory", json!({"q": {}})).is_err());
        let aux = prep(
            "auxDirectory",
            json!({"q": {"page": "辅助余额", "from": 202601, "to": 202612}}),
        )
        .unwrap();
        assert_eq!(aux["revision"], 0);
        assert!(prep("page", json!({"index": 0, "structured": false})).is_err());
        let page = prep("page", json!({"index": 0})).unwrap();
        assert_eq!(page["structured"], true);
        assert_eq!(page["epoch"], 9);
        assert_eq!(page["tabId"], "");
        let explain = prep(
            "explain",
            json!({"index": 0, "kind": 1, "from": 202601, "to": 202612, "tabId": "old", "q": {"tabId": "old2"}}),
        )
        .unwrap();
        assert_eq!(explain["tabId"], "");
        assert_eq!(explain["epoch"], 9);
        assert_eq!(explain["revision"], 0);
        assert_eq!(explain["ticket"], 4);
        assert_eq!(explain["q"]["tabId"], "");
    }

    #[test]
    fn 请求拒绝空请求并逐账套隔离错误() {
        assert_eq!(process_request(json!({}))["ok"], false);
        assert_eq!(
            process_request(json!({"extra": 1, "book": "甲.auditbook", "steps": []}))["ok"],
            false
        );
        assert_eq!(
            process_request(json!({"folder": "", "steps": []}))["ok"],
            false
        );
        assert_eq!(
            process_request(
                json!({"book": "甲.auditbook", "books": ["乙.auditbook"], "steps": []})
            )["ok"],
            false
        );
        assert_eq!(
            process_request(json!({"book": "甲.auditbook", "steps": {}}))["ok"],
            false
        );
        let dir = temp_path("缺失目录");
        let missing = dir.join("不存在.auditbook");
        let one = process_request(json!({"book": missing, "steps": [{"op": "info"}]}));
        assert_eq!(one["ok"], false);
        let books = one["books"].as_array().unwrap();
        assert_eq!(books.len(), 1);
        assert_eq!(books[0]["ok"], false);
        assert!(books[0]["error"].as_str().unwrap().contains("不存在"));
        assert!(books[0]["results"].as_array().unwrap().is_empty());
        let many = process_request(json!({"books": [missing, missing], "steps": [{"op": "info"}]}));
        assert_eq!(many["books"].as_array().unwrap().len(), 2);
        assert_eq!(many["books"][1]["ok"], false);
    }

    #[test]
    fn 打开失败不执行后续步骤() {
        let dir = temp_path("步骤");
        let missing = dir.join("不存在.auditbook");
        let value = process_request(json!({
            "book": missing,
            "steps": [{"op": "info"}]
        }));
        assert_eq!(value["books"][0]["results"].as_array().unwrap().len(), 0);
        // 打开失败时不执行任何步骤；畸形请求仍返回结构化错误。
        let bad = process_request(
            json!({"book": missing, "steps": [{"op": "query", "a": {"q": {"page": "序时账"}}}]}),
        );
        assert_eq!(bad["ok"], false);
        assert!(bad["books"][0]["error"]
            .as_str()
            .unwrap()
            .contains("不存在"));
    }

    #[test]
    fn 结果文件只新建带中文路径和编码标记() {
        let dir = temp_path("中文结果");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("查账结果.json");
        let value = json!({"ok": true, "data": "中文"});
        write_new_result(&path, &value).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        let text = decode_text(&bytes).unwrap();
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back, value);
        assert!(write_new_result(&path, &json!({"ok": false})).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn 输入文本识别编码与标记() {
        let text = "{\"folder\":\"中文目录\"}";
        let utf8_bom = [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat();
        assert_eq!(decode_text(&utf8_bom).unwrap(), text);
        let mut utf16_le = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            utf16_le.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_text(&utf16_le).unwrap(), text);
        let mut utf16_be = vec![0xFE, 0xFF];
        for unit in text.encode_utf16() {
            utf16_be.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(decode_text(&utf16_be).unwrap(), text);
    }

    #[test]
    fn 目录列出复用窗口列表() {
        let dir = temp_path("目录");
        std::fs::create_dir_all(&dir).unwrap();
        let value = process_request(json!({"folder": dir.to_string_lossy()}));
        assert_eq!(value["ok"], true);
        assert_eq!(value["data"], json!([]));
    }
}
