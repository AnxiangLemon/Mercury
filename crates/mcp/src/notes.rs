//! Typed, non-deleting note tools. Paths are labels compared as strings only.
use std::{fmt::Write, sync::Mutex};

use chrono::{Local, TimeZone};
use mercury_core::Context;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{now_ms, tools::ToolResult};

static EDIT: Mutex<()> = Mutex::new(());

#[derive(Deserialize)]
struct Snapshot {
    notes: Vec<Note>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    id: String,
    title: String,
    content: String,
    kind: String,
    status: String,
    key: String,
    path: String,
    next_step: String,
    pinned: bool,
    order: f64,
    created_at: i64,
    updated_at: i64,
    deleted_at: i64,
    todos: Vec<Todo>,
    log: Vec<LogEntry>,
}

#[derive(Deserialize)]
struct Todo {
    id: String,
    text: String,
    order: f64,
    pinned: bool,
    done: bool,
    #[serde(rename = "doneAt")]
    done_at: i64,
    archived: bool,
}

#[derive(Deserialize)]
struct LogEntry {
    text: String,
    at: i64,
    #[serde(default)]
    by: String,
}

fn snapshot(ctx: &Context) -> Result<Vec<Note>, String> {
    let data = mercury_store::dispatch("NotesSnapshot", &[], ctx)
        .map_err(|_| "无法读取便签，请在桌面端检查")?;
    let doc: Snapshot =
        serde_json::from_str(data.as_str().ok_or("便签快照无效")?).map_err(|_| "便签快照无效")?;
    Ok(doc.notes)
}

fn commit(ctx: &Context, ops: Vec<Value>) -> Result<(), String> {
    mercury_store::apply_notes(ctx, &Value::Array(ops).to_string(), "mcp")
        .map(|_| ())
        .map_err(|_| "无法保存便签，请在桌面端检查".into())
}

fn display_time(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn normalize_path(s: &str) -> String {
    // Project directories are labels. Resolve separators and dot components
    // lexically, without consulting the filesystem or following links.
    let s = s.trim().replace('\\', "/").to_lowercase();
    let (prefix, root) = if s.starts_with("//") {
        ("//", 2)
    } else if s.starts_with('/') {
        ("/", 0)
    } else if s.as_bytes().get(1) == Some(&b':') {
        ("", 1)
    } else {
        ("", 0)
    };
    let mut parts = Vec::new();
    for part in s.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.len() > root && parts.last() != Some(&"..") => {
                parts.pop();
            }
            ".." if root != 0 || !prefix.is_empty() => {}
            _ => parts.push(part),
        }
    }
    format!("{prefix}{}", parts.join("/"))
        .trim_end_matches('/')
        .to_owned()
}

fn resolve<'a>(items: &'a [Note], reference: &str) -> Result<&'a Note, String> {
    let reference = reference.trim();
    if reference.is_empty() {
        return Err("请提供 ref".into());
    }
    let active = items.iter().filter(|n| n.deleted_at == 0);
    if let Some(note) = active.clone().find(|n| n.id == reference) {
        return Ok(note);
    }
    let needle = reference.to_lowercase();
    let mut keys = active
        .clone()
        .filter(|n| n.key.trim().to_lowercase() == needle);
    if let Some(note) = keys.next() {
        return if keys.next().is_none() {
            Ok(note)
        } else {
            Err("项目标识不唯一，请用 id".into())
        };
    }
    let target = normalize_path(reference);
    let mut paths = active
        .clone()
        .filter_map(|n| {
            let p = normalize_path(&n.path);
            (!p.is_empty()
                && (target == p || target.strip_prefix(&p).is_some_and(|s| s.starts_with('/'))))
            .then_some((p.len(), n))
        })
        .collect::<Vec<_>>();
    paths.sort_by_key(|(len, _)| std::cmp::Reverse(*len));
    if let Some((len, note)) = paths.first() {
        return if paths.get(1).is_some_and(|(l, _)| l == len) {
            Err("项目目录不唯一，请用 id".into())
        } else {
            Ok(note)
        };
    }
    let mut titles = active.filter(|n| n.title.trim().to_lowercase() == needle);
    let note = titles.next().ok_or("没有找到便签，可用 note_list 查看")?;
    if titles.next().is_some() {
        return Err("便签标题不唯一，请用 id".into());
    }
    Ok(note)
}

