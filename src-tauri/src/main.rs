#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod aging;
mod analysis;
#[cfg(test)]
mod checks;
mod closing;
mod commands;
mod counterpart;
pub mod db;
mod demo;
mod exporter;
mod importer;
mod monthly;
#[cfg(test)]
mod phase_tests;
mod reclass;
mod reports;
mod workspace;
#[cfg(test)]
#[path = "界面契约测试.rs"]
mod 界面契约测试;
use tauri::{Manager, WebviewWindowBuilder};

fn main() {
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--cli") {
        std::process::exit(workspace::cli::run(std::env::args_os().skip(2).collect()));
    }
    tauri::Builder::default()
        .setup(|app| {
            // 用户目录不可写时，便携版改在程序旁保存 WebView2 缓存。
            let mut cache = app.path().app_local_data_dir()?.join("WebView");
            if std::fs::create_dir_all(&cache).is_err() {
                cache = std::env::current_exe()?.with_extension("WebView");
            }
            WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .data_directory(cache)
                .build()?;
            Ok(())
        })
        .manage(commands::Session::default())
        .manage(workspace::Desk::desktop().unwrap_or_default())
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) && window.label() == "main" {
                window.state::<workspace::Desk>().finish();
            }
        })
        .invoke_handler(tauri::generate_handler![
            workspace::ledger,
            workspace::save_table,
            workspace::stop_job,
            commands::query,
            commands::page,
            commands::statistics,
            commands::copy_chunk,
            commands::export_tsv,
            commands::cancel_export,
            commands::close_book
        ])
        .run(tauri::generate_context!())
        .expect("桌面程序启动失败");
}
