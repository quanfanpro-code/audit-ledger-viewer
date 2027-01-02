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
    "aging",
    "agingTrial",
];
// 账龄查询的视图与字段白名单：日期一律按日传入，金额在结果中为精确字符串。
const AGING_VIEWS: &[&str] = &[
    "status",
    "subjects",
    "parties",
    "sources",
    "reviews",
    "reconcile",
    "opening",
];
const AGING_FIELDS: &[&str] = &[
    "view",
    "source",
    "resultId",
    "startDate",
    "cutoffDate",
    "limitsDays",
    "includeBills",
    "subjectScope",
    "code",
    "party",
    "partyName",
    "codeName",
    "band",
    "direction",
    "side",
    "olderThanDays",
    "search",
    "index",
    "all",
    "full",
];
const AGING_TRIAL_FIELDS: &[&str] = &[
    "startDate",
    "cutoffDate",
    "cutoffDates",
    "limitsDays",
    "includeBills",
    "subjectScope",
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
pub(crate) struct StepState {
    pub(crate) epoch: Option<u64>,
    pub(crate) ticket: Option<u64>,
    // 同一账套同一组步骤内的真实类型临时试算结果，只读，不写回账套。
    pub(crate) aging_trial: Option<Arc<crate::aging::Calculated>>,
}

struct CliOptions {
    help: bool,
    input: Option<PathBuf>,
    out: Option<PathBuf>,
}

fn error_text(e: &anyhow::Error) -> String {
    format!("{e:#}")
}

// 账龄按日传参：只接受 YYYY-MM-DD 的有效日历日期，不接受年月数字。
fn aging_date(v: &Value, name: &str) -> Result<chrono::NaiveDate> {
    let s = v
        .as_str()
        .with_context(|| format!("{name} 必须为 YYYY-MM-DD 字符串"))?;
    ensure!(
        s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-',
        "{name} 必须为 YYYY-MM-DD 格式"
    );
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .with_context(|| format!("{name} 不是有效日期：{s}"))
}

fn help_data() -> Value {
    json!({
        "program": "超级小账套后台只读查账",
        "version": env!("CARGO_PKG_VERSION"),
        "exportable": "是否为正式可交付结果（非核查预览）。核查预览仍可带“预览稿”标识导出供核查。试算不写回。",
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
        "agingViews": AGING_VIEWS,
        "agingFields": AGING_FIELDS,
        "agingTrialFields": AGING_TRIAL_FIELDS,
        "agingGuide": {
            "status": "先查 state。not_calculated 尚未计算；ready 已保存，含 resultId、completedAt、cutoffDate，多期另见 cutoffDates、sections。版本过期、损坏或依据失效报错，不能当成未计算或零。",
            "results": "subjects、parties、sources、reconcile 默认 source=saved，必传 resultId 和 cutoffDate；source=trial 仅引用同账同请求的试算，多期须指定截止日。trial 表示试算未写回；preview 表示仅供核查，不能当正式结果。",
            "subjects": "按科目和方向汇总，search 搜编码或名称；可按 code、party、direction（借/贷/debit/credit，别名 side 用借/贷）、olderThanDays（严格超过）筛选。spanned 为跨阈值无法判定金额。",
            "parties": "按单位和方向汇总，search 搜单位，其他筛选同 subjects；跨科目会合并，逐科目请传 code。closing 期末，band0 起按 bandLabels 分档，opening 其中期初带入。",
            "sources": "至少指定 code 或 party，支持方向和天数筛选；band=-1 全部余额，-2 期初带入，非负为档号。partyName/codeName 用于标题。dir、rawCode、rawName、voucherKey 随行返回，期初无凭证可为空。",
            "reconcile": "对抵前原账与对抵后列示按科目、方向核对。accounts 逐户；subjectStart/subjectCutoff 含 raw、code、top、basis（原表或滚算）、control、parts、gap；partyCutoff 分户差异；startGaps 含 unknown；yearBridges 跨年断档、yearObservations 单侧零余额观察，含 raw/unit/year/previous/opening/gap/status/blocking；startDetails、cutoffDetails、blockers、notes、offsets、reclass 为明细和说明。无依据的 null 不作零。offsets、reclass 的底层整数金额单位为万分之一元。",
            "reviews": "待核实与判断记录按 rowKind 区分；无有效结果可独立查看历史，留意 staleResult、staleMessage。不能写入判断。",
            "opening": "期初设置预览，支持 startDate、limitsDays、includeBills、subjectScope；日初余额 balance、分档及依据 source。独立预览不绑定已保存编号。",
            "agingTrial": "必填 startDate，cutoffDate 与非空不重复的 cutoffDates 二选一，不得早于起算日。可选 includeBills 布尔、subjectScope 数组、limitsDays 为 1 到 36500 的严格递增整数数组（空数组为一档）。返回摘要和 resultId，多期见 sections，明细另查。",
            "paging": "六个表格视图 index 为从零起的行偏移，每页最多 512 行。all:true 或 full:true 从头取全，pages 按 index/returned 分组。count/total、totals 为整个筛选范围，returned、hasMore 为本页信息。按 cols/colKeys/colTypes 解读 rows 的 rowId 和 cells。",
            "export": "export 的 a.path 为新建绝对 .xlsx 路径，aging 为 true 或参数对象。只导出整份结果，不接受筛选、混合来源或冲突标记；返回 path、trial，预览标记见工作簿参数说明。"
        },
        "notes": [
            "只读拒绝新增、导入、改账、勾选、确认、手工拆分、保存映射、修改配置和后台拆分任务。",
            "班福分析 benford 可传四位整数 year 筛选样本月份，省略时返回全账。",
            "账龄 aging 默认读取已保存结果，view 选择状态、科目、单位、来源、核对、核实记录或期初；未计算不补算，失效拒读。",
            "账龄 agingTrial 是明确要求的临时试算：只读、不写账龄表，结果只在本请求内通过 source=trial 引用，不更新桌面计算时间。",
            "账龄导出 export 的 aging 分支：始终导出完整工作簿，包含当前结果已计算的全部截止日，每个截止日一张独立结果页及明细，不提供单选期间；已保存结果必须指定当前结果编号 resultId；可选 cutoffDate 仅核对所给日期是否为已计算截止日，不缩小导出范围；可选 cutoffDates 须为非空日期数组且与当前结果已计算截止日列表完全一致（顺序一致），不能导出未计算期间，cutoffDate 与 cutoffDates 不得同时传入；日期参数均须为合法的 YYYY-MM-DD 字符串，省略合法，空白、数字、null、非法日期、非数组、空数组及单日期与列表冲突均拒绝；同一请求、同一账套内先执行 agingTrial 后，可用 trial:true 或 source:\"trial\" 直接导出本次试算，省略 resultId 时自动使用本次试算真实编号，显式指定则须为与本次试算严格一致的非空编号；内联试算对象、跨请求、跨账套、伪造编号和已有同名文件均拒绝。",
            "账龄 opening 是期初设置预览，不计算也不写回；未指定 resultId 时不附带已保存结果编号，可按指定起算日独立预览；显式 resultId 时必须与当前结果一致且起算日、截止日与结果相符；只有 source=trial 的试算期初带试算标记与试算编号。",
            "账龄日期参数一律使用 YYYY-MM-DD；表格金额为精确十进制字符串；分页 index 从 0 开始，每页 512 行。",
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
        "aging" => {
            let view = a
                .get("view")
                .and_then(Value::as_str)
                .context("账龄查询缺少 view，请选择 status/subjects/parties/sources/reviews/reconcile/opening")?;
            ensure!(
                AGING_VIEWS.contains(&view),
                "不支持的账龄视图：{view}"
            );
            if let Some(source) = a.get("source") {
                ensure!(
                    source == "saved" || source == "trial",
                    "账龄来源 source 只能为 saved 或 trial"
                );
            }
            if let Some(v) = a.get("resultId") {
                ensure!(v.is_string(), "结果标识 resultId 必须为字符串");
            }
            for field in ["startDate", "cutoffDate"] {
                if let Some(v) = a.get(field) {
                    aging_date(v, field)?;
                }
            }
            if let Some(v) = a.get("olderThanDays") {
                ensure!(
                    v.is_u64(),
                    "账龄筛选 olderThanDays 必须为非负整数天数"
                );
            }
            if let Some(v) = a.get("index") {
                ensure!(v.is_u64(), "分页起始位置 index 必须为非负整数");
            }
            if let Some(v) = a.get("full") {
                ensure!(v.is_boolean(), "取全标记 full 必须为布尔值");
            }
            if let Some(v) = a.get("all") {
                ensure!(v.is_boolean(), "取全标记 all 必须为布尔值");
            }
            if let Some(v) = a.get("side") {
                ensure!(
                    v.as_str().is_some_and(|s| matches!(s, "" | "借" | "贷")),
                    "方向 side 只能为空、借或贷"
                );
            }
            if let Some(v) = a.get("direction") {
                ensure!(
                    v.as_str().is_some_and(|s| matches!(s, "" | "借" | "贷" | "debit" | "credit")),
                    "方向 direction 只能为空、借、贷、debit 或 credit"
                );
            }
            if let Some(v) = a.get("band") {
                ensure!(
                    v.as_i64().is_some_and(|n| n >= -2),
                    "档位 band 必须为 -2、-1 或非负整数"
                );
            }
            for field in ["code", "party", "partyName", "codeName", "search"] {
                if let Some(v) = a.get(field) {
                    ensure!(v.is_string(), "{field} 必须为字符串");
                }
            }
            if let Some(v) = a.get("limitsDays") {
                aging_limits(v)?;
            }
            if let Some(v) = a.get("includeBills") {
                ensure!(v.is_boolean(), "票据开关 includeBills 必须为布尔值");
            }
            if let Some(v) = a.get("subjectScope") {
                ensure!(v.is_array(), "subjectScope 必须为数组");
            }
        }
        "agingTrial" => {
            let start = aging_date(
                a.get("startDate").context("临时试算缺少 startDate（YYYY-MM-DD）")?,
                "startDate",
            )?;
            let has_single = a.get("cutoffDate").is_some();
            let has_list = a.get("cutoffDates").is_some();
            ensure!(
                !(has_single && has_list),
                "cutoffDate 与 cutoffDates 只能二选一"
            );
            let cutoffs = if has_single {
                vec![aging_date(
                    a.get("cutoffDate").context("临时试算缺少 cutoffDate（YYYY-MM-DD）")?,
                    "cutoffDate",
                )?]
            } else if has_list {
                let list = a
                    .get("cutoffDates")
                    .and_then(Value::as_array)
                    .context("cutoffDates 必须为日期数组")?;
                ensure!(!list.is_empty(), "cutoffDates 不能为空");
                let mut dates = Vec::with_capacity(list.len());
                for d in list {
                    dates.push(aging_date(d, "cutoffDates")?);
                }
                dates
            } else {
                anyhow::bail!("临时试算须指定 cutoffDate 或 cutoffDates（单日字段与列表二选一）");
            };
            let mut seen = std::collections::BTreeSet::new();
            for d in &cutoffs {
                ensure!(start <= *d, "起算日不能晚于截止日");
                ensure!(seen.insert(*d), "cutoffDates 不得重复（{d}）");
            }
            if let Some(v) = a.get("limitsDays") {
                aging_limits(v)?;
            }
            if let Some(v) = a.get("includeBills") {
                ensure!(v.is_boolean(), "票据开关 includeBills 必须为布尔值");
            }
            if let Some(v) = a.get("subjectScope") {
                ensure!(v.is_array(), "subjectScope 必须为数组");
            }
        }
        _ => {}
    }
    Ok(())
}

fn aging_limits(v: &Value) -> Result<()> {
    let days = v
        .as_array()
        .context("分档上限 limitsDays 必须为天数数组")?;
    let limits = days.iter().map(|day| day.as_i64().context("分档上限必须为整数天数"))
        .collect::<Result<Vec<_>>>()?;
    crate::aging::buckets::Buckets::from_limits(&limits)?;
    Ok(())
}

pub(crate) fn prepare_step(session: &Session, state: &StepState, op: &str, raw: Value) -> Result<Value> {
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
                "aging" => ensure!(
                    AGING_FIELDS.contains(&key.as_str()),
                    "账龄查询不支持参数 {key}"
                ),
                "agingTrial" => ensure!(
                    AGING_TRIAL_FIELDS.contains(&key.as_str()),
                    "账龄试算不支持参数 {key}"
                ),
                _ => (),
            }
        }
    }
    let mut a = normalize_args(session, state, raw)?;
    if EXPORT_OPS.contains(&op) {
        if op == "export" {
            crate::aging::excel::validate_aging_export_date_args(&a)?;
        }
        return Ok(a);
    }
    validate_read_args(op, &mut a)?;
    // 试算结果只属于当前账套的当前请求：来源为 trial 时必须有已完成的试算。
    if op == "aging" && a["source"] == "trial" && state.aging_trial.is_none() {
        anyhow::bail!("本请求没有可用的临时试算结果，请先执行 agingTrial");
    }
    Ok(a)
}

