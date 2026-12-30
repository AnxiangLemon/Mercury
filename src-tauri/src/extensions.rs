//! A manifest is visible only when it and its executable are in the same installed directory.
use crate::{Reply, arg, files::read_limited};
use mercury_core::Context;
use serde_json::{Value, json};
use std::{collections::HashSet, fs, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

pub const METHODS: &[&str] = &["ListLocalExtensions", "RunLocalExtensionAction"];
const LIMIT: u64 = 64 << 20;

fn valid_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn items<'a>(entry: &'a Value, key: &str) -> &'a [Value] {
    entry[key].as_array().map(Vec::as_slice).unwrap_or_default()
}
fn named(entry: &Value) -> bool {
    valid_id(entry["id"].as_str().unwrap_or(""))
        && entry["label"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
}
fn distinct_labels(entries: &[Value]) -> bool {
    let mut ids = HashSet::new();
    entries.iter().all(|entry| {
        named(entry)
            && ids.insert(entry["id"].as_str())
            && (entry["successMessage"].is_null() || entry["successMessage"].is_string())
    })
}

fn valid_choices(group: &Value) -> bool {
    let mut values = HashSet::new();
    let choices = items(group, "values");
    !choices.is_empty()
        && choices.iter().all(|v| {
            v["label"].as_str().is_some_and(|s| !s.trim().is_empty())
                && v["value"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && values.insert(s))
        })
}

fn string_options(options: &Value) -> bool {
    options
        .as_object()
        .is_some_and(|map| map.values().all(Value::is_string))
}

fn has_action(m: &Value, action: &str) -> bool {
    valid_id(action)
        && (items(m, "dataActions")
            .iter()
            .any(|d| d["action"] == action)
            || items(m, "codecTools")
                .iter()
                .any(|t| items(t, "actions").iter().any(|a| a["id"] == action)))
}
fn installed(ctx: &Context, id: &str) -> Result<(PathBuf, Value), String> {
    if !valid_id(id) {
        return Err("扩展标识无效".into());
    }
    let base = ctx.data_dir.join("extensions");
    let dir = base.join(id);
    let manifest = dir.join("extension.json");
    if base.is_symlink() || dir.is_symlink() || manifest.is_symlink() {
        return Err("扩展目录不能是符号链接".into());
    }
    let raw = read_limited(&manifest, 1 << 20)?;
    let mut m: Value =
        serde_json::from_slice(raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&raw))
            .map_err(|e| format!("扩展清单无效：{e}"))?;
    if m["version"] != 1 || m["id"] != id || !named(&m) {
        return Err("扩展清单与安装目录不匹配".into());
    }
    let name = m["executable"].as_str().ok_or("缺少扩展程序名")?;
    if name.is_empty()
        || name.contains(['\\', '/', ':', '\0'])
        || (cfg!(windows) && !name.to_ascii_lowercase().ends_with(".exe"))
    {
        return Err("扩展必须使用同目录的可执行文件".into());
    }
    let exe = dir.join(name);
    if !exe.is_file()
        || exe.is_symlink()
        || exe.canonicalize().map_err(|e| e.to_string())?.parent()
            != Some(dir.canonicalize().map_err(|e| e.to_string())?.as_path())
    {
        return Err("找不到有效的扩展程序".into());
    }
    for key in ["dataActions", "codecTools"] {
        if m[key].is_null() {
            m[key] = json!([]);
        }
        if !m[key].is_array() || !distinct_labels(items(&m, key)) {
            return Err("扩展操作声明无效".into());
        }
    }
    if items(&m, "dataActions").is_empty() && items(&m, "codecTools").is_empty() {
        return Err("扩展没有声明操作".into());
    }
    for tool in items(&m, "codecTools") {
        let actions = items(tool, "actions");
        if actions.is_empty() || !distinct_labels(actions) {
            return Err("扩展按钮无效".into());
        }
        if !tool["canSwap"].is_null() && !tool["canSwap"].is_boolean() {
            return Err("扩展交换开关无效".into());
        }
        let choices = items(tool, "choices");
        if (!tool["choices"].is_null() && !tool["choices"].is_array())
            || !distinct_labels(choices)
            || !choices.iter().all(valid_choices)
        {
            return Err("扩展选项无效".into());
        }
    }
    for item in items(&m, "dataActions") {
        if !item["options"].is_null() && !string_options(&item["options"]) {
            return Err("扩展预设参数必须为文本".into());
        }
        if !valid_id(item["action"].as_str().unwrap_or("")) {
            return Err("扩展菜单项无效".into());
        }
    }
    m.as_object_mut().unwrap().remove("executable");
    Ok((exe, m))
}

pub fn dispatch(method: &str, args: &[Value], ctx: &Context) -> Reply {
    match method {
        "ListLocalExtensions" => {
            let dir = ctx.data_dir.join("extensions");
            if !dir.exists() {
                return Ok(json!([]));
            }
            let mut all = Vec::new();
            for entry in fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
                if let Some(id) = entry.file_name().to_str()
                    && let Ok((_, m)) = installed(ctx, id)
                {
                    all.push(m);
                }
            }
            all.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
            Ok(Value::Array(all))
        }
        "RunLocalExtensionAction" => run(
            ctx,
            arg(args, 0)?,
            arg(args, 1)?,
            arg(args, 2)?,
            args.get(3).ok_or("缺少扩展参数")?,
        )
        .map(Value::String),
        _ => Err("未知扩展操作".into()),
    }
}