impl Note {
    fn heading(&self) -> String {
        let mut out = format!(
            "{} [{}]",
            if self.title.is_empty() {
                "（无标题）"
            } else {
                &self.title
            },
            self.id
        );
        if self.kind == "project" {
            let status = match self.status.as_str() {
                "paused" => "暂停",
                "blocked" => "受阻",
                "done" => "已完成",
                _ => "进行中",
            };
            let _ = write!(out, " 项目·{status}");
            if !self.key.is_empty() {
                let _ = write!(out, " key={}", self.key);
            }
        }
        if self.pinned {
            out.push_str(" 置顶");
        }
        if self.deleted_at > 0 {
            out.push_str(" 已归档");
        }
        out
    }

    fn progress(&self) -> String {
        let active = self.todos.iter().filter(|t| !t.archived);
        format!(
            "{}/{}",
            active.clone().filter(|t| t.done).count(),
            active.count()
        )
    }

    fn render(&self, limit: usize) -> String {
        let mut out = format!("# {}\n", self.heading());
        if self.kind == "project" {
            let _ = writeln!(out, "目录: {}\n下一步: {}", self.path, self.next_step);
        }
        let _ = writeln!(
            out,
            "创建: {}  更新: {}",
            display_time(self.created_at),
            display_time(self.updated_at)
        );
        let mut active: Vec<_> = self.todos.iter().filter(|t| !t.archived).collect();
        active.sort_by(|a, b| {
            a.done
                .cmp(&b.done)
                .then(b.pinned.cmp(&a.pinned))
                .then(a.order.total_cmp(&b.order))
        });
        let _ = writeln!(
            out,
            "\n## 待办（完成 {}，归档 {}）",
            self.progress(),
            self.todos.len() - active.len()
        );
        for todo in active {
            let detail = if todo.done && todo.done_at > 0 {
                format!(" 完成于 {}", display_time(todo.done_at))
            } else if todo.pinned {
                " 置顶".into()
            } else {
                String::new()
            };
            let _ = writeln!(
                out,
                "- [{}] {} [{}]{detail}",
                if todo.done { "x" } else { " " },
                todo.text,
                todo.id
            );
            if out.len() > 60_000 {
                return out;
            }
        }
        let mut log: Vec<_> = self.log.iter().rev().collect();
        log.sort_by_key(|l| std::cmp::Reverse(l.at));
        let _ = writeln!(out, "\n## 进度日志（共 {} 条）", log.len());
        for entry in log.into_iter().take(limit) {
            let _ = writeln!(
                out,
                "- {} {}{}",
                display_time(entry.at),
                if entry.by == "ai" { "[AI] " } else { "" },
                entry.text
            );
        }
        let _ = writeln!(out, "\n## 正文\n{}", self.content);
        out
    }

    fn matches(&self, q: &str) -> bool {
        q.is_empty()
            || [
                &self.title,
                &self.content,
                &self.key,
                &self.path,
                &self.next_step,
            ]
            .into_iter()
            .chain(self.todos.iter().map(|t| &t.text))
            .chain(self.log.iter().map(|l| &l.text))
            .any(|s| s.to_lowercase().contains(q))
    }
}

#[derive(Default, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct List {
    /// all、project 或 note
    kind: String,
    /// active、paused、blocked 或 done
    status: String,
    query: String,
    include_deleted: bool,
}

