#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod extensions;
mod files;
mod har;
mod icon;
mod storage;
mod trace_stats;
mod usage;

use mercury_capture::CaptureService;
use mercury_capture::storage::har::HarSelection;
use mercury_core::Context;
use rfd::FileDialog;
use serde_json::{Value, json};
use std::sync::Arc;
use tauri::{Emitter, Manager};

type Reply = Result<Value, String>;

fn arg(args: &[Value], index: usize) -> Result<&str, String> {
    args.get(index)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("第 {} 个参数应为文本", index + 1))
}

const HAR_EXPORT_METHODS: &[&str] = &[
    "ExportSniffHAR",
    "ExportRedactedSniffHAR",
    "ExportRedactedSniffHARSelection",
];

struct Desktop {
    ctx: Context,
    capture: CaptureService,
    mcp: mercury_mcp::Service,
}

impl Desktop {
    fn new(ctx: Context) -> Self {
        mercury_store::set_codec_ops(analysis::catalogue());
        #[cfg(not(test))]
        let capture = CaptureService::new(ctx.clone());
        #[cfg(test)]
        let capture = CaptureService::isolated(ctx.clone());
        let mcp = mercury_mcp::Service::with_capture(ctx.clone(), capture.clone());
        Self { ctx, capture, mcp }
    }

    fn shutdown(&self) {
        self.capture.shutdown();
    }

    async fn call(&self, method: String, args: Vec<Value>) -> Reply {
        if HAR_EXPORT_METHODS.contains(&method.as_str()) {
            let selection = (method == "ExportRedactedSniffHARSelection")
                .then(|| HarSelection::parse(args.first()))
                .transpose()?;
            let redacted = selection.is_some() || method == "ExportRedactedSniffHAR";
            let prefix = if redacted {
                "mercury-redacted-"
            } else {
                "mercury-sniff-"
            };
            let default_name = format!(
                "{prefix}{}.har",
                chrono::Local::now().format("%Y%m%d-%H%M%S")
            );
            let capture = self.capture.clone();
            return tauri::async_runtime::spawn_blocking(move || {
                let Some(path) = FileDialog::new()
                    .set_title(if redacted {
                        "导出脱敏 HAR 摘要"
                    } else {
                        "导出 HAR"
                    })
                    .set_file_name(default_name)
                    .add_filter("HAR", &["har"])
                    .add_filter("所有文件", &["*"])
                    .save_file()
                else {
                    return Ok(json!("已取消"));
                };
                let n = if let Some(selection) = selection {
                    selection.write(&capture.proxy.store, &path)?
                } else {
                    capture.proxy.export_har(&path, redacted)?
                };
                Ok(json!(format!("已导出 {n} 条会话到 {}", path.display())))
            })
            .await
            .map_err(|e| format!("后台任务异常：{e}"))?;
        }
        if mercury_capture::METHODS.contains(&method.as_str()) {
            return self.capture.dispatch(&method, &args).await;
        }
        if mercury_mcp::METHODS.contains(&method.as_str()) {
            return self.mcp.dispatch(&method, &args).await;
        }
        if mercury_client::METHODS.contains(&method.as_str()) {
            let mercury_proxy = self.capture.active_proxy_url();
            return mercury_client::dispatch_with_proxy(&method, &args, &self.ctx, mercury_proxy)
                .await;
        }
        let ctx = self.ctx.clone();
        tauri::async_runtime::spawn_blocking(move || dispatch_local(&method, &args, &ctx))
            .await
            .map_err(|e| format!("后台任务异常：{e}"))?
    }
}

type Handler = fn(&str, &[Value], &Context) -> Reply;

const SERVICES: &[(&[&str], Handler)] = &[
    (analysis::METHODS, analysis::dispatch),
    (mercury_store::METHODS, mercury_store::dispatch),
    (mercury_codec::METHODS, mercury_codec::dispatch),
    (mercury_crypto::METHODS, mercury_crypto::dispatch),
    (mercury_proto::METHODS, mercury_proto::dispatch),
    (files::METHODS, files::dispatch),
    (usage::METHODS, usage::dispatch),
    (extensions::METHODS, extensions::dispatch),
];

fn dispatch_local(method: &str, args: &[Value], ctx: &Context) -> Reply {
    let (_, handler) = SERVICES
        .iter()
        .find(|(names, _)| names.contains(&method))
        .ok_or_else(|| format!("未知操作：{method}"))?;
    handler(method, args, ctx)
}

#[tauri::command]
async fn dispatch(
    state: tauri::State<'_, Arc<Desktop>>,
    method: String,
    args: Vec<Value>,
) -> Reply {
    state.call(method, args).await
}

fn main() {
    if mercury_capture::helper::maybe_run_from_args() {
        return;
    }

    let mut context = tauri::generate_context!();
    let storage = storage::Storage::configure(&mut context.config_mut().app)
        .expect("无法确定 Mercury 存储目录");
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
        }))
        .setup(move |app| {
            let handle = app.handle().clone();
            let ctx = Context::new(storage.data_path(app)?).with_emitter(move |event, value| {
                if let Err(e) = handle.emit_to("main", event, value) {
                    eprintln!("事件 {event} 发送失败：{e}");
                }
            });
            app.manage(Arc::new(Desktop::new(ctx)));
            Ok(())
        })
        .on_window_event(|win, event| match event {
            tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop {
                paths, position, ..
            }) => {
                if let Some(state) = win.try_state::<Arc<Desktop>>() {
                    for path in paths {
                        state.ctx.allow_read(path);
                    }
                    let factor = win.scale_factor().unwrap_or(1.0);
                    state.ctx.emit(
                        "mercury:file-drop",
                        json!({"paths":paths,"x":position.x/factor,"y":position.y/factor}),
                    );
                }
            }
            tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed => {
                if let Some(state) = win.try_state::<Arc<Desktop>>() {
                    state.shutdown();
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![dispatch])
        .build(context)
        .expect("Mercury 启动失败");

    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event
            && let Some(state) = handle.try_state::<Arc<Desktop>>()
        {
            state.shutdown();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn frontend_commands_and_rust_handlers_match() {
        let expected: BTreeSet<_> = include_str!("../../src/desktop/api.js")
            .lines()
            .filter_map(|line| {
                line.split_once("= command('")
                    .and_then(|(_, name)| name.strip_suffix("')"))
            })
            .collect();
        let mut provided: BTreeSet<_> = SERVICES
            .iter()
            .flat_map(|(methods, _)| methods.iter().copied())
            .collect();
        provided.extend(mercury_client::METHODS);
        provided.extend(mercury_mcp::METHODS);
        provided.extend(mercury_capture::METHODS);
        provided.extend(HAR_EXPORT_METHODS);
        assert_eq!(expected, provided);
    }

    #[tokio::test]
    async fn command_router_persists_isolated_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Context::new(tmp.path().to_owned());
        let app = Desktop::new(ctx.clone());
        let prefs = json!({"version":1,"layout":{"activeComponent":"Data"}}).to_string();
        app.call("SavePreferences".into(), vec![json!(prefs)])
            .await
            .unwrap();
        let reopened = Desktop::new(ctx);
        let saved = reopened
            .call("LoadPreferences".into(), vec![])
            .await
            .unwrap();
        let loaded: Value = serde_json::from_str(saved.as_str().unwrap()).unwrap();
        assert_eq!(loaded["layout"]["activeComponent"], "Data");
        let status = reopened.call("GetMcpStatus".into(), vec![]).await.unwrap();
        assert_eq!(status["enabled"], false);
        assert!(reopened.call("NotACommand".into(), vec![]).await.is_err());
    }
}
