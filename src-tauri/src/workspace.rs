use crate::{
    db::{
        self, audit,
        query::{self, Query, Table},
    },
    exporter::{offer_csv, Rect, Selection},
    importer::{self, mapping, read, Batch},
};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        Arc, Mutex,
    },
};
use tauri::{Manager, State};
#[path = "批量建账.rs"]
mod batch;
#[path = "账套窗口.rs"]
mod windows;
#[path = "后台查账.rs"]
pub(crate) mod cli;
#[test]
fn 账套窗口_占用保护与失败保留原账() -> Result<()> {
    let dir = std::env::current_dir()?.join(format!(
        "target/窗口-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir)?;
    let desk = Desk::default();
    let mut first = Session::default();
    let mut second = Session::default();
    let a = first.act("new", json!({"dir":dir,"name":"甲"}), &desk)?;
    let b = second.act("new", json!({"dir":dir,"name":"乙"}), &desk)?;
    second.window.folder = dir.clone();
    let request = json!({"file":"甲.auditbook"});
    assert!(format!("{:?}", second.act("folderOpen", request.clone(), &desk)).contains("其他窗口"));
    assert_eq!(second.summary()?["path"], b["path"]);
    first.act("close", json!({}), &desk)?;
    assert_eq!(second.act("folderOpen", request, &desk)?["path"], a["path"]);
    Ok(())
}
#[derive(Default, Clone)]
pub struct Desk {
    inner: Arc<Mutex<Session>>,
    app: Option<tauri::AppHandle>,
    job: Arc<AtomicU64>,
    writers: Arc<std::sync::RwLock<()>>,
    jobs: Arc<Mutex<std::collections::HashMap<String, std::sync::Weak<AtomicU64>>>>,
}
fn tab_id(a: &Value) -> &str {
    a["tabId"]
        .as_str()
        .or_else(|| a["q"]["tabId"].as_str())
        .or_else(|| a["q"]["tab_id"].as_str())
        .unwrap_or("")
}
#[derive(Default)]
struct Tab {
    id: String,
    finance: Option<Arc<crate::analysis::Suite>>,
    finance_id: u64,
    nav: query::VoucherNav,
    table: Arc<Table>,
    q: Query,
    epoch: u64,
    copy: Option<Selection>,
}
#[derive(Default)]
pub(crate) struct Session {
    directory: Option<query::VoucherIndex>,
    aux_cache: Arc<AuxCache>,
    reports: crate::analysis::ReportCache,
    suites: crate::analysis::Cache<String, crate::analysis::Suite>,
    tabs: std::collections::VecDeque<Tab>,
    revision: u64,
    serial: u64,
    analysis: crate::counterpart::jobs::Job,
    pub(crate) db: Option<Connection>,
    path: PathBuf,
    batch: Batch,
    generation: batch::Generation,
    window: windows::Window,
    lease: Option<windows::Lease>,
}
fn dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("超级小账套文件", &["auditbook"])
}
fn new_book_path(dir: &str, name: &str) -> Result<PathBuf> {
    ensure!(!dir.trim().is_empty(), "请选择账套存储目录");
    let dir = PathBuf::from(dir);
    ensure!(dir.is_dir(), "账套存储目录不存在，请重新选择文件夹");
    let name = name.trim();
    let stem = match name.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("auditbook") => stem,
        _ => name,
    };
    ensure!(!stem.is_empty(), "请输入账套名称");
    ensure!(!stem.ends_with([' ', '.']), "账套名称不能以空格或句点结尾");
    ensure!(
        !stem
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c)),
        r#"账套名称不能包含 \ / : * ? " < > | 或控制字符"#
    );
    Ok(dir.join(format!("{stem}.auditbook")))
}
fn publish(tmp: &std::path::Path, path: &std::path::Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    let wide = |p: &std::path::Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (src, dst) = (wide(tmp), wide(path));
    if unsafe { MoveFileW(src.as_ptr(), dst.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
fn finance_request(mut a: Value) -> Result<Value> {
    let fields = a.as_object_mut().context("分析请求格式无效")?;
    for field in [
        "tabId",
        "jobId",
        "ticket",
        "force",
        "index",
        "revision",
        "finance",
        "exportScope",
        "rowsSelected",
        "colsSelected",
        "rects",
    ] {
        fields.remove(field);
    }
    if fields.get("batch") == Some(&Value::Bool(false)) {
        fields.remove("batch");
    }
    a.sort_all_objects();
    Ok(a)
}

fn finance_until(a: &Value, suite: &crate::analysis::Suite) -> i64 {
    let end = suite.periods.iter().map(|p| p.to).max().unwrap_or(999999);
    end.max(db::saved::finance_horizon(a))
}

fn rects(a: &Value) -> Result<Vec<Rect>> {
    Ok(serde_json::from_value(a["rects"].clone())?)
}
impl Session {
    #[cfg(test)]
    pub(crate) fn cached_analysis(&self) -> Option<(Arc<Value>, Arc<crate::analysis::Suite>)> {
        Some((
            self.reports.front()?.1.clone(),
            self.suites.front()?.1.clone(),
        ))
    }

    fn activate(&mut self, a: &Value) -> &mut Tab {
        let id = tab_id(a);
        let tab = self
            .tabs
            .iter()
            .position(|x| x.id == id)
            .and_then(|i| self.tabs.remove(i))
            .unwrap_or_else(|| Tab {
                id: id.into(),
                ..Default::default()
            });
        self.tabs.push_front(tab);
        // 旧版逐月排名会额外打开十二个分析页签，单独限额，避免扩大大账簿缓存。
        let (mut finance, mut ledger) = (0, 0);
        self.tabs.retain(|t| {
            if t.finance.is_some() && t.epoch == 0 {
                finance += 1;
                finance <= 16
            } else {
                ledger += 1;
                ledger <= 6
            }
        });
        self.tabs.front_mut().unwrap()
    }
    fn current(&self, a: &Value) -> Result<()> {
        let tab = self.tabs.front().context("请刷新页签")?;
        ensure!(tab.id == tab_id(a) && tab.epoch != 0, "请刷新页签");
        ensure!(a["epoch"].as_u64() == Some(tab.epoch), "结果已更新，请重试");
        Ok(())
    }
    fn summary(&self) -> Result<Value> {
        let Some(c) = &self.db else {
            return Ok(Value::Null);
        };
        // 一次读取去重后的原始期间和累计范围，不向前端传逐笔数据。
        #[derive(Default, serde::Serialize)]
        struct Year {
            from: i64,
            to: i64,
            cumulative: std::collections::BTreeSet<(i64, i64)>,
            adjustments: Vec<String>,
            missing: Vec<i64>,
        }
        let mut years = std::collections::BTreeMap::<i64, Year>::new();
        let mut periods = Vec::<[String; 1]>::new();
        let mut stmt = c.prepare(&format!(
            "SELECT p,rawp,p FROM entries WHERE k NOT IN ('B','H')
            UNION {} ORDER BY p,rawp",
            db::balance::BALANCE_PERIODS
        ))?;
        let mut rs = stmt.query([])?;
        while let Some(r) = rs.next()? {
            let (p, raw, first) = (
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            );
            if p == 0 {
                continue;
            }
            let end = p.min(p / 100 * 100 + 12);
            let start = first.min(end);
            let y = years.entry(p / 100).or_insert_with(|| Year {
                from: start,
                to: end,
                missing: (1..=12).collect(),
                ..Default::default()
            });
            y.from = y.from.min(start);
            y.to = y.to.max(end);
            if start < end {
                y.cumulative.insert((start, end));
            }
            if p == end {
                y.missing.retain(|m| !(start % 100..=end % 100).contains(m));
            }
            if periods.last().is_none_or(|x| x[0] != raw) {
                if p > end {
                    y.adjustments.push(raw.clone());
                }
                periods.push([raw]);
            }
        }
        for y in years.values_mut() {
            y.missing
                .retain(|m| (y.from % 100..=y.to % 100).contains(m));
        }
        let start = years.values().next().map_or(0, |y| y.from);
        let end = years.values().next_back().map_or(0, |y| y.to);
        // 打开账套和刷新体检时只取菜单名称，不生成财务报表。
        let saved = db::setting(c, &format!("制度:{}", end / 100))?;
        let profit_title = crate::reports::VERSIONS[saved.as_str()][3]
            .as_str()
            .unwrap_or("利润表");
        Ok(
            json!({"revision":self.revision,"profitTitle":profit_title,"path":self.path,"org":db::setting(c,"单位")?,"book":db::setting(c,"账簿")?,"start":start,"end":end,
                "hasSources":c.query_row("SELECT EXISTS(SELECT 1 FROM sources WHERE raw IS NOT NULL)",[],|r|r.get::<_,bool>(0))?, "estimate":db::balance::enabled(c)?, "journalOnly":audit::journal_only(c)?,
                "periods":periods,"years":years}),
        )
    }
    fn selection(&self, a: &Value) -> Result<Selection> {
        self.current(a)?;
        let tab = &self.tabs[0];
        let mode = a["mode"].as_str().unwrap_or("选区");
        let c = self.db.as_ref().context("请打开账套")?;
        let t = if mode == "整表" {
            let mut q = tab.q.clone();
            q.start.clear();
            q.end.clear();
            q.include.clear();
            q.exclude.clear();
            q.excludes.clear();
            q.number.clear();
            q.search.clear();
            q.low.clear();
            q.high.clear();
            q.red_only = false;
            q.amount_tol.clear();
            q.side.clear();
            q.idle = false;
            q.zero = false;
            q.hide_all_zero = false;
            q.level_mode.clear();
            q.level = usize::MAX;
            Arc::new(query::query(c, &q)?)
        } else {
            self.tabs[0].table.clone()
        };
        let mut selection = Selection::new(c, t, &rects(a)?, mode)?;
        selection.net = a["net"] == true;
        Ok(selection)
    }
    pub(crate) fn act(&mut self, op: &str, a: Value, job: &Desk) -> Result<Value> {
        if matches!(
            op,
            "query"
                | "voucherNav"
                | "voucherAt"
                | "finance"
                | "page"
                | "stats"
                | "mark"
                | "copyStart"
                | "copyChunk"
        ) {
            self.activate(&a);
        }
        let changed = matches!(
            op,
            "restorePending"
                | "auditAck"
                | "auditUnack"
                | "commit"
                | "config"
                | "tags"
                | "patchMapping"
                | "partyImport"
                | "manual"
        ) || op == "analysisPrefs" && a["save"] == true
            || op == "reports"
                && a["readOnly"] != true
                && (a["save"] == true || a["edits"].is_array());
        // 修订和账套切换都不能跨用旧结果。首次打开报表也可能写入年度表样。
        if changed
            || op == "template"
            || op == "split" && a["auto"].is_boolean()
            || op == "reports" && a["readOnly"] != true
            || op == "finance" && a["force"] == true
        {
            self.reports.clear();
            self.suites.clear();
        }
        let result = self.execute(op, a, job)?;
        if changed {
            self.revision += 1;
            self.aux_cache = Default::default();
            self.tabs.clear();
            if matches!(op, "commit" | "config") {
                self.directory = None;
            }
            if op == "config" {
                return self.summary();
            }
        }
        Ok(result)
    }
    pub(crate) fn finance_ticket(&self, a: &Value) -> Result<u64> {
        let ticket = a["ticket"]
            .as_u64()
            .filter(|n| *n > 0)
            .context("请刷新分析")?;
        ensure!(
            a.get("revision").is_none() || a["revision"] == self.revision,
            "请刷新分析"
        );
        Ok(ticket)
    }

    pub(crate) fn finance_for_tab(&mut self, a: &Value) -> Result<Arc<crate::analysis::Suite>> {
        let ticket = self.finance_ticket(a)?;
        let tab = self.activate(a);
        if tab.finance_id == ticket {
            if let Some(suite) = &tab.finance {
                return Ok(suite.clone());
            }
        }
        let request = finance_request(a.clone())?;
        let c = self.db.as_ref().context("请先打开账套")?;
        let basis = db::saved::finance_basis(c, &request)?;
        let key = request.to_string();
        let suite = crate::analysis::cached(&mut self.suites, format!("{basis}:{key}"), || {
            db::saved::read::<crate::analysis::Suite>(c, "财务", &key, &basis)
                .filter(|s| s.valid())
                .context("请刷新分析")
        })?;
        self.tabs[0].finance_id = ticket;
        self.tabs[0].finance = Some(suite.clone());
        Ok(suite)
    }

    fn execute(&mut self, op: &str, a: Value, job: &Desk) -> Result<Value> {
        let index = a["index"].as_u64().unwrap_or(0) as usize;
        let id = a["id"].as_i64().unwrap_or_default();
        let key = a["key"].as_str().unwrap_or_default();
        if op == "explain" {
            return self.finance_for_tab(&a)?.explain(index);
        }
        if op.starts_with("bulk") && op != "bulkOpen" {
            return self.generation.act(op, index);
        }
        if op == "pickDir" {
            return Ok(json!(rfd::FileDialog::new()
                .set_title("请选择新账套的存储目录")
                .pick_folder()));
        }
        match op {
            "bookFolder" => return Ok(json!(self.window.folder)),
            "chooseFolder" => return self.window.choose(),
            "folderList" => return self.window.list(self.lease.as_ref()),
            "newWindow" => return self.window.launch(a["file"].as_str().unwrap_or_default()),
            _ => (),
        }
        if matches!(
            op,
            "open" | "new" | "close" | "startup" | "bulkOpen" | "folderOpen"
        ) {
            let path = match op {
                "bulkOpen" => Some(self.generation.completed(index)?),
                "open" => dialog().set_title("打开已有账套（.auditbook）").pick_file(),
                "new" if a.get("dir").is_some() || a.get("name").is_some() => Some(new_book_path(
                    a["dir"].as_str().unwrap_or_default(),
                    a["name"].as_str().unwrap_or_default(),
                )?),
                "new" => dialog()
                    .set_title("新建账套：请选择账套存储目录并命名（非导入客户Excel）")
                    .set_file_name("新建账套.auditbook")
                    .save_file(),
                "startup" => self.window.startup()?,
                "folderOpen" => Some(
                    self.window
                        .resolve(a["file"].as_str().unwrap_or_default())?,
                ),
                _ => None,
            };
            if path.is_none() && op != "close" {
                return self.summary();
            }
            let mut next = Session {
                revision: self.revision + 1,
                serial: self.serial,
                ..Default::default()
            };
            if let Some(p) = path {
                let new = op == "new";
                if new {
                    ensure!(!p.try_exists()?, "该目录下已存在同名账套，请换一个账套名称");
                    ensure!(
                        p.extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("auditbook")),
                        "请选择 .auditbook 账套文件"
                    );
                } else {
                    ensure!(p.is_file(), "账套文件不存在，请重新选择");
                }
                let key = windows::file_key(&p, new)?;
                if self.lease.as_ref().is_some_and(|l| l.key == key) {
                    return self.summary();
                }
                let opened = windows::Lease::acquire(key.clone()).and_then(|lease| {
                    next.lease = Some(lease);
                    db::open_checked(&p, !new).map_err(anyhow::Error::msg)
                });
                next.db = Some(match opened {
                    Ok(db) => db,
                    Err(e) => {
                        if new && p.metadata().is_ok_and(|m| m.len() == 0)
                            && windows::file_key(&p, false).is_ok_and(|k| k == key)
                        {
                            std::fs::remove_file(&p).with_context(|| format!("{e}，清理新建空文件失败"))?;
                        }
                        return Err(e);
                    }
                });
                next.path = p;
            }
            let summary = next.summary()?;
            job.cancel(None);
            self.analysis.stop();
            next.window = std::mem::take(&mut self.window);
            if next.db.is_some() {
                next.window.previous = next.path.clone()
            }
            *self = next;
            if let Some(window) = job.app.as_ref().and_then(|app| app.get_webview_window("main")) {
                // 与账套名单同名，只有成功切换才更新当前窗口。
                let title = self.path.file_stem().and_then(|s| s.to_str()).unwrap_or("超级小账套");
                let _ = window.set_title(title);
            }
            return Ok(summary);
        }
        if op == "copyStart" {
            let sel = self.selection(&a)?;
            let count = sel.count;
            self.tabs[0].copy = Some(sel);
            return Ok(json!(count));
        }
        if matches!(
            op,
            "voucherNav" | "voucherAt" | "page" | "stats" | "mark" | "copyChunk"
        ) {
            self.current(&a)?
        }
        let c = self.db.as_mut().context("请先打开账套")?;
        match op {
            "pendingMarks" => audit::pending_marks(c),
            "restorePending" => audit::restore_pending(c, id, key),
            "analysisPrefs" => crate::analysis::settings(c, &a),
            "partyImport" => crate::analysis::import(c),
            "finance" => {
                let force = a["force"] == true;
                let request = finance_request(a)?;
                let key = request.to_string();
                let mut reuse = "内存";
                let mut notice = "";
                let basis = db::saved::finance_basis(c, &request)?;
                let memory_key = format!("{basis}:{key}");
                let suite = crate::analysis::cached(&mut self.suites, memory_key, || {
                    if !force {
                        if let Some(saved) =
                            db::saved::read::<crate::analysis::Suite>(c, "财务", &key, &basis)
                                .filter(|s| s.valid())
                        {
                            reuse = "账套";
                            return Ok(saved);
                        }
                    }
                    reuse = "新算";
                    let suite =
                        crate::analysis::Suite::build_cached(c, &request, &mut self.reports)?;
                    let end = finance_until(&request, &suite);
                    if request["kind"] == 7 && db::saved::finance_basis(c, &request)? != basis {
                        notice = "对方科目拆分结果已更新，刷新可查看新结果。";
                    } else if db::saved::write(c, "财务", &key, &basis, end, &suite).is_err() {
                        notice = db::saved::NOTICE
                    }
                    Ok(suite)
                })?;
                let mut data = suite.data();
                data["reuse"] = json!(reuse);
                data["saveNotice"] = json!(notice);
                self.serial += 1;
                self.tabs[0].finance_id = self.serial;
                data["revision"] = json!(self.revision);
                data["ticket"] = json!(self.tabs[0].finance_id);
                self.tabs[0].finance = Some(suite);
                Ok(data)
            }
            "auxDirectory" => self.aux_cache.page(c, &a, self.revision),
            "accountNames" => query::account_names(c, false),
            "multiDimAccounts" => db::balance::multi_dim_accounts(c),
            "balanceAuxChildren" => db::balance::aux_children_for(
                c,
                a["code"].as_str().unwrap_or_default(),
                a["from"].as_i64().unwrap_or(0),
                a["to"].as_i64().unwrap_or(0),
                a["dimBy"].as_str().unwrap_or(""),
                a["rangeKey"].as_str().unwrap_or(""),
            ),
            "partyCrossSummary" => db::balance::party_cross_summary(c, &a),
            "voucherCatalog" => query::voucher_catalog(c, &a),
            "reportsMultiYear" => crate::reports::reports_multi_year(c, &a),
            "previewMapping" => crate::reports::preview_mapping_change(c, &a),
            "patchMapping" => crate::reports::patch_mapping(c, &a),
            "reports" => crate::reports::run(c, &a),
            "splitOption" => Ok(json!(db::setting(c, "自动拆分")? == "1")),
            "months" => crate::monthly::run(c, &a),
            "saveTrends" => {
                ensure!(
                    a["bookPath"] == json!(self.path) && a["revision"] == self.revision,
                    "账套已切换，请重新查看"
                );
                crate::monthly::save_trends(c, &a)
            }
            "benford" => db::saved::benford(c),
            "auditAck" | "auditUnack" => {
                ensure!(
                    a.get("revision").is_none() || a["revision"] == self.revision,
                    "账套已更新，请刷新体检后重新展开"
                );
                let pending = audit::acknowledge(c, &a, op == "auditUnack")?;
                Ok(json!({"revision":self.revision + 1,"pending":pending}))
            }
            "auditOverview" | "auditMembers" | "auditPage" => {
                if op == "auditOverview" && a["retry"] == true {
                    audit::try_again(c)?;
                }
                audit_read(c, op, &a, self.revision)
            }
            "tags" => {
                let tx = c.transaction()?;
                let result = crate::closing::edit(&tx, &a)?;
                audit::refresh_where(
                    &tx,
                    &format!("p/100=(SELECT p/100 FROM entries WHERE id={id})"),
                )?;
                tx.commit()?;
                Ok(result)
            }
            "pairGroups" => crate::counterpart::jobs::groups(c, &a),
            "pairs" => crate::counterpart::jobs::list(c, &a),
            "manual" => crate::counterpart::jobs::manual(c, &a),
            "original" => Ok(json!(crate::counterpart::lines(c, key)?
                .into_iter()
                .map(|r| json!([r.id, r.name, query::money(r.net()), r.code]))
                .collect::<Vec<_>>())),
            "split" => {
                if let Some(auto) = a["auto"].as_bool() {
                    db::put(c, "自动拆分", if auto { "1" } else { "0" })?;
                }
                if a["start"] == true {
                    self.analysis.start(self.path.clone(), key.into(), job.app.clone());
                } else if a["stop"] == true {
                    self.analysis.stop()
                }
                Ok(json!(self.analysis.status()))
            }

            "info" => self.summary(),
            "config" => {
                let tx = c.transaction()?;
                if let Some(on) = a["estimate"].as_bool() {
                    db::put(&tx, db::balance::OPTION, if on { "1" } else { "" })?;
                }
                for field in ["单位", "账簿"] {
                    if let Some(v) = a[field].as_str() {
                        ensure!(!v.trim().is_empty(), "单位或账簿不能为空");
                        db::put(&tx, field, v.trim())?
                    }
                }
                if !key.is_empty() {
                    db::put(
                        &tx,
                        &format!("rule:{key}"),
                        a["rule"].as_str().unwrap_or(""),
                    )?;
                    importer::dimensions(&tx, "entries")?;
                    audit::refresh_where(&tx, &format!("code={}", query::quote(key)))?;
                }
                tx.commit()?;
                Ok(Value::Null)
            }
            "pack" => {
                if let Some(p) = dialog()
                    .set_title("另存完整账套")
                    .set_file_name("复核副本.auditbook")
                    .save_file()
                {
                    db::pack(c, &p)?;
                    Ok(json!(p))
                } else {
                    Ok(Value::Null)
                }
            }
            "pick" | "reload" => {
                let mut sheets = vec![];
                let mut old = vec![];
                if op == "pick" {
                    let Some(paths) = rfd::FileDialog::new()
                        .set_title("选择要导入的客户账簿（科目余额表/序时账/辅助账）")
                        .add_filter("账表", &["xlsx", "xlsm", "xlsb", "xls", "csv"])
                        .pick_files()
                    else {
                        return Ok(Value::Null);
                    };
                    for p in paths {
                        sheets.extend(
                            read::read(&p)
                                .with_context(|| format!("无法导入文件 {}", p.display()))?,
                        )
                    }
                } else {
                    for n in serde_json::from_value::<Vec<i64>>(a["ids"].clone())? {
                        let (s, card) = importer::raw(c, n)?;
                        sheets.push(s);
                        old.push(card);
                    }
                }
                ensure!(
                    !sheets.is_empty(),
                    "所选文件没有可导入的账表，清洗核对表已跳过"
                );
                self.batch = Batch::new(c, sheets)?;
                for (i, card) in old.into_iter().enumerate() {
                    let mut current = mapping::identify(
                        c,
                        &self.batch.sheets[i],
                        card.header,
                        card.depth,
                        false,
                    )?;
                    // 重新试算仍保留手工指定。旧版自动匹配的月份不能覆盖当前原表证据。
                    if (card.matched.is_empty() || card.matched.starts_with("年度 "))
                        && !card.period.is_empty()
                    {
                        current.period = card.period;
                        current.start_period = card.start_period;
                        current.matched = card.matched;
                        current.year = card.year;
                    }
                    current.cover = card.cover;
                    current.cumulative = card.cumulative;
                    self.batch.cards[i] = current;
                }
                Ok(json!(self.batch.cards))
            }
            "recognize" => {
                let s = self.batch.sheets.get(index).context("请先选择来源")?;
                Ok(json!(mapping::identify(
                    c,
                    s,
                    a["header"].as_u64().unwrap_or(0) as usize,
                    a["depth"].as_u64().unwrap_or(0) as usize,
                    true
                )?))
            }
            "preview" => {
                self.batch.cards = serde_json::from_value(a["cards"].clone())?;
                let result = self.batch.preview(c);
                if a["review"] == true {
                    return Ok(match result {
                        Ok(t) => json!({"cards":self.batch.cards,"trial":t}),
                        Err(e) => json!({"cards":self.batch.cards,"error":importer::message(&e)}),
                    });
                }
                result
            }
            "discard" => {
                self.batch = Batch::default();
                importer::clear(c)?;
                Ok(Value::Null)
            }
            "commit" => {
                job.cancel(None);
                self.analysis.stop();
                let rules = a
                    .get("rules")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()?
                    .unwrap_or_default();
                let choices: Vec<crate::reports::导入映射::Choice> = a
                    .get("mapping")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()?
                    .unwrap_or_default();
                let value =
                    self.batch
                        .commit_with_rules(c, key, &rules, &choices, a["defer"] == true)?;
                if let Some(on) = a["auto"].as_bool() {
                    db::put(c, "自动拆分", if on { "1" } else { "0" })?;
                }
                if db::setting(c, "自动拆分")? == "1" {
                    self.analysis.start(self.path.clone(), String::new(), job.app.clone());
                }
                self.batch = Batch::default();

                Ok(value)
            }
            "history" => importer::history(c),
            "template" => {
                let tx = c.transaction()?;
                if let Some(v) = a["mapping"].as_str() {
                    let mut template: mapping::Template = serde_json::from_str(v)?;
                    template.2 = 2;
                    tx.execute(
                        "INSERT OR REPLACE INTO templates VALUES(?,?)",
                        [key, &serde_json::to_string(&template)?],
                    )?;
                } else {
                    tx.execute("DELETE FROM templates WHERE sig=?", [key])?;
                }
                tx.commit()?;
                Ok(Value::Null)
            }
            "originalList" => Ok(json!(audit::sets(
                c,
                "SELECT id,file,sheet,created FROM sources WHERE raw IS NOT NULL ORDER BY id DESC"
            )?)),
            "originalRows" | "exportOriginal" => {
                let (s, _) = importer::raw(c, id)?;
                if op == "exportOriginal" {
                    let Some(path) = rfd::FileDialog::new()
                        .add_filter("工作簿", &["xlsx"])
                        .set_file_name("原表.xlsx")
                        .save_file()
                    else {
                        return Ok(Value::Null);
                    };
                    ensure!(!path.exists(), "请另选新文件名，以免覆盖原件");
                    let mut book = rust_xlsxwriter::Workbook::new();
                    let sheet = book.add_worksheet();
                    for (i, row) in s.rows.iter().enumerate() {
                        for (j, cell) in row.iter().enumerate() {
                            if !cell.is_empty() {
                                sheet.write_string(i.try_into()?, j.try_into()?, cell)?;
                            }
                        }
                    }
                    let bytes = book.save_to_buffer()?;
                    let mut f = std::fs::File::create_new(&path)?;
                    f.write_all(&bytes)?;
                    f.sync_all()?;
                    return Ok(json!(path));
                }
                let offset = a["offset"].as_u64().unwrap_or(0) as usize;
                let search = a["search"].as_str().unwrap_or("").trim();
                let mut count = 0;
                let mut rows = Vec::new();
                for (i, row) in s.rows.iter().enumerate() {
                    if !search.is_empty() && !row.iter().any(|cell| cell.contains(search)) {
                        continue;
                    }
                    if count >= offset && rows.len() < 100 {
                        rows.push((i + 1, row));
                    }
                    count += 1;
                }
                Ok(json!({"count":count,"rows":rows,"total":s.rows.len()}))
            }
            "source" => {
                let (s, card) = importer::raw(c, id)?;
                let code = card
                    .fields
                    .iter()
                    .position(|k| k == "科目编码")
                    .and_then(|i| s.rows.get(index.checked_sub(1)?)?.get(i));
                let trace = s
                    .trace
                    .iter()
                    .skip(1)
                    .filter(|r| code.is_some() && r.first() == code)
                    .collect::<Vec<_>>();
                let choice = code.and_then(|k| s.handoff.as_ref()?.choices.get(k));
                let members=card.aux_groups.iter().find(|g|g.lines.contains(&(index as i64))).map(|g|
                    g.lines.iter().map(|&line|json!({"line":line,"row":s.rows.get((line as usize).saturating_sub(1))})).collect::<Vec<_>>()
                );
                Ok(
                    json!({"labels":card.labels,"row":s.rows.get(index.saturating_sub(1)),"file":s.file,"sheet":s.sheet,"line":index,"members":members,"trace":trace,"traceLabels":s.trace.first(),"choice":choice,"metadata":s.handoff.as_ref().map(|h|&h.meta)}),
                )
            }
            "voucherNav" | "voucherAt" => {
                let tab = &mut self.tabs[0];
                tab.nav.navigate(
                    c,
                    self.directory.as_ref().context("请先查询序时账")?,
                    &tab.table,
                    &a,
                    op == "voucherAt",
                )
            }
            "query" => {
                let q: Query = serde_json::from_value(a["q"].clone())?;
                let tab = &mut self.tabs[0];
                let table = query::query(c, &q)?;
                if table.lines && table.len() > 0 && q.page != "凭证" && self.directory.is_none()
                {
                    self.directory = Some(query::VoucherIndex::load(c)?);
                }
                tab.table = Arc::new(table);
                tab.nav = Default::default();
                tab.q = q;
                self.serial += 1;
                tab.epoch = self.serial;
                tab.copy = None;
                let mut v = tab.table.info();
                v["epoch"] = json!(tab.epoch);
                v["revision"] = json!(self.revision);
                v["tabId"] = json!(tab.id);
                Ok(v)
            }
            "page" => {
                if !tab_id(&a).is_empty() || a["structured"] == true {
                    self.tabs[0].table.page(c, index)
                } else {
                    Ok(json!(self.tabs[0].table.read(c, index, 512)?))
                }
            }
            "candidates" => Ok(json!(query::candidates(
                c,
                a["no"].as_str().unwrap_or(""),
                key,
                id
            )?)),
            "mark" => {
                audit::mark_details(
                    c,
                    a["kind"].as_str().unwrap_or(""),
                    key,
                    a["tag"].as_str(),
                    a["note"].as_str(),
                )?;
                Ok(Value::Null)
            }
            "copyChunk" => Ok(json!(self.tabs[0]
                .copy
                .as_ref()
                .context("复制已取消")?
                .copy(c, index)?)),
            "stats" => Selection::new(c, self.tabs[0].table.clone(), &rects(&a)?, "选区")?.stats(c),
            _ => anyhow::bail!("未知操作"),
        }
    }
}
// 每次换账套或修订都会换一个缓存实例。相同范围的并发搜索只建立一次目录。
type Directory = std::collections::BTreeMap<String, Vec<String>>;
type DirectorySlot = Arc<std::sync::OnceLock<Result<Directory, String>>>;
#[derive(Default)]
struct AuxCache(Mutex<std::collections::VecDeque<(String, DirectorySlot)>>);
impl AuxCache {
    fn page(&self, c: &Connection, a: &Value, revision: u64) -> Result<Value> {
        let mut q: Query = serde_json::from_value(a["q"].clone())?;
        if q.page == "跨科目汇总" {
            q.code.clear();
            q.exact_code = false;
        }
        q.dim_filters.sort();
        let key = json!([
            c.path(),
            revision,
            q.page,
            q.from,
            q.to,
            q.raw_period,
            q.balance_mode,
            q.balance_range_key,
            q.aux_source,
            q.adjustments_raw,
            q.code,
            q.exact_code,
            q.dim_filters,
            q.aux,
            q.aux_keys,
            q.aux_period_keys,
            q.business_only,
            q.exact_aux
        ])
        .to_string();
        let slot = {
            let mut cache = self
                .0
                .lock()
                .map_err(|_| anyhow::anyhow!("辅助目录缓存异常"))?;
            let entry = cache
                .iter()
                .position(|x| x.0 == key)
                .and_then(|i| cache.remove(i))
                .unwrap_or_else(|| (key, Default::default()));
            cache.push_front(entry);
            cache.truncate(6);
            cache[0].1.clone()
        };
        let map = slot
            .get_or_init(|| Self::scan(c, &q).map_err(|e| e.to_string()))
            .as_ref()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let dim = a["dim"].as_str().unwrap_or("");
        let keyword = a["keyword"].as_str().unwrap_or("").trim().to_lowercase();
        let offset = a["offset"].as_u64().unwrap_or(0) as usize;
        let fold = keyword.chars().any(char::is_lowercase);
        let mut total = 0;
        let mut items = vec![];
        if let Some(values) = map.get(dim) {
            for value in values {
                if !keyword.is_empty()
                    && !value.contains(&keyword)
                    && (!fold || !value.to_lowercase().contains(&keyword))
                {
                    continue;
                }
                if total >= offset && items.len() < 200 {
                    items.push(value)
                }
                total += 1;
            }
        }
        Ok(
            json!({"dims":map.keys().filter(|k|k.as_str()!="@party").collect::<Vec<_>>(),"items":items,"total":total,"revision":revision}),
        )
    }
    fn scan(c: &Connection, q: &Query) -> Result<Directory> {
        use db::balance::{aux_flows, dimensions};
        use std::collections::{BTreeMap, HashSet};
        let mut terms = vec![];
        if q.page == "辅助明细" || q.from == 0 || !q.raw_period.is_empty() {
            terms.push(format!("p>={}", q.from));
        } else {
            // 余额查询保留本年滚算用到的分录标签，即使原表未单列该组合。
            let jan = q.from / 100 * 100 + 1;
            terms.push(format!(
                "(p>={} OR (p>={jan} AND ((k='H' AND closing IS NOT NULL) OR
                  (k!='H' AND code IN (SELECT code FROM entries WHERE k='H' AND cover>=0
                    AND p BETWEEN {jan} AND {jan}+11 AND firstp BETWEEN {jan} AND {} AND firstp<p)))))",
                q.from, q.from
            ));
        }
        if q.to > 0 {
            let end = q.to + if q.to % 100 == 12 { 87 } else { 0 };
            terms.push(format!(
                "(p<={end} OR (k='H' AND opening IS NOT NULL AND {}))",
                db::balance::cumulative_basis(end)
            ));
        }
        if !q.code.is_empty() {
            terms.push(crate::db::balance::code_filter(&q));
        }
        if !q.raw_period.is_empty() {
            terms.push(format!("rawp={}", query::quote(&q.raw_period)))
        }
        if let Some(keys) = &q.adjustments_raw {
            terms.push(format!(
                "(p%100<=12 OR rawp IN ({}))",
                keys.iter()
                    .map(|k| query::quote(k))
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
        let direct = match (q.page.as_str(), q.aux_source.as_str()) {
            ("辅助余额", _) if q.balance_mode == "原表" => {
                terms.push(format!(
                    "(firstp||':'||rawp)={}",
                    query::quote(&q.balance_range_key)
                ));
                Some("k='H'")
            }
            ("辅助明细", "主账") => Some("k='J'"),
            ("辅助明细", "辅助账") => Some("k='A'"),
            _ => None,
        };
        let (kinds, dims) = if let Some(kind) = direct {
            (kind.to_string(), "coalesce(dims,'')".to_string())
        } else {
            let mut kinds = aux_flows(c)?;
            if q.page != "辅助明细" {
                kinds = format!("({kinds} OR (k='H' AND cover>=0 AND dims!=''))");
            }
            (kinds, audit::effective("entries").to_string())
        };
        if q.page == "辅助明细" && q.business_only {
            terms.push(db::balance::BUSINESS_ONLY.into());
        }
        let mut stmt = c.prepare(&format!(
            "SELECT {dims},p FROM entries WHERE {kinds} AND {}",
            terms.join(" AND ")
        ))?;
        let mut rows = stmt.query([])?;
        let mut map = BTreeMap::<String, HashSet<String>>::new();
        let mut bytes = 0;
        while let Some(row) = rows.next()? {
            let ds = row.get_ref(0)?.as_str()?;
            if !q.matches_dims(ds) || !q.matches_member(row.get(1)?, ds) {
                continue;
            }
            for (k, v) in dimensions(ds)
                .filter_map(|s| s.split_once(':'))
                .filter(|(k, v)| !k.is_empty() && !v.is_empty())
            {
                for key in [
                    Some(k),
                    (q.page == "跨科目汇总" && crate::importer::parse::party_kind(k))
                        .then_some("@party"),
                ]
                .into_iter()
                .flatten()
                {
                    if !map.contains_key(key) {
                        bytes += key.len() + 128;
                        map.insert(key.to_owned(), HashSet::new());
                    }
                    let set = map.get_mut(key).unwrap();
                    let v = importer::dims::decode(v);
                    if !set.contains(v.as_ref()) {
                        bytes += v.len() + 64;
                        ensure!(
                            bytes <= 32 * 1024 * 1024,
                            "辅助目录超过容量，请缩小期间或选择科目"
                        );
                        set.insert(v.into_owned());
                    }
                }
            }
        }
        Ok(map
            .into_iter()
            .map(|(k, set)| {
                let mut values = set.into_iter().collect::<Vec<_>>();
                values.sort_unstable();
                (k, values)
            })
            .collect())
    }
}
fn audit_read(c: &Connection, op: &str, a: &Value, revision: u64) -> Result<Value> {
    ensure!(
        op == "auditOverview" || a["revision"].as_u64() == Some(revision),
        "账套已更新，请重新查询体检事项"
    );
    let mut result = match op {
        "auditOverview" => audit::overview(c)?,
        "auditPage" => query::audit_page(c, a)?,
        _ => audit::members(c, a)?,
    };
    result["revision"] = json!(revision);
    Ok(result)
}

#[tauri::command]
pub async fn ledger(
    app: tauri::AppHandle,
    state: State<'_, Desk>,
    op: String,
    a: Value,
) -> Result<Value, String> {
    let mut desk = state.inner().clone();
    desk.app = Some(app.clone());
    let child = op == "startup" && windows::spawned();
    let response = tauri::async_runtime::spawn_blocking(move || {
        if matches!(
            op.as_str(),
            "auxDirectory" | "auditOverview" | "auditPage" | "auditMembers"
        ) {
            // 在锁内固定只读快照，查询和组装分页结果时不占用账套会话。
            let read = || -> Result<Value> {
                let session = desk
                    .inner
                    .lock()
                    .map_err(|_| anyhow::anyhow!("账套会话异常"))?;
                let revision = session.revision;
                ensure!(session.db.is_some(), "请先打开账套");
                if op == "auditOverview" && a["retry"] == true {
                    audit::try_again(session.db.as_ref().unwrap())?;
                }
                let c = Connection::open_with_flags(
                    &session.path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )?;
                crate::db::resources::tune(&c, 1)?;
                c.execute_batch("BEGIN;SELECT version FROM schema_version")?;
                let cache = session.aux_cache.clone();
                drop(session);
                if op == "auxDirectory" {
                    return cache.page(&c, &a, revision);
                }
                audit_read(&c, &op, &a, revision)
            };
            return read().map_err(|e| format!("{e:#}"));
        }
        desk.inner
            .lock()
            .map_err(|_| "账套会话异常".to_string())?
            .act(&op, a, &desk)
            .map_err(|e| match op.as_str() {
                "pick" | "reload" | "preview" | "recognize" | "commit" | "template" | "discard" => {
                    importer::message(&e)
                }
                _ => format!("{e:#}"),
            })
    })
    .await
    .map_err(|_| "操作未完成，请重试".to_string())?;
    if child && response.as_ref().is_err_and(|e| e.contains("其他窗口")) {
        app.exit(0);
    }
    response
}
#[tauri::command]
pub fn stop_job(state: State<'_, Desk>, job_id: Option<Value>) {
    state.cancel(job_id)
}
impl Desk {
    pub(crate) fn cancel(&self, job_id: Option<Value>) {
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = job_id {
            if let Some(counter) = jobs.get(&id.to_string()).and_then(|x| x.upgrade()) {
                counter.fetch_add(1, SeqCst);
            }
            return;
        }
        self.job.fetch_add(1, SeqCst);
        for counter in jobs.values().filter_map(|v| v.upgrade()) {
            counter.fetch_add(1, SeqCst);
        }
        drop(jobs);
        // 已进入写盘的任务清理完临时输出后，才允许切换账套。
        drop(self.writers.write().unwrap_or_else(|e| e.into_inner()));
    }
    pub(crate) fn write_export(
        &self,
        path: &std::path::Path,
        data: &[u8],
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let _writing = self
            .writers
            .read()
            .map_err(|_| anyhow::anyhow!("导出任务异常"))?;
        check()?;
        let tmp = path.with_file_name(format!(
            ".ledger-{}-{}.part",
            std::process::id(),
            NEXT.fetch_add(1, SeqCst)
        ));
        let mut file = std::fs::File::create_new(&tmp)?;
        let result = (|| -> Result<()> {
            for chunk in data.chunks(256 * 1024) {
                check()?;
                file.write_all(chunk)?;
            }
            check()?;
            file.sync_all()?;
            drop(file);
            // 同目录发布与取消互斥，目标文件被其他程序抢先创建时禁止覆盖。
            let _guard = self
                .jobs
                .lock()
                .map_err(|_| anyhow::anyhow!("导出任务异常"))?;
            check()?;
            publish(&tmp, path)
        })();
        if result.is_err() {
            std::fs::remove_file(&tmp).context("未能清理本次导出临时文件")?;
        }
        result
    }
    pub(crate) fn export_job(&self, id: &Value) -> Result<(Arc<AtomicU64>, u64), String> {
        let mut jobs = self.jobs.lock().map_err(|_| "导出任务异常")?;
        let counter = if id.is_null() {
            self.job.clone()
        } else {
            jobs.retain(|_, v| v.strong_count() > 0);
            let counter = jobs
                .get(&id.to_string())
                .and_then(|v| v.upgrade())
                .unwrap_or_default();
            jobs.insert(id.to_string(), Arc::downgrade(&counter));
            counter
        };
        let generation = counter.fetch_add(1, SeqCst) + 1;
        Ok((counter, generation))
    }
}
#[tauri::command]
pub async fn save_table(
    state: State<'_, Desk>,
    a: Value,
    progress: tauri::ipc::Channel<usize>,
) -> Result<Value, String> {
    let desk = state.inner().clone();
    let (job, n) = desk.export_job(&a["jobId"])?;
    tauri::async_runtime::spawn_blocking(move || save_snapshot(desk, job, n, a, progress))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}
fn save_snapshot(
    desk: Desk,
    job: Arc<AtomicU64>,
    n: u64,
    a: Value,
    progress: tauri::ipc::Channel<usize>,
) -> Result<Value> {
    let inner = &desk.inner;
    let check = || -> Result<()> {
        ensure!(n == job.load(SeqCst), "已取消导出");
        Ok(())
    };
    check()?;
    let tick = |i| {
        check()?;
        progress.send(i)?;
        Ok(())
    };
    if a["finance"] == true || a["snapshot"].is_object() {
        let mut notice = "";
        let suite = if a["finance"] == true {
            let mut s = inner.lock().map_err(|_| anyhow::anyhow!("账套读取失败"))?;
            ensure!(
                matches!(
                    a["exportScope"].as_str(),
                    Some("整表" | "选区" | "搜索筛选")
                ),
                "请明确导出范围"
            );
            if a["batch"] == true {
                s.finance_ticket(&a)?;
                ensure!(a["exportScope"] == "整表", "合并导出须使用整表");
                let mut c = Connection::open_with_flags(
                    &s.path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )?;
                crate::db::resources::tune(&c, 1)?;
                c.execute_batch("BEGIN;SELECT version FROM schema_version")?;
                let stamp = (s.path.clone(), s.revision);
                let mut reports = s.reports.clone();
                drop(s);
                let mut request = a.clone();
                if let Some(fields) = request.as_object_mut() {
                    for k in ["jobId", "tabId", "ticket", "revision"] {
                        fields.remove(k);
                    }
                }
                request.sort_all_objects();
                let key = request.to_string();
                let basis = db::saved::finance_basis(&c, &request)?;
                if let Some(saved) =
                    db::saved::read::<crate::analysis::Suite>(&c, "合并导出", &key, &basis)
                        .filter(|s| s.valid())
                {
                    Some(Arc::new(saved))
                } else {
                    let suite = crate::analysis::Suite::build_cached(&mut c, &a, &mut reports)?;
                    drop(c);
                    let session = inner.lock().map_err(|_| anyhow::anyhow!("账套读取失败"))?;
                    if session.path == stamp.0 && session.revision == stamp.1 {
                        let db = session.db.as_ref().context("账套已关闭")?;
                        let end = finance_until(&request, &suite);
                        if db::saved::finance_basis(db, &request)? == basis {
                            if db::saved::write(db, "合并导出", &key, &basis, end, &suite).is_err()
                            {
                                notice = "本次合并分析未保存，下次将重新计算。";
                            }
                        }
                    }
                    Some(Arc::new(suite))
                }
            } else {
                Some(s.finance_for_tab(&a)?)
            }
        } else {
            None
        };
        check()?;
        let Some(path) = rfd::FileDialog::new()
            .add_filter("工作簿", &["xlsx"])
            .set_file_name("财务分析.xlsx")
            .save_file()
        else {
            return Ok(Value::Null);
        };
        ensure!(
            !path.exists()
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("xlsx")),
            "请选择未使用的 XLSX 文件名"
        );
        check()?;
        let data = if let Some(suite) = suite {
            crate::analysis::excel::render(&suite.graph, &suite.sheets, &a, tick)?
        } else {
            crate::analysis::excel::snapshot(&a["snapshot"], tick)?
        };
        desk.write_export(&path, &data, check)?;
        return Ok(json!({"path":path,"saveNotice":notice}));
    }
    let (c, sel) = {
        let mut s = inner.lock().map_err(|_| anyhow::anyhow!("账套读取失败"))?;
        s.activate(&a);
        let sel = if a["pairs"] == true {
            None
        } else {
            Some(s.selection(&a)?)
        };
        let c = Connection::open_with_flags(&s.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        crate::db::resources::tune(&c, 1)?;
        c.execute_batch("BEGIN;SELECT version FROM schema_version;")?;
        (c, sel)
    };
    let sel = if let Some(sel) = sel {
        sel
    } else {
        let t = crate::counterpart::jobs::export_table(&c, &a)?;
        Selection::new(&c, Arc::new(t), &[], "整表")?
    };
    check()?;
    if offer_csv(sel.count) && a["format"].is_null() {
        return Ok(json!({"large":sel.count}));
    }
    let csv = a["format"] == "csv";
    let ext = if csv { "csv" } else { "xlsx" };
    let Some(path) = rfd::FileDialog::new()
        .add_filter("导出账表", &[ext])
        .set_file_name(format!("查账结果.{ext}"))
        .save_file()
    else {
        return Ok(Value::Null);
    };
    ensure!(
        !path.exists()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case(ext)),
        "请选择未使用的 .{ext} 文件名"
    );
    check()?;
    let data = sel.render(&c, csv, tick)?;
    drop(c);
    desk.write_export(&path, &data, check)?;
    Ok(json!({"path":path,"count":sel.count}))
}

#[cfg(test)]
mod stage3 {
    use super::*;
    #[test]
    fn 确认卡预览指定主维度并恢复自动() {
        let path = std::env::temp_dir().join(format!(
            "主维度-{}-{}.auditbook",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut s = Session {
            db: Some(db::open(&path).unwrap()),
            ..Default::default()
        };
        let job = Desk::default();
        for (p, old, rule, expected) in [
            ("202501", "", "项目", "工程"),
            ("202502", "项目", "", "甲方"),
        ] {
            let c = s.db.as_ref().unwrap();
            let text = format!("公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户,项目\n甲,主,{p},2025-{}-01,记,1,1122,应收账款,销售,100,,甲方,工程\n甲,主,{p},2025-{}-01,记,1,6001,主营业务收入,销售,,100,,", &p[4..], &p[4..]);
            s.batch = Batch::new(
                c,
                vec![read::Sheet {
                    file: "序时账.csv".into(),
                    sheet: "序时账".into(),
                    rows: text
                        .lines()
                        .map(|l| l.split(',').map(String::from).collect())
                        .collect(),
                    ..Default::default()
                }],
            )
            .unwrap();
            let preview = s
                .act("preview", json!({"cards":s.batch.cards}), &job)
                .unwrap();
            assert_eq!(preview["accountNames"][0], json!(["1122", "应收账款"]));
            assert_eq!(
                preview["dimensions"],
                json!({"1122":{
                    "name":"应收账款","dims":["客户","项目"],"auto":"客户","rule":old,"attention":true
                }})
            );
            assert!(s
                .act(
                    "commit",
                    json!({"key":"补新","rules":{"1122":rule,"9999":"客户"}}),
                    &job
                )
                .is_err());
            assert_eq!(
                db::setting(s.db.as_ref().unwrap(), "rule:1122").unwrap(),
                old
            );
            s.act("commit", json!({"key":"补新","rules":{"1122":rule}}), &job)
                .unwrap();
            let directory = s.act("accountNames", json!({}), &job).unwrap();
            assert_eq!(directory, preview["accountNames"]);
            let c = s.db.as_ref().unwrap();
            assert_eq!(db::setting(c, "rule:1122").unwrap(), rule);
            assert_eq!(
                audit::sets(
                    c,
                    "SELECT DISTINCT main,party FROM entries WHERE code='1122'"
                )
                .unwrap(),
                vec![vec![expected, "甲方"]]
            );
        }
    }

    #[test]
    fn 同列客户与供应商自动待核且可以明确指定() {
        let dims = "客户:甲；供应商:乙";
        assert_eq!(
            importer::parse::primary("1122", "应收账款", dims, "", 2).0,
            "待核"
        );
        assert_eq!(
            importer::parse::primary("1122", "应收账款", dims, "供应商", 2).0,
            "乙"
        );
    }

    #[test]
    fn 新建空白账套并拦截同名文件() {
        let dir = std::env::temp_dir();
        let name = format!(
            "新建测试-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let path = dir.join(format!("{name}.auditbook"));
        let mut session = Session::default();
        let job = Desk::default();
        let args = json!({"dir":dir, "name":name});
        let book = session.act("new", args.clone(), &job).unwrap();
        assert_eq!(book["path"], json!(path));
        assert!(path.is_file() && session.db.is_some());
        assert_eq!(
            session.act("new", args, &job).unwrap_err().to_string(),
            "该目录下已存在同名账套，请换一个账套名称"
        );
    }

    #[test]
    fn 账套名称自动补齐或统一后缀() {
        for name in ["明川", " 明川.AuDiTbOoK ", "明川.auditbook"] {
            assert_eq!(
                new_book_path("tests", name).unwrap(),
                PathBuf::from("tests").join("明川.auditbook")
            );
        }
    }

    #[test]
    fn 拦截非法账套名称() {
        for name in [
            " ",
            ".auditbook",
            ".",
            "..",
            "账.",
            "账 .auditbook",
            "账..auditbook",
        ] {
            assert!(new_book_path("tests", name).is_err(), "{name}");
        }
        for c in "\\/:*?\"<>|\x00\n\x7f".chars() {
            assert!(new_book_path("tests", &format!("甲{c}乙")).is_err());
        }
    }

    #[test]
    fn 拦截空目录路径及不存在的目录和普通文件() {
        for dir in ["", "  ", "Cargo.toml", "Cargo.toml/不存在"] {
            assert!(new_book_path(dir, "明川").is_err());
        }
    }

    #[test]
    fn 勾选导入自动拆分并中途取消() {
        let path = PathBuf::from(format!(
            "target/拆分{}-{}.auditbook",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut c = db::open(&path).unwrap();
        let mut text = String::from(
            "公司,账簿,期间,日期,凭证字,凭证号,科目编码,科目名称,摘要,借方金额,贷方金额,客户",
        );
        for i in 1..=3000 {
            text+=&format!("\n甲,主,202501,2025-01-01,记,{i},1122,应收账款,销售,100,,甲\n甲,主,202501,2025-01-01,记,{i},6001,主营业务收入,销售,,100,");
        }
        let mut batch = Batch::new(
            &c,
            vec![read::Sheet {
                file: "自动拆分.csv".into(),
                sheet: "序时账".into(),
                rows: text
                    .lines()
                    .map(|l| l.split(',').map(String::from).collect())
                    .collect(),
                ..Default::default()
            }],
        )
        .unwrap();
        batch.preview(&mut c).unwrap();
        let mut s = Session {
            path,
            db: Some(c),
            batch,
            ..Default::default()
        };
        let job = Desk::default();
        s.act("commit", json!({"key":"更新","auto":true}), &job)
            .unwrap();
        let start = std::time::Instant::now();
        loop {
            let v = s.analysis.status();
            if v.starts_with("拆分中")
                && v.split_whitespace()
                    .nth(1)
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
                    >= 150
            {
                println!("{v}");
                break;
            }
            assert!(
                start.elapsed().as_secs() < 10 && !v.contains("停止") && !v.contains("完成"),
                "{v}"
            );
            std::thread::sleep(std::time::Duration::from_millis(1))
        }
        assert_eq!(
            s.act("split", json!({"stop":true}), &job).unwrap(),
            "已停止"
        );
        std::thread::sleep(std::time::Duration::from_millis(80));
        let c = s.db.as_ref().unwrap();
        let n: i64 = c
            .query_row("SELECT count(*) FROM allocation", [], |r| r.get(0))
            .unwrap();
        assert!((128..3000).contains(&n));
        assert_eq!(db::setting(c, "自动拆分").unwrap(), "1");
        let t =
            crate::counterpart::jobs::export_table(c, &json!({"from":202501,"to":202501})).unwrap();
        assert_eq!(t.len(), 2 * n as usize);
        let selection = Selection::new(c, Arc::new(t), &[], "整表").unwrap();
        let bytes = selection.render(c, false, |_| Ok(())).unwrap();
        assert!(bytes.starts_with(b"PK"));
        s.act("split", json!({"start":true,"ms":1}), &job).unwrap();
        s.analysis.stop();
    }
}

#[cfg(test)]
#[test]
fn g02_保存配置仅在清缓存后生成摘要() {
    let mut s = Session::default();
    s.db = Some(
        db::open(&std::env::temp_dir().join(format!("配置回归-{}.auditbook", std::process::id())))
            .unwrap(),
    );
    let desk = Desk::default();
    assert!(s
        .execute("config", json!({"单位":"甲"}), &desk)
        .unwrap()
        .is_null());
    let info = s.act("config", json!({"单位":"乙"}), &desk).unwrap();
    assert_eq!(info["revision"], 1);
    assert_eq!(info["org"], "乙");
}

#[test]
fn 多行_重导原表保留累计配期与年初依据() {
    let path = std::env::temp_dir().join(format!("累计配期-{}.auditbook", std::process::id()));
    let mut c = db::open(&path).unwrap();
    let input = |name: &str, body: &str| read::Sheet {
        file: name.into(),
        sheet: "表一".into(),
        rows: body
            .lines()
            .map(|l| l.split(',').map(String::from).collect())
            .collect(),
        ..Default::default()
    };
    let mut b=Batch::new(&c,vec![
        input("余额","科目编码,期初余额,累计借方,累计贷方,期末余额\n1002,15,30,0,45\n6001,0,0,30,-30"),
        input("序时账","日期,凭证号,科目编码,借方,贷方\n20260101,1,1002,10,\n20260101,1,6001,,10\n20260201,2,1002,20,\n20260201,2,6001,,20")
    ]).unwrap();
    b.cards[0].year = "2026".into();
    b.preview(&mut c).unwrap();
    let proof = b.cards[0].matched.clone();
    assert!(proof.contains("年度累计"));
    b.commit(&mut c, "更新").unwrap();
    let evidence = |c: &Connection| {
        db::audit::sets(c,"SELECT firstp,opening,closing,json_extract(card,'$.matched') FROM entries JOIN sources ON entries.src=sources.id WHERE k='B' AND code='1002'").unwrap()
    };
    let before = evidence(&c);
    let mut s = Session {
        db: Some(c),
        ..Default::default()
    };
    let job = Desk::default();
    let cards = s.act("reload", json!({"ids":[1]}), &job).unwrap();
    assert_eq!(cards[0]["matched"], proof);
    let trial = s.act("preview", json!({"cards":cards}), &job).unwrap();
    assert_eq!(trial["changes"][0][2], "0");
    s.batch.commit(s.db.as_mut().unwrap(), "更新").unwrap();
    assert_eq!(evidence(s.db.as_ref().unwrap()), before);
    assert_eq!(&before[0][..3], ["202601", "150000", "450000"]);
}

#[test]
fn 验收修复_建库失败不留空壳且同名可重试() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = std::env::current_dir()?.join(format!(
        "target/建库失败-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir)?;
    let blocked = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(dir.join("甲.auditbook-journal"))?;
    let mut session = Session::default();
    let desk = Desk::default();
    let a = json!({"dir":dir,"name":"甲"});
    assert!(session.act("new", a.clone(), &desk).is_err());
    assert!(!dir.join("甲.auditbook").exists());
    drop(blocked);
    session.act("new", a.clone(), &desk)?;
    assert!(session.act("new", a, &desk).is_err());
    assert!(dir.join("甲.auditbook").metadata()?.len() > 0);
    Ok(())
}
