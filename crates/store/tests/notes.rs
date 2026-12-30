use std::{
    fs,
    sync::{Arc, Mutex},
    thread,
};

use mercury_core::Context;
use mercury_store::{apply_notes, dispatch};
use serde_json::{Value, json};

fn setup() -> (tempfile::TempDir, Context) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::new(dir.path().to_owned());
    (dir, ctx)
}

fn snapshot(ctx: &Context) -> Value {
    let raw = dispatch("NotesSnapshot", &[], ctx).unwrap();
    serde_json::from_str(raw.as_str().unwrap()).unwrap()
}

fn apply(ctx: &Context, ops: Value) -> Result<Value, String> {
    dispatch("NotesApply", &[json!(ops.to_string())], ctx)
}

#[test]
fn legacy_documents_migrate_on_first_edit_without_losing_children() {
    for (raw, revision) in [
        (
            r#"[{"id":"n","title":"标题","todos":[{"id":"t","text":"事项"}]}]"#,
            0,
        ),
        (
            r#"{"version":4,"revision":10,"notes":[{"id":"n","title":"标题","todos":[{"id":"t","text":"事项"}],"log":null}]}"#,
            10,
        ),
        (
            r#"{"notes":[{"title":"标题","todos":[{"text":"事项"}]}]}"#,
            0,
        ),
    ] {
        let (_dir, ctx) = setup();
        let path = ctx.data_dir.join("notes.json");
        fs::write(&path, raw).unwrap();
        let doc = snapshot(&ctx);
        assert_eq!(doc["version"], 5);
        assert_eq!(doc["revision"], revision);
        let item = &doc["notes"][0];
        assert_eq!(item["kind"], "note");
        assert_eq!(item["status"], "");
        assert_eq!(item["log"], json!([]));
        assert_eq!(item["todos"][0]["text"], "事项");
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        let id = &item["id"];
        let todo_id = &item["todos"][0]["id"];
        let rev = apply(&ctx,json!([
            {"op":"patchNote","noteId":id,"patch":{"kind":"project","content":"正文","id":"other","todos":[],"createdAt":1}},
            {"op":"patchTodo","noteId":id,"id":todo_id,"patch":{"done":true}}
        ])).unwrap();
        assert_eq!(rev, revision + 1);
        let doc = snapshot(&Context::new(ctx.data_dir.clone()));
        let updated = &doc["notes"][0];
        assert_eq!(updated["id"], *id);
        assert_eq!(updated["title"], "标题");
        assert_eq!(updated["content"], "正文");
        assert_eq!(updated["status"], "active");
        assert_eq!(updated["createdAt"], item["createdAt"]);
        assert_eq!(updated["todos"][0]["id"], *todo_id);
        assert_eq!(updated["todos"][0]["done"], true);
        assert_eq!(
            doc,
            serde_json::from_str::<Value>(&fs::read_to_string(&path).unwrap()).unwrap()
        );
    }
}

