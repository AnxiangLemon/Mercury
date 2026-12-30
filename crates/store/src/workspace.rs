use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use mercury_core::{Context, atomic_write};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Value, value::RawValue};

use super::{Object, StoreResult, arg, lock, read_optional};

static EDIT: Mutex<()> = Mutex::new(());

#[derive(Deserialize)]
struct Slots {
    #[serde(default)]
    version: u32,
    slots: Vec<Object<Slot>>,
}

#[derive(Deserialize)]
struct Slot {
    id: SlotId,
    nodes: Option<Vec<IgnoredAny>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SlotId {
    Text(String),
    Number(u64),
}

#[derive(Deserialize)]
struct Collection {
    #[serde(default)]
    version: u32,
    #[serde(rename = "projects")]
    _projects: Vec<HashMap<String, IgnoredAny>>,
}

type Sections<'a> = BTreeMap<String, &'a RawValue>;

fn check_version(name: &str, version: u32, max: u32) -> StoreResult<()> {
    if version > max {
        return Err(format!("不支持的 {name} 版本：{version}"));
    }
    Ok(())
}

// The renderer indexes slots by String(slot.id) and skips empty PB trees.
// Reject entries it cannot restore before a later autosave can discard them.
fn validate<'a>(name: &str, text: &'a str) -> StoreResult<Option<Sections<'a>>> {
    if !text.trim_start().starts_with('{') {
        return Err(format!("{name} 必须是 JSON 对象"));
    }
    let invalid = |e: serde_json::Error| format!("{name} 格式无效：{e}");
    match name {
        "pb_trees.json" | "diff_sessions.json" => {
            let doc: Slots = serde_json::from_str(text).map_err(invalid)?;
            check_version(name, doc.version, 1)?;
            let mut ids = HashSet::new();
            for (index, slot) in doc.slots.iter().enumerate() {
                let id = match &slot.id {
                    SlotId::Text(s) => s.clone(),
                    SlotId::Number(n) if (1..=9_007_199_254_740_991).contains(n) => n.to_string(),
                    SlotId::Number(_) => return Err(format!("{name} 存在无效的数字标签 ID")),
                };
                if id.trim().is_empty() || id == "__proto__" || !ids.insert(id) {
                    return Err(format!("{name} 第 {} 个标签的 ID 无效或重复", index + 1));
                }
                if name == "pb_trees.json" && slot.nodes.as_ref().is_none_or(Vec::is_empty) {
                    return Err(format!("{name} 第 {} 个标签没有可恢复的节点", index + 1));
                }
            }
            Ok(None)
        }
        "request-collection.json" => {
            let doc: Collection = serde_json::from_str(text).map_err(invalid)?;
            check_version(name, doc.version, 2)?;
            Ok(None)
        }
        _ => {
            let sections: Sections = serde_json::from_str(text).map_err(invalid)?;
            if let Some(v) = sections.get("version") {
                check_version(name, serde_json::from_str(v.get()).map_err(invalid)?, 1)?;
            }
            Ok(Some(sections))
        }
    }
}

pub(super) fn dispatch(method: &str, args: &[Value], ctx: &Context) -> StoreResult<Value> {
    let name = match method {
        "LoadPreferences" | "SavePreferences" => "preferences.json",
        "LoadRequestCollection" | "SaveRequestCollection" => "request-collection.json",
        "LoadDiffSessions" | "SaveDiffSessions" => "diff_sessions.json",
        "LoadPbTrees" | "SavePbTrees" => "pb_trees.json",
        _ => return Err(format!("未知存储方法：{method}")),
    };
    let path = ctx.data_dir.join(name);
    let _lock = lock(&EDIT);
    let current = read_optional(&path)?.unwrap_or_default();
    let previous = if current.is_empty() {
        None
    } else {
        validate(name, &current).map_err(|e| format!("{e}，已保留原文件"))?
    };
    if method.starts_with("Load") {
        return Ok(Value::String(current));
    }
    let payload = arg(args, 0)?;
    let incoming = validate(name, payload)?;
    // The UI only emits sections known to this build. Retain any omitted
    // section verbatim, including the original precision of numeric values.
    if let (Some(previous), Some(mut incoming)) = (previous, incoming) {
        let count = incoming.len();
        for (key, raw) in previous {
            incoming.entry(key).or_insert(raw);
        }
        if count != incoming.len() {
            let merged = serde_json::to_vec(&incoming).map_err(|e| e.to_string())?;
            atomic_write(&path, &merged)?;
            return Ok(Value::Null);
        }
    }
    atomic_write(&path, payload.as_bytes())?;
    Ok(Value::Null)
}
