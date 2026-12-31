use super::super::*;
use crate::exporter::Selection;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

// 后台导出入口：仅处理 export、exportOriginal、pack 三个操作。
// a.path 只是指定的新结果文件，不参与任何计算或分析请求。
pub(super) fn run(s: &mut Session, op: &str, a: &Value) -> Result<Value> {
    ensure!(a.is_object(), "导出参数必须为对象");
    let path = out_path(a)?;
    let mut a = a.clone();
    if let Some(fields) = a.as_object_mut() {
        fields.remove("path");
        // 后台统一使用空页签标识，避免串用界面页签。
        fields.insert("tabId".into(), json!(""));
    }
    match op {
        "export" => export(s, &mut a, &path),
        "exportOriginal" => export_original(s, &a, &path),
        "pack" => pack(s, &a, &path),
        _ => bail!("未知导出操作"),
    }
}

fn flag(a: &Value, key: &str) -> Result<bool> {
    match a.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(v)) => Ok(*v),
        Some(_) => bail!("参数 {key} 必须为布尔值"),
    }
}

fn requested_format(a: &Value) -> Result<Option<&'static str>> {
    match a.get("format") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.as_str() == "csv" => Ok(Some("csv")),
        Some(Value::String(s)) if s.as_str() == "xlsx" => Ok(Some("xlsx")),
        Some(_) => bail!("format 只能为 xlsx 或 csv"),
    }
}

fn check_excel_format(a: &Value) -> Result<()> {
    match a.get("format") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(s)) if s.as_str() == "xlsx" => Ok(()),
        Some(_) => bail!("财务分析导出仅支持 xlsx 格式"),
    }
}

