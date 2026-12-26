use crate::demo::{generate, Query, Rect, Stats, Summary, View};
use std::sync::{Arc, Mutex};
use std::{io::Write, path::Path};
use tauri::State;

#[derive(Default)]
struct Book {
    epoch: u64,
    export: u64,
    view: Option<Arc<View>>,
}
#[derive(Default)]
pub struct Session(Mutex<Book>);
impl Session {
    fn read(&self, epoch: u64) -> Result<Arc<View>, String> {
        let b = self.0.lock().map_err(|_| "账套读取失败")?;
        b.view
            .clone()
            .filter(|_| epoch == b.epoch)
            .ok_or_else(|| "查询结果已更新".into())
    }
}
#[tauri::command]
pub async fn query(state: State<'_, Session>, q: Query) -> Result<(u64, Summary, Summary), String> {
    let (epoch, cached) = {
        let mut b = state.0.lock().map_err(|_| "账套读取失败")?;
        b.epoch += 1;
        (
            b.epoch,
            b.view
                .as_ref()
                .filter(|v| v.rows.len() == q.size as usize && v.year == q.year)
                .map(|v| v.rows.clone()),
        )
    };
    let (view, totals, period) =
        tauri::async_runtime::spawn_blocking(move || -> Result<_, String> {
            let rows = match cached {
                Some(r) => r,
                None => generate(q.size, q.year)?,
            };
            let view = View::select(rows.clone(), &q)?;
            let totals = view.summary();
            let period = if q.include.is_empty() && q.exclude.is_empty() && q.prefix.is_empty() {
                totals.clone()
            } else {
                View::select(
                    rows,
                    &Query {
                        year: q.year,
                        from: q.from,
                        to: q.to,
                        ..Default::default()
                    },
                )?
                .summary()
            };
            Ok((view, totals, period))
        })
        .await
        .map_err(|e| e.to_string())??;
    let mut b = state.0.lock().map_err(|_| "账套读取失败")?;
    if b.epoch != epoch {
        return Err("已切换查询".into());
    }
    b.view = Some(Arc::new(view));
    Ok((epoch, period, totals))
}
#[tauri::command]
pub async fn page(
    state: State<'_, Session>,
    epoch: u64,
    start: usize,
    limit: usize,
) -> Result<Vec<[String; 10]>, String> {
    state.read(epoch)?.page(start, limit)
}
#[tauri::command]
pub async fn statistics(
    state: State<'_, Session>,
    epoch: u64,
    rects: Vec<Rect>,
) -> Result<Stats, String> {
    state.read(epoch)?.stats(&rects)
}
#[tauri::command]
pub async fn copy_chunk(
    state: State<'_, Session>,
    epoch: u64,
    rects: Vec<Rect>,
    skip: usize,
    limit: usize,
) -> Result<String, String> {
    state.read(epoch)?.tsv(&rects, skip, limit)
}
#[tauri::command]
pub fn close_book(state: State<'_, Session>) -> Result<(), String> {
    let mut b = state.0.lock().map_err(|_| "账套关闭失败")?;
    b.epoch += 1;
    b.view = None;
    Ok(())
}

#[tauri::command]
pub fn cancel_export(state: State<'_, Session>) -> Result<(), String> {
    state.0.lock().map_err(|_| "无法取消导出")?.export += 1;
    Ok(())
}

// 先在内存中完成选区拼接，取消时不会留下不完整的账簿文件。
fn assemble(
    view: &View,
    rects: &[Rect],
    mut progress: impl FnMut(usize) -> Result<(), String>,
) -> Result<String, String> {
    let lines = view.stats(rects)?.lines;
    let mut out = String::from("\u{feff}");
    for i in (0..lines).step_by(8192) {
        progress(i * 100 / lines)?;
        let block = view.tsv(rects, i, 8192)?;
        out.push_str(&block);
    }
    progress(100)?;
    Ok(out)
}

fn save_new(path: &Path, data: &str) -> Result<(), String> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tsv"))
    {
        return Err("请选择 .tsv 文件名".into());
    }
    let mut file = std::fs::File::create_new(path)
        .map_err(|e| format!("请选用可写目录和未使用的文件名。{e}"))?;
    file.write_all(data.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("写入失败，文件可能不完整。{e}"))
}

#[tauri::command]
pub async fn export_tsv(
    state: State<'_, Session>,
    epoch: u64,
    rects: Vec<Rect>,
    progress: tauri::ipc::Channel<usize>,
) -> Result<bool, String> {
    let view = state.read(epoch)?;
    let job = state.0.lock().map_err(|_| "账套读取失败")?.export;
    let check = || {
        let b = state.0.lock().map_err(|_| "账套读取失败")?;
        if b.epoch != epoch || b.export != job {
            return Err("已取消导出".to_string());
        }
        Ok(())
    };
    let data = assemble(&view, &rects, |n| {
        check()?;
        progress.send(n).map_err(|e| e.to_string())
    })?;
    drop(view);
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("导出选区")
        .set_file_name("序时账选区.tsv")
        .add_filter("制表符分隔文本", &["tsv"])
        .save_file()
        .await
    else {
        return Ok(false);
    };
    check()?;
    save_new(file.path(), &data)?;
    Ok(true)
}

#[test]
fn export_values_and_cancel() {
    let rows = generate(50_000, 2026).unwrap();
    let view = View::select(
        rows,
        &Query {
            year: 2026,
            from: 1,
            to: 12,
            ..Default::default()
        },
    )
    .unwrap();
    let rects = [[0, 0, 49_999, 9]];
    let data = assemble(&view, &rects, |_| Ok(())).unwrap();
    assert!(data.starts_with('\u{feff}') && data.contains("\t01020101\t") && !data.contains('='));
    assert_eq!(data.lines().count(), 50_000);
    let path = std::path::PathBuf::from(format!(
        "target/选区测试-{}.tsv",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    save_new(&path, &data).unwrap();
    assert!(save_new(&path, "禁止覆盖").is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), data);
    assert!(assemble(&view, &rects, |n| if n > 0 {
        Err("已取消".into())
    } else {
        Ok(())
    })
    .is_err());
}
