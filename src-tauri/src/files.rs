use super::{Reply, arg};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use mercury_core::{Context, atomic_write};
use rfd::FileDialog;
use serde_json::Value;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

pub const METHODS: &[&str] = &[
    "SelectExportFile",
    "SelectRegexExportFile",
    "SelectHashFile",
    "SelectSwaggerFile",
    "SelectRequestBackupFile",
    "SelectTextFile",
    "SelectHarFile",
    "SelectSniffSaveFile",
    "SelectSniffOpenFile",
    "SelectPcapSaveFile",
    "SelectPcapOpenFile",
    "SelectMapLocalPath",
    "LoadTrafficExample",
    "ReadSwaggerFile",
    "ReadRequestBackupFile",
    "ReadBodyFile",
    "WriteExportFile",
    "WriteExportBytes",
    "SaveQrImage",
    "OpenDir",
    "OpenApp",
    "GetToolIcon",
    "OpenUrl",
    "OpenDataDir",
];

pub fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("请选择普通文件".into());
    }
    if meta.len() > max {
        return Err(format!("文件超过 {} MiB 上限", max >> 20));
    }
    let mut out = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() as u64 > max {
        return Err(format!("文件超过 {} MiB 上限", max >> 20));
    }
    Ok(out)
}

fn selected(ctx: &Context, path: Option<PathBuf>, write: bool) -> Reply {
    let Some(path) = path else {
        return Ok(Value::from(""));
    };
    if write {
        ctx.allow_write(&path);
    } else {
        ctx.allow_read(&path);
    }
    Ok(Value::String(path.to_string_lossy().into_owned()))
}

fn save_dialog(name: &str) -> FileDialog {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("export.txt");
    let clean: String = base
        .chars()
        .filter(|c| !c.is_control() && !r#"\/:"<>|*?"#.contains(*c))
        .take(200)
        .collect();
    let extension = Path::new(&clean)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut dialog = FileDialog::new().set_title("另存为").set_file_name(clean);
    if !extension.is_empty()
        && extension.len() <= 12
        && extension.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        dialog = dialog
            .add_filter(
                format!("{} 文件", extension.to_ascii_uppercase()),
                &[extension.as_str()],
            )
            .add_filter("所有文件", &["*"]);
    }
    dialog
}

fn registered_tool<'a>(path: &'a str, ctx: &Context) -> Result<&'a Path, String> {
    let file = Path::new(path);
    if !file.is_absolute() || path.starts_with(r"\\") || path.starts_with("//") {
        return Err("请选择本机绝对路径".into());
    }
    let groups = mercury_store::dispatch("GetAppConfig", &[], ctx)?;
    let known = groups
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| group["buttons"].as_array().into_iter().flatten())
        .any(|button| button["path"] == path && button["isLink"] != true);
    if !known {
        return Err("请先把此文件添加到工具箱".into());
    }
    if !file.exists() {
        return Err("文件不存在或已移动".into());
    }
    Ok(file)
}

fn open_path(path: &Path) -> Reply {
    open::that(path).map_err(|e| format!("打开失败：{e}"))?;
    Ok(Value::Null)
}

