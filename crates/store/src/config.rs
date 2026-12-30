use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Mutex;

use mercury_core::{Context, atomic_write};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{StoreResult, arg, lock, read_optional};

static APPS: Mutex<()> = Mutex::new(());
static LABELS: Mutex<()> = Mutex::new(());
static TEXT: Mutex<()> = Mutex::new(());

const DEFAULT_LABELS: [&str; 20] = [
    "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖", "拾", "One", "Two", "Three", "Four",
    "Five", "Six", "Seven", "Eight", "Nine", "Ten",
];

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Group {
    #[serde(alias = "GroupName", alias = "groupname")]
    group_name: String,
    #[serde(default, alias = "Buttons", deserialize_with = "super::nullable")]
    buttons: Vec<Button>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Button {
    #[serde(alias = "Label")]
    label: String,
    #[serde(default, alias = "Path", deserialize_with = "super::nullable")]
    path: String,
    #[serde(
        default,
        alias = "IsLink",
        alias = "islink",
        deserialize_with = "super::nullable"
    )]
    is_link: bool,
    // Preserve older tag / tagType fields when updating a shortcut.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

fn new_group(name: &str) -> Group {
    Group {
        group_name: name.to_owned(),
        buttons: vec![],
        extra: Map::new(),
    }
}

fn save_config(path: &Path, config: &impl Serialize) -> StoreResult<()> {
    let bytes = serde_json::to_vec_pretty(config).map_err(|e| e.to_string())?;
    atomic_write(path, &bytes)
}