pub fn run(
    ctx: &Context,
    id: &str,
    action: &str,
    input: &str,
    options: &Value,
) -> Result<String, String> {
    let (exe, m) = installed(ctx, id)?;
    if !has_action(&m, action) {
        return Err("扩展没有声明此操作".into());
    }
    if !string_options(options) {
        return Err("扩展参数必须为文本".into());
    }
    let request =
        serde_json::to_vec(&json!({"version":1,"action":action,"input":input,"options":options}))
            .map_err(|e| e.to_string())?;
    if request.len() as u64 > LIMIT {
        return Err("扩展输入超过 64 MiB".into());
    }
    // Called on the blocking pool, never on a WebView or Tokio I/O thread.
    tauri::async_runtime::block_on(async {
        timeout(Duration::from_secs(30), exchange(exe, request))
            .await
            .map_err(|_| "本地扩展运行超时（30 秒）")?
    })
}
async fn exchange(exe: PathBuf, request: Vec<u8>) -> Result<String, String> {
    let mut command = Command::new(&exe);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .current_dir(exe.parent().ok_or("扩展目录无效")?)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动扩展失败：{e}"))?;
    let mut stdin = child.stdin.take().ok_or("无法写入扩展")?;
    let mut stdout = child.stdout.take().ok_or("无法读取扩展")?.take(LIMIT + 1);
    let mut output = Vec::new();
    let send = async move {
        stdin.write_all(&request).await?;
        stdin.shutdown().await
    };
    let read = async {
        stdout.read_to_end(&mut output).await?;
        if output.len() as u64 > LIMIT {
            return Err(std::io::Error::other("扩展输出超过 64 MiB"));
        }
        Ok(())
    };
    let (_, _, status) = tokio::try_join!(send, read, child.wait()).map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("扩展异常退出：{status}"));
    }
    parse_response(&output)
}

fn parse_response(bytes: &[u8]) -> Result<String, String> {
    let result: Value = serde_json::from_slice(bytes).map_err(|_| "扩展未返回有效的 JSON")?;
    if result["version"] != 1 || (!result["error"].is_null() && !result["error"].is_string()) {
        return Err("扩展响应格式或版本不兼容，需使用 version 1".into());
    }
    if let Some(err) = result["error"].as_str().filter(|s| !s.is_empty()) {
        return Err(err.into());
    }
    result["output"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "扩展未返回文本结果".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn response_version_and_output_match_protocol() {
        for invalid in [
            r#"{}"#,
            r#"{"output":"old"}"#,
            r#"{"version":2,"output":"new"}"#,
            r#"{"version":1,"error":false,"output":"no"}"#,
            r#"{"version":1,"output":5}"#,
        ] {
            assert!(parse_response(invalid.as_bytes()).is_err());
        }
        assert_eq!(parse_response(br#"{"version":1,"output":""}"#).unwrap(), "");
        assert_eq!(
            parse_response(br#"{"version":1,"error":"fixture","output":"bad"}"#).unwrap_err(),
            "fixture"
        );
    }

    #[test]
    fn ignores_duplicate_or_ill_typed_descriptors() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().to_owned());
        let p = dir.path().join("extensions/format-tools");
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("format-tools.exe"), b"").unwrap();
        let source: Value =
            serde_json::from_str(include_str!("../../examples/format-tools/extension.json"))
                .unwrap();
        let visible = |m: &Value| {
            fs::write(p.join("extension.json"), m.to_string()).unwrap();
            dispatch("ListLocalExtensions", &[], &ctx)
                .unwrap()
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(visible(&source), 1);
        for ptr in [
            "/dataActions",
            "/codecTools",
            "/codecTools/0/actions",
            "/codecTools/0/choices",
            "/codecTools/0/choices/0/values",
        ] {
            let mut m = source.clone();
            let rows = m.pointer_mut(ptr).unwrap().as_array_mut().unwrap();
            rows.push(rows[0].clone());
            assert_eq!(visible(&m), 0, "duplicate {ptr}");
        }
        for (ptr, bad) in [
            ("/codecTools/0/canSwap", json!("yes")),
            ("/codecTools/0/choices/0/values/0/value", json!("")),
            ("/codecTools/0/choices/0/values/0/label", json!("  ")),
            ("/dataActions/0/options/letterCase", json!(false)),
            ("/dataActions/0/successMessage", json!(1)),
        ] {
            let mut m = source.clone();
            *m.pointer_mut(ptr).unwrap() = bad;
            assert_eq!(visible(&m), 0, "invalid {ptr}");
        }
    }

    #[test]
    fn validates_manifest_before_execution() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().to_owned());
        let p = dir.path().join("extensions/test");
        fs::create_dir_all(&p).unwrap();
        let mut manifest = json!({"version":1,"id":"test","label":"Test","executable":"..\\other.exe","dataActions":[{"id":"format","action":"lower","label":"Lower"}]});
        let file = p.join("extension.json");
        fs::write(&file, manifest.to_string()).unwrap();
        assert!(installed(&ctx, "../test").is_err());
        assert!(installed(&ctx, "test").is_err());
        manifest["executable"] = json!("example.exe");
        fs::write(&file, manifest.to_string()).unwrap();
        fs::write(p.join("example.exe"), b"").unwrap();
        let (_, view) = installed(&ctx, "test").unwrap();
        assert!(view.get("executable").is_none());
        assert!(has_action(&view, "lower"));
        assert!(!has_action(&view, "other"));
        assert!(run(&ctx, "test", "other", "", &json!({})).is_err());
    }
}