pub fn dispatch(method: &str, args: &[Value], ctx: &Context) -> Reply {
    let s = |i| arg(args, i);
    match method {
        "SelectHashFile" | "SelectTextFile" | "SelectSwaggerFile" | "SelectRequestBackupFile" => {
            let mut dialog = FileDialog::new();
            dialog = match method {
                "SelectSwaggerFile" => dialog
                    .set_title("导入 OpenAPI")
                    .add_filter("OpenAPI JSON", &["json"])
                    .add_filter("所有文件", &["*"]),
                "SelectRequestBackupFile" => dialog
                    .set_title("导入请求备份")
                    .add_filter("JSON", &["json"]),
                "SelectTextFile" => dialog.set_title("选择待扫描文件"),
                _ => dialog.set_title("选择待计算摘要的文件"),
            };
            selected(ctx, dialog.pick_file(), false)
        }
        "LoadTrafficExample" => match s(0)? {
            "har" => crate::har::sample(),
            "json" => crate::har::application_sample(),
            "pcap" => crate::trace_stats::sample(),
            _ => Err("未知的示例类型".into()),
        },
        "SelectHarFile" => {
            let path = if let Some(v) = args
                .first()
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                let path = PathBuf::from(v);
                if !ctx.can_read(&path) {
                    return Err("请重新拖入文件".into());
                }
                path
            } else {
                let Some(path) = FileDialog::new()
                    .set_title("打开本地诊断文件")
                    .add_filter("支持的记录", &["har", "json", "pcap", "pcapng", "cap"])
                    .add_filter("HTTP Archive 或 Mercury 会话", &["har", "json"])
                    .add_filter("PCAP 流量统计", &["pcap", "pcapng", "cap"])
                    .pick_file()
                else {
                    return Ok(Value::Null);
                };
                path
            };
            let ext = path
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "pcap" | "pcapng" | "cap") {
                crate::trace_stats::load(&path)
            } else {
                crate::har::load(&path)
            }
        }
        "SelectExportFile" | "SelectRegexExportFile" => {
            selected(ctx, save_dialog(s(0)?).save_file(), true)
        }
        "SelectSniffSaveFile" => {
            let name = args
                .first()
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "mercury-sniff-{}.json",
                        chrono::Local::now().format("%Y%m%d-%H%M%S")
                    )
                });
            let dialog = FileDialog::new()
                .set_title("导出抓包会话")
                .set_file_name(name)
                .add_filter("Mercury 抓包 JSON", &["json"])
                .add_filter("所有文件", &["*"]);
            selected(ctx, dialog.save_file(), true)
        }
        "SelectSniffOpenFile" => {
            let dialog = FileDialog::new()
                .set_title("导入抓包会话")
                .add_filter("Mercury 抓包 JSON", &["json"])
                .add_filter("所有文件", &["*"]);
            selected(ctx, dialog.pick_file(), false)
        }
        "SelectPcapSaveFile" => {
            let name = args
                .first()
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "mercury-{}.pcap",
                        chrono::Local::now().format("%Y%m%d-%H%M%S")
                    )
                });
            let dialog = FileDialog::new()
                .set_title("导出 PCAP")
                .set_file_name(name)
                .add_filter("pcap", &["pcap"])
                .add_filter("所有文件", &["*"]);
            selected(ctx, dialog.save_file(), true)
        }
        "SelectPcapOpenFile" => {
            let dialog = FileDialog::new()
                .set_title("导入 pcap / pcapng")
                .add_filter("pcap / pcapng", &["pcap", "pcapng"])
                .add_filter("所有文件", &["*"]);
            selected(ctx, dialog.pick_file(), false)
        }
        "SelectMapLocalPath" => {
            let directory = args.first().and_then(Value::as_bool).unwrap_or(false);
            let dialog = FileDialog::new().set_title("选择本地映射内容");
            let picked = if directory {
                dialog.pick_folder()
            } else {
                dialog.pick_file()
            };
            let Some(path) = picked else {
                return Ok(Value::from(""));
            };
            Ok(Value::String(path.to_string_lossy().into_owned()))
        }
        "ReadBodyFile" | "ReadSwaggerFile" | "ReadRequestBackupFile" => {
            let path = Path::new(s(0)?);
            if !ctx.can_read(path) {
                return Err("请先选择导入文件".into());
            }
            // Base64 adds one third to the binary body size, before the JSON envelope.
            let max_mib = if method == "ReadRequestBackupFile" {
                128
            } else {
                64
            };
            let raw = read_limited(path, max_mib << 20)?;
            if method == "ReadBodyFile" {
                return Ok(
                    serde_json::json!({"name":path.file_name().unwrap_or_default().to_string_lossy(),"size":raw.len(),"base64":STANDARD.encode(raw)}),
                );
            }
            let text = String::from_utf8(raw).map_err(|_| "请使用 UTF-8 文本")?;
            Ok(Value::String(
                text.trim_start_matches('\u{feff}').to_owned(),
            ))
        }
        "WriteExportFile" | "WriteExportBytes" => {
            let path = Path::new(s(0)?);
            if !ctx.can_write(path) {
                return Err("请在另存为对话框选择导出路径".into());
            }
            if method == "WriteExportFile" {
                atomic_write(path, s(1)?.as_bytes())?;
            } else {
                let bytes = STANDARD
                    .decode(s(1)?)
                    .map_err(|_| "二进制内容不是有效 Base64")?;
                atomic_write(path, &bytes)?;
            }
            Ok(Value::Null)
        }
        "SaveQrImage" => {
            let raw = s(0)?
                .strip_prefix("data:image/png;base64,")
                .ok_or("二维码必须是 PNG")?;
            if raw.len() > 16 << 20 {
                return Err("二维码图片过大".into());
            }
            let bytes = STANDARD.decode(raw).map_err(|_| "二维码编码错误")?;
            if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return Err("PNG 文件头错误".into());
            }
            let Some(path) = save_dialog(s(1)?).add_filter("PNG", &["png"]).save_file() else {
                return Ok(Value::from(""));
            };
            atomic_write(&path, &bytes)?;
            Ok(Value::String(path.to_string_lossy().into_owned()))
        }
        "OpenUrl" => {
            let url = url::Url::parse(s(0)?).map_err(|_| "请输入完整网址")?;
            if !matches!(url.scheme(), "http" | "https")
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err("仅支持不带登录信息的 HTTP / HTTPS 网址".into());
            }
            open::that(url.as_str()).map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "OpenDataDir" => open_path(&ctx.data_dir),
        "GetToolIcon" | "OpenApp" | "OpenDir" => {
            let path = registered_tool(s(0)?, ctx)?;
            match method {
                "GetToolIcon" => Ok(Value::String(crate::icon::load(path).unwrap_or_default())),
                "OpenDir" if !path.is_dir() => open_path(path.parent().ok_or("未找到上级目录")?),
                _ => open_path(path),
            }
        }
        _ => Err("未知文件操作".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn backup_accepts_a_full_body_after_base64_encoding() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().to_owned());
        let path = dir.path().join("backup.json");
        let args = [json!(path)];
        let bytes = (64_u64 << 20).div_ceil(3) * 4 + 128;
        let file = File::create(&path).unwrap();
        file.set_len(bytes).unwrap();
        assert!(dispatch("ReadRequestBackupFile", &args, &ctx).is_err());
        ctx.allow_read(&path);
        assert!(dispatch("ReadSwaggerFile", &args, &ctx).is_err());
        let data = dispatch("ReadRequestBackupFile", &args, &ctx).unwrap();
        assert_eq!(data.as_str().unwrap().len() as u64, bytes);
        file.set_len((128 << 20) + 1).unwrap();
        assert!(dispatch("ReadRequestBackupFile", &args, &ctx).is_err());
    }

    #[test]
    fn traffic_dispatch_reads_only_selected_files_and_rejects_invalid_input() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().to_owned());
        let select = |path: &Path| dispatch("SelectHarFile", &[json!(path)], &ctx);
        let summary = dir.path().join("概览.HAR");
        std::fs::write(
            &summary,
            include_bytes!("../../docs/samples/mercury-demo.har"),
        )
        .unwrap();
        assert!(select(&summary).is_err());
        ctx.allow_read(&summary);
        let har = select(&summary).unwrap();
        assert_eq!(har["format"], "HAR");
        assert_eq!(har["entries"].as_array().unwrap().len(), 12);
        assert_eq!(
            har["entries"],
            dispatch("LoadTrafficExample", &[json!("har")], &ctx).unwrap()["entries"]
        );
        let json = dir.path().join("会话.json");
        std::fs::write(
            &json,
            br#"{"exportSchema":"mercury-sniff-sessions","version":3,"sessions":[]}"#,
        )
        .unwrap();
        assert!(select(&json).is_err());
        ctx.allow_read(&json);
        assert_eq!(select(&json).unwrap()["format"], "Mercury v3");
        let pcap = dir.path().join("统计.PCAP");
        let header = [0xa1b2_c3d4u32, 0x0004_0002, 0, 0, 1024, 1, 100, 10, 3, 4];
        let mut raw: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).collect();
        raw.extend_from_slice(b"xyz");
        std::fs::write(&pcap, &raw).unwrap();
        assert!(select(&pcap).is_err());
        ctx.allow_read(&pcap);
        let stats = select(&pcap).unwrap();
        assert_eq!(stats["packets"], 1);
        assert_eq!(stats["truncated"], 1);
        assert!(!stats.to_string().contains("xyz"));
        std::fs::write(&pcap, b"bad").unwrap();
        assert!(select(&pcap).is_err());
        assert!(dispatch("LoadTrafficExample", &[json!("unknown")], &ctx).is_err());
    }

    #[test]
    fn explicit_file_access_and_binary_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().to_owned());
        let output = dir.path().join("导出.bin");
        let args = [json!(output), json!("AAD/")];
        assert!(dispatch("WriteExportBytes", &args, &ctx).is_err());
        assert!(!output.exists());
        ctx.allow_write(&output);
        dispatch("WriteExportBytes", &args, &ctx).unwrap();
        assert_eq!(std::fs::read(&output).unwrap(), [0, 0, 255]);
        assert!(dispatch("ReadSwaggerFile", &args, &ctx).is_err());
        std::fs::write(&output, "\u{feff}{}").unwrap();
        ctx.allow_read(&output);
        assert_eq!(dispatch("ReadSwaggerFile", &args, &ctx).unwrap(), "{}");
        assert_eq!(dispatch("ReadBodyFile", &args, &ctx).unwrap()["size"], 5);
        assert!(read_limited(&output, 2).is_err());
        assert!(dispatch("OpenUrl", &[json!("file:///not-a-url")], &ctx).is_err());
        assert!(dispatch("OpenApp", &args, &ctx).is_err());
    }
}