const AGING_PAGE: usize = 512;

struct AgingCol {
    key: String,
    label: String,
    typ: &'static str,
}

struct CliRow {
    id: String,
    cells: Vec<String>,
    kind: Value,
    voucher: Value,
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn amount_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn band_labels(limits: &[i64]) -> Vec<String> {
    // 与页面/查询视图共用同一套分档标签：空上限为一档“不限账龄”，默认六档用年。
    crate::aging::query::pretty_band_labels(limits)
}

fn aging_limits_for(session: &Session, a: &Value, state: &StepState) -> Vec<i64> {
    if a["source"].as_str() == Some("trial") {
        if let Some(t) = state.aging_trial.as_ref() {
            // 空上限是合法的一档不限账龄，必须原样保留，不能回退成默认六档。
            return t.limits_days.clone();
        }
    } else if let Some(db) = session.db.as_ref() {
        if let Ok(Some(h)) = crate::aging::store::read_header(db) {
            return h.limits_days;
        }
    }
    crate::aging::buckets::DEFAULT_LIMITS.to_vec()
}

fn push_row(cols: &[AgingCol], mut cells: Vec<String>) -> Vec<String> {
    cells.resize(cols.len(), String::new());
    cells
}

fn build_aging_table(
    view: &str,
    rows_src: &[Value],
    limits: &[i64],
) -> Result<(Vec<AgingCol>, Vec<CliRow>)> {
    let mut cols: Vec<AgingCol> = Vec::new();
    let mut out: Vec<CliRow> = Vec::new();
    match view {
        "reviews" => {
            for (key, label, typ) in [
                ("kind", "记录类型", "text"),
                ("id", "事项编号", "text"),
                ("time", "时间", "text"),
                ("object", "对象", "text"),
                ("code", "科目编码", "code"),
                ("codeName", "科目名称", "text"),
                ("amount", "金额", "amount"),
                ("decision", "决定", "text"),
                ("basis", "依据", "text"),
                ("status", "状态", "text"),
                ("from", "转出单位", "text"),
                ("to", "转入单位", "text"),
                ("date", "日期", "text"),
                ("voucherTo", "转入凭证", "text"),
                ("originalDate", "原挂账日", "text"),
                ("originalVoucher", "原凭证", "text"),
                ("share", "份额", "amount"),
            ] {
                cols.push(AgingCol { key: key.into(), label: label.into(), typ });
            }
            for (i, wrap) in rows_src.iter().enumerate() {
                let pending = wrap["__kind"] == "pending";
                let r = &wrap["data"];
                let kind = if pending { "待核实".to_owned() } else { "判断记录".to_owned() };
                let id_text = text_of(&r["id"]);
                let cells = if pending {
                    vec![
                        kind.clone(),
                        id_text.clone(),
                        String::new(),
                        text_of(&r["from"]),
                        text_of(&r["code"]),
                        text_of(&r["codeName"]),
                        amount_text(&r["amount"]),
                        String::new(),
                        text_of(&r["basis"]),
                        "待核实".to_owned(),
                        text_of(&r["from"]),
                        text_of(&r["to"]),
                        text_of(&r["date"]),
                        text_of(&r["voucherTo"]),
                        text_of(&r["originalDate"]),
                        text_of(&r["originalVoucher"]),
                        amount_text(&r["share"]),
                    ]
                } else {
                    vec![
                        kind.clone(),
                        id_text.clone(),
                        text_of(&r["time"]),
                        text_of(&r["object"]),
                        text_of(&r["code"]),
                        text_of(&r["codeName"]),
                        amount_text(&r["amount"]),
                        text_of(&r["decision"]),
                        text_of(&r["basis"]),
                        text_of(&r["status"]),
                        String::new(),
                        String::new(),
                        String::new(),
                        String::new(),
                        String::new(),
                        String::new(),
                        amount_text(&r["share"]),
                    ]
                };
                out.push(CliRow {
                    id: format!("reviews:{i}:{}:{id_text}", if pending { "P" } else { "R" }),
                    cells: push_row(&cols, cells),
                    kind: json!(kind),
                    voucher: Value::Null,
                });
            }
        }
        "opening" => {
            cols.push(AgingCol { key: "code".into(), label: "科目编码".into(), typ: "code" });
            cols.push(AgingCol { key: "name".into(), label: "科目名称".into(), typ: "text" });
            cols.push(AgingCol { key: "party".into(), label: "往来单位".into(), typ: "text" });
            cols.push(AgingCol { key: "dir".into(), label: "方向".into(), typ: "text" });
            cols.push(AgingCol { key: "balance".into(), label: "日初余额".into(), typ: "amount" });
            let labels = band_labels(limits);
            let nbands = rows_src
                .iter()
                .map(|r| r["bands"].as_array().map_or(0, Vec::len))
                .max()
                .unwrap_or(0)
                .max(labels.len());
            for i in 0..nbands {
                cols.push(AgingCol {
                    key: format!("band{i}"),
                    label: labels.get(i).cloned().unwrap_or_else(|| format!("第{}档", i + 1)),
                    typ: "amount",
                });
            }
            cols.push(AgingCol { key: "source".into(), label: "期初依据".into(), typ: "text" });
            for (i, r) in rows_src.iter().enumerate() {
                let code = text_of(&r["code"]);
                let party = text_of(&r["party"]);
                let dir = text_of(&r["dir"]);
                let mut cells = vec![
                    code.clone(),
                    text_of(&r["name"]),
                    party.clone(),
                    dir.clone(),
                    amount_text(&r["balance"]),
                ];
                let bands: Vec<String> = r["bands"]
                    .as_array()
                    .map(|l| l.iter().map(amount_text).collect())
                    .unwrap_or_default();
                for j in 0..nbands {
                    cells.push(bands.get(j).cloned().unwrap_or_default());
                }
                cells.push(text_of(&r["source"]));
                out.push(CliRow {
                    id: format!("opening:{i}:{code}:{party}:{dir}"),
                    cells: push_row(&cols, cells),
                    kind: Value::Null,
                    voucher: Value::Null,
                });
            }
        }
        _ => anyhow::bail!("不支持的账龄视图：{view}"),
    }
    Ok((cols, out))
}

fn aging_table_json(
    view: &str,
    meta: &Value,
    cols: &[AgingCol],
    full_rows: &[CliRow],
    req: &Value,
    all_rows: bool,
    result_id: Option<&str>,
    preview: Option<bool>,
) -> Result<Value> {
    let mut totals = serde_json::Map::new();
    for c in cols.iter().filter(|c| view != "reviews" && c.typ == "amount") {
        let j = cols.iter().position(|x| x.key == c.key).unwrap();
        let mut sum: i128 = 0;
        for row in full_rows {
            let text = row.cells.get(j).map(String::as_str).unwrap_or("");
            if text.is_empty() {
                continue;
            }
            sum += crate::aging::money::parse(text)? as i128;
        }
        let sealed = crate::aging::money::seal(sum)?;
        totals.insert(c.key.clone(), json!(crate::aging::money::fmt(sealed)));
    }
    let total = full_rows.len();
    let start = if all_rows {
        0
    } else {
        req["index"].as_u64().unwrap_or(0) as usize
    };
    let page: Vec<&CliRow> = if all_rows {
        full_rows.iter().collect()
    } else {
        full_rows.iter().skip(start).take(AGING_PAGE).collect()
    };
    let mut rows_json = Vec::with_capacity(page.len());
    let mut pages = Vec::new();
    if all_rows {
        let mut pos = 0usize;
        while pos < total {
            let n = (total - pos).min(AGING_PAGE);
            pages.push(json!({"index": pos, "returned": n}));
            pos += n;
        }
    }
    for row in &page {
        let mut obj = json!({
            "rowId": row.id,
            "cells": row.cells,
        });
        if !row.kind.is_null() {
            obj["rowKind"] = row.kind.clone();
        }
        if !row.voucher.is_null() {
            obj["voucherKey"] = row.voucher.clone();
        }
        rows_json.push(obj);
    }
    let mut out = meta.as_object().cloned().unwrap_or_default();
    for k in ["rows", "pending", "records", "total", "count", "index", "returned", "hasMore", "pages"] {
        out.remove(k);
    }
    out.insert("view".into(), json!(view));
    let has_result_id = out
        .get("resultId")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    if !has_result_id {
        match result_id {
            Some(rid) => {
                out.insert("resultId".into(), json!(rid));
            }
            None => {
                out.remove("resultId");
            }
        }
    }
    out.insert(
        "cols".into(),
        json!(cols.iter().map(|c| c.label.clone()).collect::<Vec<_>>()),
    );
    out.insert(
        "colKeys".into(),
        json!(cols.iter().map(|c| c.key.clone()).collect::<Vec<_>>()),
    );
    out.insert(
        "colTypes".into(),
        json!(cols
            .iter()
            .map(|c| (c.key.clone(), json!(c.typ)))
            .collect::<serde_json::Map<_, _>>()),
    );
    out.insert("totals".into(), Value::Object(totals));
    out.insert("count".into(), json!(total));
    out.insert("total".into(), json!(total));
    out.insert("index".into(), json!(start));
    out.insert("returned".into(), json!(page.len()));
    out.insert("hasMore".into(), json!(start + page.len() < total));
    out.insert("rows".into(), Value::Array(rows_json));
    if all_rows {
        out.insert("pages".into(), json!(pages));
    }
    if let Some(preview) = preview {
        out.insert("preview".into(), json!(preview));
    }
    Ok(Value::Object(out))
}

fn is_standard_aging_table(v: &Value) -> bool {
    v["cols"].as_array().is_some_and(|c| !c.is_empty())
        && v["colKeys"].as_array().is_some_and(|c| !c.is_empty())
        && v["colTypes"].is_object()
        && v["totals"].is_object()
        && v["rows"].as_array().is_some_and(|rows| {
            rows.iter().all(|r| {
                r["rowId"].as_str().is_some_and(|s| !s.is_empty()) && r["cells"].is_array()
            })
        })
}

fn aging_view_query(
    session: &mut Session,
    desk: &Desk,
    a: &Value,
    state: &StepState,
) -> Result<Value> {
    let view = a["view"].as_str().unwrap_or("status");
    let source = a["source"].as_str().unwrap_or("saved");
    if source == "saved" && matches!(view, "subjects" | "parties" | "sources" | "reconcile") {
        ensure!(
            a["resultId"].as_str().is_some_and(|s| !s.trim().is_empty()),
            "读取已保存账龄结果须指定结果编号 resultId"
        );
        ensure!(
            a["cutoffDate"].as_str().is_some_and(|s| !s.trim().is_empty()),
            "读取已保存账龄结果须指定截止日 cutoffDate"
        );
    }
    if let Some(v) = a.get("resultId") {
        let text = v.as_str().context("结果标识 resultId 必须为字符串")?;
        ensure!(!text.trim().is_empty(), "结果编号 resultId 不能为空");
        ensure!(text.trim() == text, "结果编号 resultId 不能带首尾空白");
    }
    // 已保存 opening 是期初设置预览，不是已保存结果表格：未显式指定 resultId
    // 时不得挂当前结果编号；显式指定时按真实有效性严格核对当前编号与日期，不静默替换。
    let mut saved_opening_rid: Option<String> = None;
    if source == "saved" && view == "opening" {
        let db = session.db.as_ref().context("请先打开账套")?;
        if let Some(rid) = a["resultId"].as_str() {
            let (current, dates) = match crate::aging::store::current_result(db) {
                Ok(Some((h, ds))) => (Some(h), ds),
                Ok(None) => (None, Vec::new()),
                Err(e) => anyhow::bail!("结果编号 {rid} 不符或已失效：{e}"),
            };
            ensure!(
                current.as_ref().is_some_and(|h| h.id == rid),
                "结果编号 {rid} 不符或已失效，请先读取当前状态再查询"
            );
            if let Some(h) = current.as_ref() {
                if let Some(given) = a["startDate"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    ensure!(
                        given == h.start_date,
                        "起算日 {given} 与结果起算日 {} 不符，不能用其他起算日替代",
                        h.start_date
                    );
                }
            }
            if let Some(cut) = a["cutoffDate"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                ensure!(
                    !dates.is_empty(),
                    "当前账套尚未计算账龄结果，期初预览不接受截止日 {cut}"
                );
                ensure!(
                    dates.iter().any(|d| d == cut),
                    "本结果未计算截止日 {cut}（已有截止日：{}），不能用其他日期替代",
                    dates.join("、")
                );
            }
            saved_opening_rid = Some(rid.to_owned());
        } else if let Some(cut) = a["cutoffDate"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            // 不带编号的独立期初预览不依赖失效结果：有效结果或无结果时仍核对截止日，
            // 旧结果已失效时不以其旧截止日阻断独立预览。
            match crate::aging::store::current_result(db) {
                Ok(Some((_, dates))) => ensure!(
                    dates.iter().any(|d| d == cut),
                    "本结果未计算截止日 {cut}（已有截止日：{}），不能用其他日期替代",
                    dates.join("、")
                ),
                Ok(None) => anyhow::bail!("当前账套尚未计算账龄结果，期初预览不接受截止日 {cut}"),
                Err(_) => {}
            }
        }
    }
    // 试算来源只取同一请求、同一账套的真实类型试算结果，不再复制整包 JSON；
    // 已保存来源走只读查询，标准表（科目/单位/来源/核对）直接透传，不重复分页。
    let raw = if source == "trial" {
        let calc = state
            .aging_trial
            .as_ref()
            .context("本请求没有可用的临时试算结果，请先执行 agingTrial")?;
        let db = session.db.as_ref().context("请先打开账套")?;
        crate::aging::query_trial(db, a, calc)?
    } else {
        session.act("aging", a.clone(), desk)?
    };
    if view == "status" {
        return Ok(raw);
    }
    if is_standard_aging_table(&raw) {
        return Ok(raw);
    }
    ensure!(
        matches!(view, "reviews" | "opening"),
        "不支持的账龄视图：{view}"
    );
    // 期初视图的列名必须与本次返回的分档快照一致：试算取试算快照、已保存取已存设置，
    // 不能因尚无已保存结果头就回落默认六档而把三档数据挂上六档列名。
    let limits = if view == "opening" {
        match raw["limitsDays"].as_array() {
            Some(list) => list.iter().filter_map(Value::as_i64).collect::<Vec<i64>>(),
            None => aging_limits_for(session, a, state),
        }
    } else {
        aging_limits_for(session, a, state)
    };
    let (rows_src, mut meta, total) = if view == "reviews" {
        let mut rows = Vec::new();
        if let Some(list) = raw["pending"].as_array() {
            for x in list {
                rows.push(json!({"__kind": "pending", "data": x}));
            }
        }
        if let Some(list) = raw["records"].as_array() {
            for x in list {
                rows.push(json!({"__kind": "record", "data": x}));
            }
        }
        let total = rows.len();
        (rows, raw.clone(), total)
    } else {
        let rows: Vec<Value> = raw["rows"].as_array().cloned().unwrap_or_default();
        let total = raw["total"]
            .as_u64()
            .map(|v| v as usize)
            .unwrap_or(rows.len());
        (rows, raw.clone(), total)
    };
    let mut trial_result_id: Option<String> = None;
    if source == "trial" {
        let calc = state
            .aging_trial
            .as_ref()
            .context("本请求没有可用的临时试算结果，请先执行 agingTrial")?;
        ensure!(!calc.result_id.is_empty(), "试算结果缺少结果编号");
        // 按实际请求的截止日取对应段预览；多期未指定时按各段任一预览。
        let cutoff = a["cutoffDate"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let selected = cutoff.and_then(|d| {
            calc.sections.iter().find(|p| {
                p.header
                    .as_ref()
                    .is_some_and(|h| h.cutoff_date == d)
            })
        });
        let preview = match selected {
            Some(p) => {
                p.header.as_ref().is_some_and(|h| h.preview)
                    || crate::aging::payload_preview(p)
            }
            None => calc.sections.iter().any(|p| {
                p.header.as_ref().is_some_and(|h| h.preview)
                    || crate::aging::payload_preview(p)
            }),
        };
        meta["trial"] = json!(true);
        meta["preview"] = json!(preview);
        meta["startDate"] = json!(calc.start_date);
        meta["resultId"] = json!(calc.result_id);
        trial_result_id = Some(calc.result_id.clone());
    }
    let saved_opening_without_id =
        source != "trial" && view == "opening" && saved_opening_rid.is_none();
    let result_id: Option<String> = if source == "trial" {
        trial_result_id
    } else if view == "opening" {
        saved_opening_rid.clone()
    } else {
        // 已保存 reviews 独立核实记录无需编号也可查看；仅在当前结果真实有效时挂编号，
        // 失效、清理残留或空编号一律不插入。
        session
            .db
            .as_ref()
            .and_then(|db| {
                crate::aging::store::current_result(db)
                    .ok()
                    .flatten()
                    .map(|(h, _)| h.id)
            })
            .filter(|s| !s.is_empty())
    };
    if source == "saved" && result_id.is_some() {
        let db = session.db.as_ref().context("请先打开账套")?;
        let status = match a["cutoffDate"].as_str() {
            Some(date) => crate::aging::store::status_at(db, date)?,
            None => crate::aging::store::status(db)?,
        };
        meta["trial"] = json!(false);
        meta["preview"] = status["preview"].clone();
    }
    let (cols, mut full) = build_aging_table(view, &rows_src, &limits)?;
    if full.len() != total {
        full.truncate(total);
    }
    let all_rows = a["all"] == true || a["full"] == true;
    let result_id_arg = if saved_opening_without_id {
        None
    } else {
        result_id.as_deref()
    };
    aging_table_json(view, &meta, &cols, &full, a, all_rows, result_id_arg, None)
}

fn execute_step(
    session: &mut Session,
    state: &mut StepState,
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
        return export::run(
            session,
            op,
            &a,
            state.aging_trial.as_deref(),
        );
    }
    // 账龄只读查询：已保存结果直接读；试算结果只从本组 StepState 取用并转为标准表。
    if op == "aging" {
        return aging_view_query(session, desk, &a, state);
    }
    if op == "agingTrial" {
        let db = session.db.as_ref().context("请先打开账套")?;
        let calc = crate::aging::calculate_typed_cancellable(db, &a, &|| false)?;
        let summary = calc.summary_json()?;
        // 完整试算载荷留在步骤状态，只序列化必要摘要；不写回账套。
        state.aging_trial = Some(Arc::new(calc));
        return Ok(summary);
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

pub(crate) fn run_one_step(
    session: &mut Session,
    state: &mut StepState,
    desk: &Desk,
    step: &Value,
) -> Value {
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

pub(crate) fn open_session(path: &Path) -> Result<Session> {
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

    #[test]
    fn 工作包四_帮助说明核对明细分页与错误() {
        let help = help_data().to_string();
        for key in ["yearBridges", "yearObservations", "basis", "startDetails", "cutoffDetails",
                    "subjectCutoff", "not_calculated", "版本", "all:true", "full:true", "preview"] {
            assert!(help.contains(key), "帮助缺少 {key}");
        }
        for key in ["direction", "side"] {
            assert!(prep("aging", json!({"view":"parties",key:42})).is_err());
        }
    }

    fn prep(op: &str, a: Value) -> Result<Value> {
        let session = Session::default();
        let state = StepState {
            epoch: Some(9),
            ticket: Some(4),
            aging_trial: None,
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

    #[test]
    fn 五丙_m6_份额独立且不混算() {
        let rows = [
            json!({"__kind":"pending","data":{"id":"p","amount":"10.0000"}}),
            json!({"__kind":"record","data":{"id":"r","amount":"20.0000","share":"5.0000"}}),
        ];
        let (cols, data) = build_aging_table("reviews", &rows, &[]).unwrap();
        let x = aging_table_json(
            "reviews",
            &json!({"pendingAmount":"10.0000"}),
            &cols,
            &data,
            &json!({}),
            true,
            None,
            None,
        )
        .unwrap();
        assert_eq!(x["rows"][1]["cells"][16], "5.0000");
        assert_eq!(x["totals"], json!({}));
        assert_eq!(x["pendingAmount"], "10.0000");
    }

    #[test]
    fn 五丙_m9_帮助说明预览可导出() {
        for limits in [json!([]), json!([1, 36500])] {
            aging_limits(&limits).unwrap();
        }
        for limits in [json!([0]), json!([36501])] {
            assert!(aging_limits(&limits).is_err());
        }
        let help = help_data().to_string();
        assert!(help.contains("exportable") && help.contains("预览稿"));
    }
}