#[test]
fn complete_note_project_todo_and_log_lifecycle() {
    let (_dir, ctx) = setup();
    assert_eq!(snapshot(&ctx), json!({"version":5,"revision":0,"notes":[]}));
    assert_eq!(apply(&ctx, json!([])).unwrap(), 0);
    assert!(!ctx.data_dir.join("notes.json").exists());
    assert_eq!(apply(&ctx,json!([
        {"op":"createNote","note":{"id":"n","kind":"project","title":"示例","pinned":true,"status":"other","path":"  folder  ","key":"  demo   ","nextStep":"第一步"}},
        {"op":"addTodo","noteId":"n","todo":{"id":"t","text":"测试","pinned":true}},
        {"op":"addTodo","noteId":"n","todo":{"id":"t","text":"重复"}},
        {"op":"addLog","noteId":"n","log":{"id":"l","text":"保存","by":"ai"}},
        {"op":"addLog","noteId":"n","log":{"id":"l","text":"重复"}},
    ])).unwrap(),1);
    let doc = snapshot(&ctx);
    let note = &doc["notes"][0];
    assert_eq!(note["key"], "demo");
    assert_eq!(note["path"], "folder");
    assert_eq!(note["status"], "active");
    assert_eq!(note["pinned"], true);
    assert_eq!(note["todos"].as_array().unwrap().len(), 1);
    assert_eq!(note["log"].as_array().unwrap().len(), 1);
    assert!(note["log"][0]["at"].as_i64().unwrap() > 0);
    assert_eq!(note["todos"][0]["text"], "测试");
    assert_eq!(note["log"][0]["text"], "保存");
    let at = note["todos"][0]["createdAt"].clone();
    apply(
        &ctx,
        json!([
            {"op":"patchTodo","noteId":"n","id":"t","patch":{"done":true,"createdAt":1,"id":"bad"}},
            {"op":"patchNote","noteId":"n","patch":{"deletedAt":100,"status":"paused","log":[]}},
            {"op":"patchLog","noteId":"n","id":"l","patch":{"text":"完成","id":"bad"}}
        ]),
    )
    .unwrap();
    let doc = snapshot(&ctx);
    let note = &doc["notes"][0];
    assert_eq!(note["pinned"], false);
    assert_eq!(note["status"], "paused");
    assert_eq!(note["todos"][0]["id"], "t");
    assert_eq!(note["todos"][0]["pinned"], false);
    assert_eq!(note["todos"][0]["createdAt"], at);
    assert!(note["todos"][0]["doneAt"].as_i64().unwrap() > 0);
    assert_eq!(note["log"][0]["id"], "l");
    assert_eq!(note["log"][0]["by"], "ai");
    assert_eq!(note["log"][0]["text"], "完成");
    apply(&ctx,json!([
        {"op":"patchTodo","noteId":"n","id":"t","patch":{"done":false,"archived":true,"pinned":true}},
        {"op":"patchNote","noteId":"n","patch":{"deletedAt":0}}
    ])).unwrap();
    let doc = snapshot(&ctx);
    let todo = &doc["notes"][0]["todos"][0];
    assert_eq!(todo["pinned"], false);
    assert!(todo["archivedAt"].as_i64().unwrap() > 0);
    apply(
        &ctx,
        json!([
            {"op":"removeTodo","noteId":"n","id":"t"},
            {"op":"removeLog","noteId":"n","id":"l"},
        ]),
    )
    .unwrap();
    let doc = snapshot(&ctx);
    assert_eq!(doc["notes"][0]["todos"], json!([]));
    assert_eq!(doc["notes"][0]["log"], json!([]));
    apply(
        &ctx,
        json!([
            {"op":"purgeNote","noteId":"n"},
            {"op":"patchNote","noteId":"n","patch":{"title":"gone"}},
            {"op":"removeTodo","noteId":"n","id":"gone"},
        ]),
    )
    .unwrap();
    assert_eq!(snapshot(&ctx), json!({"version":5,"revision":5,"notes":[]}));
}

#[test]
fn only_successful_batches_emit_change_events_and_failed_ops_are_atomic() {
    let (_dir, ctx) = setup();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let observer = ctx.clone();
    let ctx = ctx.with_emitter(move |name, payload| {
        assert_eq!(name, "notes:changed");
        assert_eq!(snapshot(&observer)["revision"], payload["revision"]);
        sink.lock().unwrap().push(payload);
    });
    apply(
        &ctx,
        json!([{"op":"createNote","note":{"id":"n","title":"before"}}]),
    )
    .unwrap();
    let path = ctx.data_dir.join("notes.json");
    let before = fs::read(&path).unwrap();
    for bad in [
        json!({"op":"unknown","noteId":"missing"}),
        json!({"op":"patchNote","noteId":"n","patch":{"pinned":"yes"}}),
        json!({"op":"patchNote","noteId":"n"}),
        json!({"op":"addTodo","noteId":"n","todo":{"text":"x"}}),
        json!({"op":"createNote","note":{"id":"n"}}),
    ] {
        let result = apply(
            &ctx,
            json!([{"op":"patchNote","noteId":"n","patch":{"title":"after"}},bad]),
        );
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    assert_eq!(apply(&ctx, json!([])).unwrap(), 1);
    assert_eq!(
        apply_notes(
            &ctx,
            r#"[{"op":"patchNote","noteId":"n","patch":{"nextStep":"second"}}]"#,
            "mcp"
        )
        .unwrap(),
        2
    );
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            json!({"source":"ui","revision":1}),
            json!({"source":"mcp","revision":2})
        ]
    );
    assert_eq!(snapshot(&ctx)["notes"][0]["title"], "before");
}