fn load_apps(path: &Path) -> StoreResult<Vec<Group>> {
    if path.is_symlink() {
        return Err("工具配置不能是符号链接".into());
    }
    match fs::read(path) {
        Ok(bytes) => {
            let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
            if let Ok(groups) = serde_json::from_slice::<Vec<Group>>(json)
                && !groups.is_empty()
            {
                return Ok(groups);
            }
            // Never replace a malformed original unless the backup succeeded.
            if !bytes.is_empty() {
                let mut backup = path.with_extension("json.bak");
                let mut n = 1;
                while backup.is_file() {
                    backup = path.with_extension(format!("json.bak.{n}"));
                    n += 1;
                }
                atomic_write(&backup, &bytes)?;
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(format!("读取工具配置失败：{err}")),
    }
    let groups = vec![new_group("默认配置")];
    save_config(path, &groups)?;
    Ok(groups)
}

pub(super) fn apps(method: &str, args: &[Value], ctx: &Context) -> StoreResult<Value> {
    let _lock = lock(&APPS);
    let path = ctx.data_dir.join("apps.json");
    let mut groups = load_apps(&path)?;
    if method == "GetAppConfig" {
        return serde_json::to_value(groups).map_err(|e| e.to_string());
    }
    let name = arg(args, 0)?;
    if name.trim().is_empty() {
        return Err("组名不能为空".into());
    }
    let old = groups.iter().position(|g| g.group_name == name);
    match method {
        "DeleteConfig" => {
            let index = old.ok_or_else(|| format!("未找到组：{name}"))?;
            let buttons = &mut groups[index].buttons;
            let label = arg(args, 1)?;
            let len = buttons.len();
            buttons.retain(|b| b.label != label);
            if buttons.len() == len {
                return Err(format!("未找到标签：{label}"));
            }
        }
        "RenameCategory" => {
            let index = old.ok_or_else(|| format!("未找到组：{name}"))?;
            let new_name = arg(args, 1)?.trim();
            if new_name.is_empty() {
                return Err("组名不能为空".into());
            }
            if groups.iter().any(|g| g.group_name == new_name) {
                return Err(format!("组名已存在：{new_name}"));
            }
            groups[index].group_name = new_name.into();
        }
        "UpdateConfig" | "AddOrUpdateConfig" => {
            let (label, target, is_link) = if method == "UpdateConfig" {
                let target = arg(args, 1)?;
                let leaf = target
                    .trim_end_matches(['/', '\\'])
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or_default();
                let label = Path::new(leaf)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or("无法从文件名获取工具标签")?;
                (label, target, false)
            } else {
                let is_link = args
                    .get(3)
                    .and_then(Value::as_bool)
                    .ok_or("isLink 必须是布尔值")?;
                (arg(args, 1)?, arg(args, 2)?, is_link)
            };
            if label.trim().is_empty() || target.trim().is_empty() {
                return Err("工具标签和路径不能为空".into());
            }
            let index = old.unwrap_or_else(|| {
                groups.push(new_group(name));
                groups.len() - 1
            });
            let buttons = &mut groups[index].buttons;
            if let Some(button) = buttons.iter_mut().find(|b| b.label == label) {
                button.path = target.to_owned();
                button.is_link = is_link;
            } else {
                buttons.push(Button {
                    label: label.into(),
                    path: target.into(),
                    is_link,
                    extra: Map::new(),
                });
            }
        }
        _ => return Err("未知工具配置操作".into()),
    }
    save_config(&path, &groups)?;
    Ok(Value::Null)
}

type Labels = BTreeMap<String, String>;
type Overrides = BTreeMap<String, Option<String>>;

pub(super) fn labels(method: &str, args: &[Value], ctx: &Context) -> StoreResult<Value> {
    let _lock = lock(&LABELS);
    let path = ctx.data_dir.join("data_tabs.json");
    let mut overrides = match read_optional(&path)? {
        Some(raw) => serde_json::from_str::<Option<Overrides>>(&raw)
            .map_err(|e| format!("解析 Data 标签配置失败：{e}"))?
            .unwrap_or_default(),
        None => Overrides::new(),
    };
    let labels: Labels = DEFAULT_LABELS
        .iter()
        .enumerate()
        .map(|(index, default)| {
            let key = (index + 1).to_string();
            let label = overrides
                .get(&key)
                .and_then(Option::as_deref)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(default);
            (key, label.to_owned())
        })
        .collect();
    if method == "GetDataTabLabels" {
        return serde_json::to_value(labels).map_err(|e| e.to_string());
    }
    let key = arg(args, 0)?;
    let label = arg(args, 1)?.trim();
    if label.is_empty() {
        return Err("标签不能为空".into());
    }
    if !labels.contains_key(key) {
        return Err(format!("无效的分组：{key}"));
    }
    if labels.iter().any(|(k, v)| k != key && v == label) {
        return Err(format!("标签已存在：{label}"));
    }
    overrides.insert(key.into(), Some(label.into()));
    save_config(&path, &overrides)?;
    Ok(Value::Null)
}

pub(super) fn text(method: &str, args: &[Value], ctx: &Context) -> StoreResult<Value> {
    let name = arg(args, 0)?;
    let file = name
        .strip_prefix("data/")
        .or_else(|| name.strip_prefix("data\\"))
        .unwrap_or(name);
    // The renderer can only address Data tabs. Never treat this argument as an arbitrary path.
    let key = file
        .strip_prefix("InputData_")
        .ok_or("无效的 Data 文件名")?;
    let index = key.parse::<usize>().map_err(|_| "无效的 Data 分组")?;
    if !(1..=DEFAULT_LABELS.len()).contains(&index) || index.to_string() != key {
        return Err("无效的 Data 分组".into());
    }
    let _lock = lock(&TEXT);
    let path = ctx.data_dir.join(format!("InputData_{index}"));
    if method == "ReadText" {
        if let Some(data) = read_optional(&path)? {
            return Ok(Value::String(data));
        }
        fs::create_dir_all(&ctx.data_dir).map_err(|e| format!("创建数据目录失败：{e}"))?;
        // A concurrent first save may have won the race between read and
        // create. Never replace that new content with an empty file.
        return match fs::File::create_new(&path) {
            Ok(_) => Ok(Value::String(String::new())),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => read_optional(&path)?
                .map(Value::String)
                .ok_or_else(|| "Data 文件已发生变化，请重新读取".into()),
            Err(e) => Err(format!("创建 Data 文件失败：{e}")),
        };
    }
    if path.is_symlink() {
        return Err("Data 文件不能是符号链接".into());
    }
    atomic_write(&path, arg(args, 1)?.as_bytes())?;
    Ok(Value::Null)
}