// 校验 Windows 下导出目标的绝对路径、非法名称、保留设备名、数据流冒号和扩展名，
// 并要求目标文件尚不存在；不创建目录，也不改动已有文件。
pub(super) fn out_path(a: &Value) -> Result<PathBuf> {
    let raw = a["path"].as_str().context("请指定导出路径 path")?;
    ensure!(!raw.is_empty(), "请指定导出路径 path");
    ensure!(raw == raw.trim(), "导出路径不能包含首尾空白");
    ensure!(!raw.chars().any(|c| c.is_control()), "导出路径包含控制字符");
    let norm = raw.replace('/', "\\");
    let upper = norm.to_ascii_uppercase();
    ensure!(
        !upper.starts_with(r"\\?\") && !upper.starts_with(r"\\.\"),
        "不支持设备或长路径前缀"
    );
    for (i, ch) in norm.char_indices() {
        if ch == ':' {
            let drive = i == 1
                && norm
                    .as_bytes()
                    .first()
                    .is_some_and(|b| b.is_ascii_alphabetic());
            ensure!(drive, "导出路径不能包含数据流或额外冒号");
        }
    }
    ensure!(
        !norm
            .chars()
            .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*')),
        "导出路径包含 Windows 非法字符"
    );
    ensure!(!norm.ends_with('\\'), "导出路径必须指定完整文件名");
    let (body, drive_path) = match norm.strip_prefix("\\\\") {
        Some(rest) => (rest, false),
        None => (norm.as_str(), true),
    };
    ensure!(!body.contains("\\\\"), "导出路径不能包含重复分隔符");
    for (i, part) in body.split('\\').enumerate() {
        ensure!(!part.is_empty(), "导出路径包含空名称");
        if drive_path && i == 0 {
            ensure!(
                part.len() == 2
                    && part.as_bytes()[0].is_ascii_alphabetic()
                    && part.as_bytes()[1] == b':',
                "导出路径必须是绝对路径"
            );
            continue;
        }
        ensure!(part != "." && part != "..", "导出路径不能包含 . 或 ..");
        ensure!(
            !part.ends_with(' ') && !part.ends_with('.'),
            "导出路径名称不能以空格或句点结尾"
        );
        let base = part
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end_matches([' ', '.'])
            .to_ascii_uppercase();
        ensure!(
            !matches!(
                base.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) && !["COM", "LPT"].iter().any(|prefix| matches!(
                base.strip_prefix(prefix),
                Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            )),
            "导出路径不能使用 Windows 保留设备名"
        );
    }
    let path = PathBuf::from(raw);
    ensure!(path.is_absolute(), "导出路径必须是绝对路径");
    ensure!(
        path.file_name().and_then(|n| n.to_str()).is_some(),
        "导出路径缺少文件名"
    );
    let parent = path.parent().context("导出路径缺少目录")?;
    ensure!(parent.is_dir(), "导出目录不存在或不是文件夹");
    match std::fs::symlink_metadata(&path) {
        Ok(_) => bail!("目标文件已存在，请另选新文件名，以免覆盖"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(path)
}

fn check_ext(path: &Path, ext: &str) -> Result<()> {
    ensure!(
        path.extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(ext)),
        "导出文件扩展名必须为 .{ext}"
    );
    Ok(())
}

// 复用现有导出写盘：同目录临时文件写完后发布到目标，目标已存在时不覆盖。
fn write_new(path: &Path, data: &[u8]) -> Result<()> {
    ensure!(!path.exists(), "目标文件已存在，请另选新文件名，以免覆盖");
    super::super::Desk::default().write_export(path, data, || Ok(()))
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn export(s: &mut Session, a: &mut Value, path: &Path) -> Result<Value> {
    let finance = flag(a, "finance")?;
    let pairs = flag(a, "pairs")?;
    let batch = flag(a, "batch")?;
    if let Some(v) = a.get("snapshot") {
        ensure!(v.is_object() || v.is_null(), "snapshot 必须为对象");
    }
    let snapshot = a["snapshot"].is_object();
    if batch {
        ensure!(finance, "合并导出仅用于财务分析");
    }
    if finance || snapshot {
        ensure!(!pairs, "导出参数冲突：不能同时选择对方科目和财务分析");
        export_finance(s, a, path)
    } else if pairs {
        export_pairs(s, a, path)
    } else {
        export_selection(s, a, path)
    }
}

fn export_finance(s: &mut Session, a: &Value, path: &Path) -> Result<Value> {
    check_excel_format(a)?;
    check_ext(path, "xlsx")?;
    let mut notice = "";
    let data = if a["finance"] == true {
        ensure!(
            matches!(
                a["exportScope"].as_str(),
                Some("整表" | "选区" | "搜索筛选")
            ),
            "请明确导出范围"
        );
        let suite = if a["batch"] == true {
            ensure!(a["exportScope"] == "整表", "合并导出须使用整表");
            let conn = s.db.as_mut().context("请先打开账套")?;
            Arc::new(crate::analysis::Suite::build_cached(
                conn,
                a,
                &mut s.reports,
            )?)
        } else {
            let result = s.act("finance", a.clone(), &Desk::default())?;
            notice = if result["saveNotice"].as_str().unwrap_or("").is_empty() {
                ""
            } else {
                db::saved::NOTICE
            };
            s.finance_for_tab(&json!({"ticket":result["ticket"]}))?
        };
        crate::analysis::excel::render(&suite.graph, &suite.sheets, a, |_| Ok(()))?
    } else {
        crate::analysis::excel::snapshot(&a["snapshot"], |_| Ok(()))?
    };
    write_new(path, &data)?;
    Ok(json!({"path": shown(path), "saveNotice": notice}))
}

fn export_pairs(s: &mut Session, a: &Value, path: &Path) -> Result<Value> {
    requested_format(a)?;
    let conn = s.db.as_ref().context("请先打开账套")?;
    let table = crate::counterpart::jobs::export_table(conn, a)?;
    let sel = Selection::new(conn, Arc::new(table), &[], "整表")?;
    finish_table(&sel, conn, a, path)
}

fn export_selection(s: &mut Session, a: &mut Value, path: &Path) -> Result<Value> {
    requested_format(a)?;
    if a["epoch"].is_null() {
        if let Some(tab) = s.tabs.front() {
            if tab.id.is_empty() && tab.epoch != 0 {
                if let Some(fields) = a.as_object_mut() {
                    fields.insert("epoch".into(), json!(tab.epoch));
                }
            }
        }
    }
    if a.get("rects").is_none() {
        a["rects"] = json!([]);
    }
    if a.get("mode").is_none() {
        a["mode"] = json!("筛选结果");
    }
    ensure!(
        matches!(
            a["mode"].as_str(),
            Some("整表" | "筛选结果" | "选区" | "所选分录" | "完整凭证" | "搜索筛选" | "全部")
        ),
        "不支持的导出范围"
    );
    s.activate(a);
    let sel = s.selection(a)?;
    let conn = s.db.as_ref().context("请先打开账套")?;
    finish_table(&sel, conn, a, path)
}

fn finish_table(sel: &Selection, conn: &Connection, a: &Value, path: &Path) -> Result<Value> {
    let ext = match requested_format(a)? {
        Some(fmt) => fmt,
        None => {
            ensure!(
                !crate::exporter::offer_csv(sel.count),
                "记录数较多（{}），请明确指定 format 为 xlsx 或 csv",
                sel.count
            );
            "xlsx"
        }
    };
    check_ext(path, ext)?;
    let data = sel.render(conn, ext == "csv", |_| Ok(()))?;
    write_new(path, &data)?;
    Ok(json!({"path": shown(path), "count": sel.count}))
}

fn export_original(s: &mut Session, a: &Value, path: &Path) -> Result<Value> {
    check_ext(path, "xlsx")?;
    let id = a["id"].as_i64().context("请指定原表 id")?;
    let conn = s.db.as_ref().context("请先打开账套")?;
    let (sheet, _) = crate::importer::raw(conn, id)?;
    let mut book = rust_xlsxwriter::Workbook::new();
    let out = book.add_worksheet();
    for (i, row) in sheet.rows.iter().enumerate() {
        for (j, cell) in row.iter().enumerate() {
            if !cell.is_empty() {
                out.write_string(i.try_into()?, j.try_into()?, cell)?;
            }
        }
    }
    let bytes = book.save_to_buffer()?;
    write_new(path, &bytes)?;
    Ok(json!(shown(path)))
}

fn pack(s: &mut Session, _a: &Value, path: &Path) -> Result<Value> {
    check_ext(path, "auditbook")?;
    let conn = s.db.as_ref().context("请先打开账套")?;
    crate::db::pack(conn, path)?;
    Ok(json!(shown(path)))
}