pub(super) fn list(ctx: &Context, input: List) -> ToolResult {
    if !matches!(input.kind.as_str(), "" | "all" | "project" | "note") {
        return Err("便签类型无效".into());
    }
    if !input.status.is_empty() {
        valid_status(&input.status)?;
    }
    let q = input.query.trim().to_lowercase();
    let mut notes: Vec<_> = snapshot(ctx)?
        .into_iter()
        .filter(|n| {
            (n.deleted_at == 0 || input.include_deleted)
                && (matches!(input.kind.as_str(), "" | "all") || n.kind == input.kind)
                && (input.status.is_empty() || n.status == input.status)
                && n.matches(&q)
        })
        .collect();
    notes.sort_by_key(|n| std::cmp::Reverse((n.pinned, n.updated_at)));
    let mut out = format!("共 {} 张\n", notes.len());
    for note in notes {
        let _ = writeln!(
            out,
            "- {}  待办 {}  更新 {}",
            note.heading(),
            note.progress(),
            display_time(note.updated_at)
        );
        if !note.next_step.is_empty() {
            let _ = writeln!(out, "  下一步: {}", note.next_step);
        }
        if let Some(last) = note.log.iter().max_by_key(|l| l.at) {
            let _ = writeln!(
                out,
                "  最近进度({}): {:.120}",
                display_time(last.at),
                last.text
            );
        }
        if out.len() > 60_000 {
            break;
        }
    }
    Ok(out)
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Get {
    #[serde(rename = "ref")]
    reference: String,
    #[serde(default)]
    log_limit: usize,
}

pub(super) fn get(ctx: &Context, input: Get) -> ToolResult {
    let limit = if input.log_limit == 0 {
        20
    } else {
        input.log_limit.min(100)
    };
    Ok(resolve(&snapshot(ctx)?, &input.reference)?.render(limit))
}

fn valid_status(status: &str) -> Result<(), String> {
    if !matches!(status, "active" | "paused" | "blocked" | "done") {
        return Err("status 只能是 active、paused、blocked、done".into());
    }
    Ok(())
}

fn valid_key(notes: &[Note], key: &str, id: &str) -> Result<(), String> {
    let needle = key.trim().to_lowercase();
    if key.chars().count() > 200 {
        return Err("项目标识过长".into());
    }
    if !needle.is_empty()
        && notes
            .iter()
            .any(|n| n.id != id && n.deleted_at == 0 && n.key.trim().to_lowercase() == needle)
    {
        return Err("项目标识已被使用".into());
    }
    Ok(())
}

fn todo_values(items: Vec<String>, mut order: f64) -> Result<Vec<Value>, String> {
    if items.len() > 100 {
        return Err("每次最多添加 100 条待办".into());
    }
    let mut values = Vec::new();
    for text in items {
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        if text.chars().count() > 500 {
            return Err("待办最多 500 字符".into());
        }
        order += 1024.0;
        values.push(json!({
            "id": format!("t_{}", Uuid::new_v4().simple()),
            "order": order,
            "by": "ai",
            "text": text,
        }));
    }
    Ok(values)
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Create {
    title: String,
    /// 默认 project，也可以是 note。
    #[serde(default)]
    kind: String,
    #[serde(default)]
    key: String,
    /// 仅作为项目标识保存，不读取本地目录。
    #[serde(default)]
    path: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    next_step: String,
    #[serde(default)]
    todos: Vec<String>,
}

pub(super) fn create(ctx: &Context, input: Create) -> ToolResult {
    let _guard = EDIT.lock().unwrap_or_else(|e| e.into_inner());
    let notes = snapshot(ctx)?;
    valid_key(&notes, &input.key, "")?;
    if !input.status.is_empty() {
        valid_status(&input.status)?;
    }
    if !matches!(input.kind.as_str(), "" | "project" | "note") {
        return Err("便签类型无效".into());
    }
    if input.title.trim().is_empty() || input.title.chars().count() > 200 {
        return Err("标题应为 1–200 字符".into());
    }
    if input.path.chars().count() > 1024 || input.next_step.chars().count() > 500 {
        return Err("项目路径或下一步过长".into());
    }
    let order = notes
        .iter()
        .filter(|n| n.deleted_at == 0)
        .map(|n| n.order)
        .fold(0.0, f64::max)
        + 1024.0;
    let id = format!("n_{}", Uuid::new_v4().simple());
    let kind = if input.kind.is_empty() {
        "project"
    } else {
        &input.kind
    };
    let note = json!({
        "id":id, "title":input.title.trim(), "kind":kind, "key":input.key, "path":input.path,
        "content":input.content, "status":input.status, "nextStep":input.next_step, "order":order,
        "todos":todo_values(input.todos,0.0)?,
    });
    commit(ctx, vec![json!({"op":"createNote","note":note})])?;
    Ok(format!(
        "已创建：\n{}",
        resolve(&snapshot(ctx)?, &id)?.render(5)
    ))
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Update {
    #[serde(rename = "ref")]
    reference: String,
    title: Option<String>,
    content: Option<String>,
    append_content: Option<String>,
    kind: Option<String>,
    key: Option<String>,
    path: Option<String>,
    status: Option<String>,
    next_step: Option<String>,
    pinned: Option<bool>,
}

fn fields(value: Value, allowed: &[&str]) -> Map<String, Value> {
    allowed
        .iter()
        .filter_map(|&key| {
            value
                .get(key)
                .filter(|v| !v.is_null())
                .map(|v| (key.to_owned(), v.clone()))
        })
        .collect()
}

fn touch(id: &str, mut patch: Map<String, Value>) -> Value {
    patch.insert("updatedAt".into(), now_ms().into());
    json!({"op":"patchNote","noteId":id,"patch":patch})
}

pub(super) fn update(ctx: &Context, mut input: Update) -> ToolResult {
    input.key = input.key.map(|key| key.trim().to_owned());
    input.path = input.path.map(|path| path.trim().to_owned());
    let _guard = EDIT.lock().unwrap_or_else(|e| e.into_inner());
    let notes = snapshot(ctx)?;
    let note = resolve(&notes, &input.reference)?;
    if let Some(status) = &input.status {
        valid_status(status)?;
    }
    if let Some(key) = &input.key {
        valid_key(&notes, key, &note.id)?;
    }
    if input
        .kind
        .as_deref()
        .is_some_and(|s| !matches!(s, "project" | "note"))
    {
        return Err("便签类型无效".into());
    }
    if input
        .title
        .as_ref()
        .is_some_and(|t| t.chars().count() > 200)
        || input
            .path
            .as_ref()
            .is_some_and(|p| p.chars().count() > 1024)
        || input
            .next_step
            .as_ref()
            .is_some_and(|s| s.chars().count() > 500)
    {
        return Err("标题、路径或下一步过长".into());
    }
    let mut patch = fields(
        json!(input),
        &[
            "title", "content", "kind", "key", "path", "status", "nextStep", "pinned",
        ],
    );
    if let Some(append) = input.append_content.filter(|s| !s.is_empty()) {
        let mut text = input.content.unwrap_or_else(|| note.content.clone());
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&append);
        if text.chars().count() > 1 << 20 {
            return Err("追加后正文过长".into());
        }
        patch.insert("content".into(), text.into());
    }
    if patch.is_empty() {
        return Err("没有要修改的字段".into());
    }
    commit(ctx, vec![touch(&note.id, patch)])?;
    Ok(resolve(&snapshot(ctx)?, &note.id)?.render(5))
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Log {
    #[serde(rename = "ref")]
    reference: String,
    text: String,
    status: Option<String>,
    next_step: Option<String>,
}

pub(super) fn log(ctx: &Context, input: Log) -> ToolResult {
    let _guard = EDIT.lock().unwrap_or_else(|e| e.into_inner());
    let notes = snapshot(ctx)?;
    let note = resolve(&notes, &input.reference)?;
    let text = input.text.trim();
    if text.is_empty() || text.chars().count() > 2000 {
        return Err("进度日志应为 1–2000 字符".into());
    }
    let mut patch = Map::new();
    if let Some(s) = input.status {
        valid_status(&s)?;
        patch.insert("status".into(), s.into());
    }
    if let Some(next) = input.next_step {
        if next.chars().count() > 500 {
            return Err("下一步最多 500 字符".into());
        }
        patch.insert("nextStep".into(), next.into());
    }
    let log = json!({"id":format!("l_{}",Uuid::new_v4().simple()),"text":text,"by":"ai"});
    commit(
        ctx,
        vec![
            json!({"op":"addLog","noteId":note.id,"log":log}),
            touch(&note.id, patch),
        ],
    )?;
    Ok(format!("已记录到「{}」：{text}", note.title))
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct AddTodos {
    #[serde(rename = "ref")]
    reference: String,
    items: Vec<String>,
}

pub(super) fn add_todos(ctx: &Context, input: AddTodos) -> ToolResult {
    let _guard = EDIT.lock().unwrap_or_else(|e| e.into_inner());
    let notes = snapshot(ctx)?;
    let note = resolve(&notes, &input.reference)?;
    let order = note.todos.iter().map(|t| t.order).fold(0.0, f64::max);
    let todos = todo_values(input.items, order)?;
    if todos.is_empty() {
        return Err("items 不能为空".into());
    }
    let mut ops: Vec<_> = todos
        .into_iter()
        .map(|todo| json!({"op":"addTodo","noteId":note.id,"todo":todo}))
        .collect();
    ops.push(touch(&note.id, Map::new()));
    commit(ctx, ops)?;
    Ok(resolve(&snapshot(ctx)?, &note.id)?.render(1))
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct UpdateTodo {
    #[serde(rename = "ref")]
    reference: String,
    #[serde(default)]
    todo_id: String,
    #[serde(default, rename = "match")]
    query: String,
    text: Option<String>,
    done: Option<bool>,
    pinned: Option<bool>,
    archived: Option<bool>,
}

pub(super) fn update_todo(ctx: &Context, input: UpdateTodo) -> ToolResult {
    let _guard = EDIT.lock().unwrap_or_else(|e| e.into_inner());
    let notes = snapshot(ctx)?;
    let note = resolve(&notes, &input.reference)?;
    let q = input.query.trim().to_lowercase();
    let mut found = note.todos.iter().filter(|t| {
        if !input.todo_id.is_empty() {
            t.id == input.todo_id
        } else {
            !q.is_empty() && !t.archived && t.text.to_lowercase().contains(&q)
        }
    });
    let target = found.next().ok_or("没有找到待办，可用 note_get 查看 id")?;
    if found.next().is_some() {
        return Err("匹配多条待办，请用 todoId".into());
    }
    if input
        .text
        .as_ref()
        .is_some_and(|t| t.trim().is_empty() || t.chars().count() > 500)
    {
        return Err("待办应为 1–500 字符".into());
    }
    let patch = fields(json!(input), &["text", "done", "pinned", "archived"]);
    if patch.is_empty() {
        return Err("没有要修改的字段".into());
    }
    commit(
        ctx,
        vec![
            json!({"op":"patchTodo","noteId":note.id,"id":target.id,"patch":patch}),
            touch(&note.id, Map::new()),
        ],
    )?;
    let updated = snapshot(ctx)?;
    let note = resolve(&updated, &note.id)?;
    let todo = note
        .todos
        .iter()
        .find(|t| t.id == target.id)
        .ok_or("待办已不存在")?;
    Ok(format!(
        "「{}」{}{} [{}]，待办进度 {}",
        todo.text,
        if todo.done { "已完成" } else { "未完成" },
        if todo.archived { "·已归档" } else { "" },
        todo.id,
        note.progress()
    ))
}
