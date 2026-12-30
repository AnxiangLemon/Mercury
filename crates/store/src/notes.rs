//! Field-level note edits shared by the UI and other local callers.
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use mercury_core::{Context, atomic_write};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{StoreResult, lock, read_optional};

const VERSION: u32 = 5;
static EDIT: Mutex<()> = Mutex::new(());

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Todo {
    #[serde(deserialize_with = "super::nullable")]
    id: String,
    #[serde(deserialize_with = "super::nullable")]
    text: String,
    #[serde(deserialize_with = "super::nullable")]
    done: bool,
    #[serde(deserialize_with = "super::nullable")]
    pinned: bool,
    #[serde(deserialize_with = "super::nullable")]
    archived: bool,
    #[serde(deserialize_with = "super::nullable")]
    archived_at: i64,
    #[serde(deserialize_with = "super::nullable")]
    created_at: i64,
    #[serde(deserialize_with = "super::nullable")]
    done_at: i64,
    #[serde(deserialize_with = "super::nullable")]
    order: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    #[serde(deserialize_with = "super::nullable")]
    by: String,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Log {
    #[serde(deserialize_with = "super::nullable")]
    id: String,
    #[serde(deserialize_with = "super::nullable")]
    at: i64,
    #[serde(deserialize_with = "super::nullable")]
    text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    #[serde(deserialize_with = "super::nullable")]
    by: String,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Note {
    #[serde(deserialize_with = "super::nullable")]
    id: String,
    #[serde(deserialize_with = "super::nullable")]
    kind: String,
    #[serde(deserialize_with = "super::nullable")]
    title: String,
    #[serde(deserialize_with = "super::nullable")]
    content: String,
    #[serde(deserialize_with = "super::nullable")]
    pinned: bool,
    #[serde(deserialize_with = "super::nullable")]
    created_at: i64,
    #[serde(deserialize_with = "super::nullable")]
    updated_at: i64,
    #[serde(deserialize_with = "super::nullable")]
    deleted_at: i64,
    #[serde(deserialize_with = "super::nullable")]
    order: f64,
    #[serde(deserialize_with = "super::nullable")]
    key: String,
    #[serde(deserialize_with = "super::nullable")]
    path: String,
    #[serde(deserialize_with = "super::nullable")]
    status: String,
    #[serde(deserialize_with = "super::nullable")]
    next_step: String,
    #[serde(deserialize_with = "super::nullable")]
    todos: Vec<Todo>,
    #[serde(deserialize_with = "super::nullable")]
    log: Vec<Log>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Default, Deserialize, Serialize)]
struct Document {
    #[serde(default, deserialize_with = "super::nullable")]
    version: u32,
    #[serde(default, deserialize_with = "super::nullable")]
    revision: u64,
    #[serde(deserialize_with = "super::nullable")]
    notes: Vec<Note>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Operation {
    op: String,
    #[serde(default)]
    note_id: String,
    #[serde(default)]
    id: String,
    note: Option<Note>,
    todo: Option<Todo>,
    log: Option<Log>,
    patch: Option<Map<String, Value>>,
}

fn timestamp(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

// Legacy files can lack identifiers. Derive stable IDs without modifying a file
// on read; otherwise a subsequent patch could no longer find its target.
fn fill_ids<'a>(items: impl Iterator<Item = &'a mut String>, prefix: &str) -> StoreResult<()> {
    let mut ids = HashSet::new();
    let mut missing = Vec::new();
    for (index, id) in items.enumerate() {
        if id.is_empty() {
            missing.push((index, id));
        } else if !ids.insert(id.as_str()) {
            // A patch would edit only the first match, whereas removal would
            // remove every match. Do not write an ambiguous document.
            let kind = match prefix {
                "t" => "待办",
                "l" => "进度日志",
                _ => "便签",
            };
            return Err(format!("第 {} 条{kind}的 ID 重复，已保留原文件", index + 1));
        }
    }
    for (index, id) in missing {
        *id = format!("{prefix}_legacy_{index}");
        while ids.contains(id.as_str()) {
            id.push('_');
        }
    }
    Ok(())
}

impl Todo {
    fn normalize(&mut self, now: i64) {
        if self.created_at <= 0 {
            self.created_at = now;
        }
        if !self.archived {
            self.archived_at = 0;
        } else if self.archived_at <= 0 {
            self.archived_at = now;
        }
        if self.done || self.archived {
            self.pinned = false;
        }
    }
}

impl Log {
    fn normalize(&mut self, now: i64) {
        if self.at <= 0 {
            self.at = now;
        }
    }
}

impl Note {
    // Normalize metadata only. The editor controls input length, legacy text stays lossless.
    fn normalize_fields(&mut self, now: i64) {
        if self.kind != "project" {
            self.kind = "note".into();
        }
        if !matches!(
            self.status.as_str(),
            "active" | "paused" | "blocked" | "done"
        ) {
            self.status = if self.kind == "project" { "active" } else { "" }.into();
        }
        if self.created_at <= 0 {
            self.created_at = now;
        }
        if self.updated_at <= 0 {
            self.updated_at = self.created_at;
        }
        self.deleted_at = self.deleted_at.max(0);
        if self.deleted_at > 0 {
            self.pinned = false;
        }
    }

    fn normalize(&mut self, now: i64) -> StoreResult<()> {
        self.normalize_fields(now);
        fill_ids(self.todos.iter_mut().map(|t| &mut t.id), "t")?;
        fill_ids(self.log.iter_mut().map(|l| &mut l.id), "l")?;
        for todo in &mut self.todos {
            todo.normalize(now);
        }
        for entry in &mut self.log {
            entry.normalize(now);
        }
        Ok(())
    }
}

fn load(ctx: &Context) -> StoreResult<Document> {
    let path = ctx.data_dir.join("notes.json");
    let raw = read_optional(&path)?.unwrap_or_default();
    let text = raw.trim();
    let mut doc = if text.is_empty() {
        Document::default()
    } else if text.starts_with('[') {
        let notes = serde_json::from_str(text).map_err(|e| format!("解析旧版便签失败：{e}"))?;
        Document {
            notes,
            ..Default::default()
        }
    } else {
        serde_json::from_str(text).map_err(|e| format!("解析便签失败：{e}"))?
    };
    if doc.version > VERSION {
        return Err(format!("不支持的便签版本 {}，已保留原文件", doc.version));
    }
    doc.version = VERSION;
    let modified = path
        .metadata()
        .and_then(|m| m.modified())
        .unwrap_or_else(|_| SystemTime::now());
    let fallback_time = timestamp(modified);
    fill_ids(doc.notes.iter_mut().map(|n| &mut n.id), "n")?;
    for note in &mut doc.notes {
        note.normalize(fallback_time)?;
    }
    Ok(doc)
}

// An edit only touches the explicitly listed fields. IDs, creation timestamps,
// and nested collections cannot be overwritten by a parent patch.
macro_rules! patch {
    ($item:ident, $changes:expr, $($key:literal => $field:ident),+ $(,)?) => {
        for (key, value) in $changes.ok_or("patch 必须是 JSON 对象")? {
            if value.is_null() {
                continue;
            }
            match key.as_str() {
                $($key => {
                    $item.$field = serde_json::from_value(value)
                        .map_err(|_| format!("字段 {key} 类型错误"))?;
                },)+
                _ => {}
            }
        }
    };
}

fn apply(doc: &mut Document, op: Operation, now: i64) -> StoreResult<()> {
    match op.op.as_str() {
        "createNote" => {
            let mut note = op
                .note
                .filter(|n| !n.id.trim().is_empty())
                .ok_or("缺少 note.id")?;
            if doc.notes.iter().any(|n| n.id == note.id) {
                return Err(format!("便签 {} 已存在", note.id));
            }
            note.key = note.key.trim().to_owned();
            note.path = note.path.trim().to_owned();
            note.normalize(now)?;
            doc.notes.insert(0, note);
            return Ok(());
        }
        "purgeNote" => {
            doc.notes.retain(|n| n.id != op.note_id);
            return Ok(());
        }
        "patchNote" | "addTodo" | "patchTodo" | "removeTodo" | "addLog" | "patchLog"
        | "removeLog" => {}
        _ => return Err("未知操作".into()),
    }
    // Concurrent deletion takes precedence over a stale edit.
    let Some(note) = doc.notes.iter_mut().find(|n| n.id == op.note_id) else {
        return Ok(());
    };
    match op.op.as_str() {
        "patchNote" => {
            patch!(note, op.patch,
                "kind" => kind, "title" => title, "content" => content, "pinned" => pinned,
                "updatedAt" => updated_at, "deletedAt" => deleted_at, "order" => order,
                "key" => key, "path" => path, "status" => status, "nextStep" => next_step,
            );
            note.normalize_fields(now);
        }
        "addTodo" => {
            let mut todo = op.todo.filter(|t| !t.id.is_empty()).ok_or("缺少 todo.id")?;
            if !note.todos.iter().any(|t| t.id == todo.id) {
                todo.normalize(now);
                note.todos.push(todo);
            }
        }
        "patchTodo" => {
            if let Some(todo) = note.todos.iter_mut().find(|t| t.id == op.id) {
                let (done, done_at) = (todo.done, todo.done_at);
                patch!(todo, op.patch,
                    "text" => text, "done" => done, "pinned" => pinned, "archived" => archived,
                    "archivedAt" => archived_at, "doneAt" => done_at, "order" => order, "by" => by,
                );
                if !done && todo.done && todo.done_at == done_at {
                    todo.done_at = now;
                }
                todo.normalize(now);
            }
        }
        "removeTodo" => note.todos.retain(|t| t.id != op.id),
        "addLog" => {
            let mut entry = op.log.filter(|l| !l.id.is_empty()).ok_or("缺少 log.id")?;
            if !note.log.iter().any(|l| l.id == entry.id) {
                entry.normalize(now);
                note.log.push(entry);
            }
        }
        "patchLog" => {
            if let Some(entry) = note.log.iter_mut().find(|l| l.id == op.id) {
                patch!(entry, op.patch, "text" => text, "at" => at, "by" => by);
                entry.normalize(now);
            }
        }
        "removeLog" => note.log.retain(|l| l.id != op.id),
        _ => return Err("未知操作".into()),
    }
    Ok(())
}

pub(super) fn snapshot(ctx: &Context) -> StoreResult<String> {
    let _guard = lock(&EDIT);
    serde_json::to_string(&load(ctx)?).map_err(|e| e.to_string())
}

/// Atomically apply one batch, then notify listeners outside the edit lock.
/// Callers supply the event source themselves; the webview always uses "ui".
pub fn apply_notes(ctx: &Context, ops_json: &str, source: &str) -> StoreResult<u64> {
    let ops: Vec<Operation> =
        serde_json::from_str(ops_json).map_err(|e| format!("便签操作格式错误：{e}"))?;
    let revision = {
        let _guard = lock(&EDIT);
        let mut doc = load(ctx)?;
        if ops.is_empty() {
            return Ok(doc.revision);
        }
        let now = timestamp(SystemTime::now());
        for (i, op) in ops.into_iter().enumerate() {
            let name = op.op.clone();
            apply(&mut doc, op, now)
                .map_err(|e| format!("第 {} 条操作（{name}）无效：{e}", i + 1))?;
        }
        doc.revision = doc.revision.checked_add(1).ok_or("便签修订号已达上限")?;
        let data = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
        atomic_write(&ctx.data_dir.join("notes.json"), &data)?;
        doc.revision
    };
    ctx.emit(
        "notes:changed",
        json!({ "revision": revision, "source": source }),
    );
    Ok(revision)
}