#[test]
fn concurrent_different_fields_and_log_appends_merge() {
    let (_dir, ctx) = setup();
    apply(
        &ctx,
        json!([{"op":"createNote","note":{"id":"p","kind":"project","title":"项目"}}]),
    )
    .unwrap();
    thread::scope(|s| {
        for field in ["content", "nextStep", "path", "key"] {
            let ctx = ctx.clone();
            s.spawn(move || {
                let ops = json!([
                    {"op":"patchNote","noteId":"p","patch":{(field):field}},
                    {"op":"addLog","noteId":"p","log":{"id":field,"text":field}}
                ]);
                apply(&ctx, ops).unwrap();
            });
        }
    });
    let doc = snapshot(&ctx);
    assert_eq!(doc["revision"], 5);
    let n = &doc["notes"][0];
    for field in ["content", "nextStep", "path", "key"] {
        assert_eq!(n[field], field);
    }
    assert_eq!(n["log"].as_array().unwrap().len(), 4);
}

#[test]
fn no_silent_clipping_on_create_patch_or_unrelated_save() {
    let (_dir, ctx) = setup();
    let content = "a".repeat(1 << 20) + "尾";
    let title = "🛠".repeat(201);
    let next = "字".repeat(601);
    let expected = json!({
        "id":"long","kind":"project","content":content,"title":title,"nextStep":next,
        "key":"k".repeat(201),"path":"路".repeat(1025),"labels":["legacy"],
        "todos":[{"id":"t","text":"项".repeat(501),"custom":99}],
        "log":[{"id":"l","text":"志".repeat(2001),"custom":99}],
    });
    let verify = |note: &Value| {
        for key in ["content", "title", "key", "path", "nextStep", "labels"] {
            assert!(
                note[key] == expected[key],
                "{key} must round-trip without truncation"
            );
        }
        for kind in ["todos", "log"] {
            assert_eq!(note[kind][0]["custom"], 99);
            assert!(
                note[kind][0]["text"] == expected[kind][0]["text"],
                "{kind} lost data"
            );
        }
    };
    apply(&ctx, json!([{"op":"createNote","note":expected}])).unwrap();
    verify(&snapshot(&ctx)["notes"][0]);
    let larger = content.clone() + "新增";
    apply(
        &ctx,
        json!([{"op":"patchNote","noteId":"long","patch":{"content":larger}}]),
    )
    .unwrap();
    assert!(snapshot(&ctx)["notes"][0]["content"] == larger);

    let file = ctx.data_dir.join("notes.json");
    fs::write(
        &file,
        json!({"version":4,"notes":[expected,{"id":"other"}]}).to_string(),
    )
    .unwrap();
    verify(&snapshot(&ctx)["notes"][0]);
    apply(
        &ctx,
        json!([{"op":"patchNote","noteId":"other","patch":{"title":"改另一张"}}]),
    )
    .unwrap();
    let disk: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    verify(&disk["notes"][0]);
    assert_eq!(disk["notes"][1]["title"], "改另一张");
}

#[test]
fn legacy_nullable_fields_and_missing_ids_remain_editable() {
    let (_dir, ctx) = setup();
    let path = ctx.data_dir.join("notes.json");
    let raw = "\u{feff}[{\"title\":null,\"content\":\"旧正文\",\"path\":null,\"todos\":[{\"text\":\"事项\",\"doneAt\":null}]}]";
    fs::write(&path, raw).unwrap();
    let doc = snapshot(&ctx);
    assert_eq!(doc["notes"][0]["content"], "旧正文");
    assert_eq!(fs::read_to_string(&path).unwrap(), raw);
    apply(
        &ctx,
        json!([{"op":"patchNote","noteId":doc["notes"][0]["id"],"patch":{"title":"新标题"}}]),
    )
    .unwrap();
    let after = snapshot(&ctx);
    assert_eq!(after["notes"][0]["title"], "新标题");
    assert_eq!(after["notes"][0]["todos"][0]["text"], "事项");
}

#[test]
fn refuses_bad_or_future_documents() {
    let (_dir, ctx) = setup();
    let path = ctx.data_dir.join("notes.json");
    for bad in [
        r#"{"notes":"#,
        r#"{"version":6,"notes":[]}"#,
        r#"{"other":"not a note store"}"#,
        r#"{"notes":[{"id":"same"},{"id":"same"}]}"#,
        r#"{"notes":[{"id":"n","todos":[{"id":"same"},{"id":"same"}]}]}"#,
        r#"{"notes":[{"id":"n","log":[{"id":"same"},{"id":"same"}]}]}"#,
    ] {
        fs::write(&path, bad).unwrap();
        assert!(dispatch("NotesSnapshot", &[], &ctx).is_err());
        assert!(apply(&ctx, json!([{"op":"createNote","note":{"id":"x"}}])).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
    }
}
