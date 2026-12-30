use std::{fs, thread};

use mercury_core::Context;
use mercury_store::{METHODS, dispatch, set_codec_ops};
use serde_json::{Value, json};

fn setup() -> (tempfile::TempDir, Context) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::new(dir.path().join("data"));
    (dir, ctx)
}

fn existing_workspace() -> (tempfile::TempDir, Context) {
    let (dir, ctx) = setup();
    fs::create_dir_all(&ctx.data_dir).unwrap();
    (dir, ctx)
}

#[test]
fn command_arguments_are_checked() {
    let (_dir, ctx) = setup();
    let names: std::collections::HashSet<_> = METHODS.iter().collect();
    assert_eq!(names.len(), METHODS.len());
    assert!(dispatch("LoadUnknown", &[], &ctx).is_err());
    for method in METHODS {
        if method.starts_with("Load") || method.starts_with("Get") || *method == "NotesSnapshot" {
            assert!(dispatch(method, &[], &ctx).is_ok(), "{method}");
        } else {
            assert!(dispatch(method, &[], &ctx).is_err(), "{method}");
            assert!(dispatch(method, &[Value::Null], &ctx).is_err(), "{method}");
        }
    }
}

#[test]
fn ui_documents_roundtrip_verbatim_and_malformed_files_are_preserved() {
    let (_dir, ctx) = setup();
    for (kind, file, payload) in [
        (
            "Preferences",
            "preferences.json",
            r#"{ "version": 1, "theme":{"colorMode":"dark"} }"#,
        ),
        (
            "RequestCollection",
            "request-collection.json",
            r#"{"version":2,"activeId":"r","projects":[{"tree":[{"id":"r","body":"<foo>中文"}]}]}"#,
        ),
        (
            "DiffSessions",
            "diff_sessions.json",
            r#"{"version":1,"activeId":"2","slots":[{"id":"2","label":"文本","text1":"ab\n","text2":"c"}]}"#,
        ),
        (
            "PbTrees",
            "pb_trees.json",
            r#"{"version":1,"activeId":"3","slots":[{"id":"3","nodes":[{"label":"x","children":[]}]}]}"#,
        ),
    ] {
        let load = || dispatch(&format!("Load{kind}"), &[], &ctx);
        let save = |text: &str| dispatch(&format!("Save{kind}"), &[json!(text)], &ctx);
        let path = ctx.data_dir.join(file);
        assert_eq!(load().unwrap(), "");
        assert_eq!(save(payload).unwrap(), Value::Null);
        assert_eq!(load().unwrap(), payload);
        assert_eq!(fs::read_to_string(&path).unwrap(), payload);
        for invalid in [r#"{"version":"#, "[[]]", "null", r#"{"x":true false}"#] {
            assert!(save(invalid).is_err(), "{kind} accepted {invalid}");
            assert_eq!(load().unwrap(), payload);
        }
        fs::write(&path, "bad").unwrap();
        assert!(load().is_err());
        assert!(save(payload).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "bad");
    }
}

#[test]
fn workspace_prevents_loss_from_future_versions_and_unusable_tab_ids() {
    let (_dir, ctx) = existing_workspace();
    for (kind, name, malformed, fallback) in [
        (
            "Preferences",
            "preferences.json",
            r#"{"version":2,"theme":{}}"#,
            r#"{"version":1}"#,
        ),
        (
            "RequestCollection",
            "request-collection.json",
            r#"{"version":3,"projects":[]}"#,
            r#"{"version":2,"projects":[]}"#,
        ),
        (
            "DiffSessions",
            "diff_sessions.json",
            r#"{"version":1,"slots":[{"id":1},{"id":"1"}]}"#,
            r#"{"slots":[]}"#,
        ),
        (
            "DiffSessions",
            "diff_sessions.json",
            r#"{"slots":[{"text1":"旧文档"}]}"#,
            r#"{"slots":[]}"#,
        ),
        (
            "PbTrees",
            "pb_trees.json",
            r#"{"slots":[{"id":"3","nodes":"not an array"}]}"#,
            r#"{"slots":[]}"#,
        ),
        (
            "PbTrees",
            "pb_trees.json",
            r#"{"slots":[{"id":"3","nodes":[]}]}"#,
            r#"{"slots":[]}"#,
        ),
    ] {
        let file = ctx.data_dir.join(name);
        fs::write(&file, malformed).unwrap();
        assert!(
            dispatch(&format!("Load{kind}"), &[], &ctx).is_err(),
            "{malformed}"
        );
        assert!(
            dispatch(&format!("Save{kind}"), &[json!(fallback)], &ctx).is_err(),
            "{malformed}"
        );
        assert_eq!(fs::read_to_string(file).unwrap(), malformed);
    }
}

#[test]
fn old_preference_sections_survive_new_ui_saves_without_rounding() {
    let (_dir, ctx) = existing_workspace();
    let path = ctx.data_dir.join("preferences.json");
    let extra = r#"{"scale":1.0000000000000000001,"timestamp":18446744073709551616012}"#;
    let doc = format!(r#"{{"version":1,"legacyPanel":{extra},"theme":{{"old":true}}}}"#);
    fs::write(&path, format!("\u{feff}{doc}")).unwrap();
    assert_eq!(dispatch("LoadPreferences", &[], &ctx).unwrap(), doc);
    dispatch(
        "SavePreferences",
        &[json!(r#"{"version":1,"theme":{"colorMode":"light"}}"#)],
        &ctx,
    )
    .unwrap();
    let saved = fs::read_to_string(path).unwrap();
    assert!(saved.contains(extra), "{saved}");
    assert!(saved.contains("light") && !saved.contains("\"old\""));
}

#[test]
fn windows_json_bom_and_legacy_group_names_are_not_corruption() {
    let (_dir, ctx) = existing_workspace();
    let path = ctx.data_dir.join("apps.json");
    let old = "\u{feff}[{\"GroupName\":\"工具箱\",\"Buttons\":[{\"Label\":\"目录\",\"Path\":null,\"IsLink\":null,\"tag\":\"旧版\"}]}]";
    fs::write(&path, old).unwrap();
    let get = || dispatch("GetAppConfig", &[], &ctx).unwrap();
    assert_eq!(get()[0]["groupName"], "工具箱");
    assert_eq!(fs::read_to_string(&path).unwrap(), old);
    assert!(!path.with_extension("json.bak").exists());
    dispatch(
        "UpdateConfig",
        &[json!("工具箱"), json!(r"D:\Examples\目录\")],
        &ctx,
    )
    .unwrap();
    assert_eq!(get()[0]["buttons"][0]["tag"], "旧版");
    assert_eq!(get()[0]["buttons"][0]["path"], r"D:\Examples\目录\");
    fs::write(
        ctx.data_dir.join("data_tabs.json"),
        "\u{feff}{\"1\":null,\"2\":\"旧分组\"}",
    )
    .unwrap();
    assert_eq!(
        dispatch("GetDataTabLabels", &[], &ctx).unwrap()["2"],
        "旧分组"
    );
    fs::write(ctx.data_dir.join("InputData_1"), "\u{feff}原文").unwrap();
    assert_eq!(
        dispatch("ReadText", &[json!("InputData_1")], &ctx).unwrap(),
        "\u{feff}原文"
    );
}

#[test]
fn schemes_accept_legacy_null_params_but_not_positional_arrays() {
    let (_dir, ctx) = existing_workspace();
    let path = ctx.data_dir.join("analysis_schemes.json");
    let mut valid = json!({"version":1,"schemes":[scheme()]});
    valid["schemes"][0]["steps"][0]["params"] = Value::Null;
    valid["schemes"][0]["updatedAt"] = Value::Null;
    valid["schemes"][0]["notes"] = Value::Null;
    fs::write(&path, format!("\u{feff}{valid}")).unwrap();
    assert_eq!(
        dispatch("LoadAnalysisSchemes", &[], &ctx).unwrap(),
        valid.to_string()
    );
    let mut invalid = valid.clone();
    invalid["schemes"][0]["steps"][0] = json!(["base64_encode", {}]);
    assert!(dispatch("SaveAnalysisSchemes", &[json!(invalid.to_string())], &ctx).is_err());
    assert_eq!(
        dispatch("LoadAnalysisSchemes", &[], &ctx).unwrap(),
        valid.to_string()
    );
}

#[test]
fn tabs_use_fixed_paths_and_unique_trimmed_labels() {
    let (_dir, ctx) = setup();
    let labels = || dispatch("GetDataTabLabels", &[], &ctx).unwrap();
    let initial = labels();
    assert_eq!(initial.as_object().unwrap().len(), 20);
    assert_eq!(initial["1"], "壹");
    assert_eq!(initial["20"], "Ten");
    let rename =
        |key: &str, name: &str| dispatch("RenameDataTab", &[json!(key), json!(name)], &ctx);
    rename("1", "  测试  ").unwrap();
    assert_eq!(labels()["1"], "测试");
    for (key, name) in [("2", "测试"), ("1", "  "), ("21", "未定义"), ("1", "Ten")] {
        assert!(rename(key, name).is_err());
    }
    assert_eq!(labels()["1"], "测试");
    let read = |name: &str| dispatch("ReadText", &[json!(name)], &ctx);
    let save = |name: &str, s: &str| dispatch("SaveText", &[json!(name), json!(s)], &ctx);
    assert_eq!(read("data/InputData_1").unwrap(), "");
    assert!(ctx.data_dir.join("InputData_1").is_file());
    save(r"data\InputData_1", "0011\n22\t中文").unwrap();
    assert_eq!(read("InputData_1").unwrap(), "0011\n22\t中文");
    assert_eq!(read("data/InputData_20").unwrap(), "");
    for invalid in [
        "data/notes.json",
        "InputData_0",
        "InputData_21",
        "InputData_01",
        "InputData_1:alt",
        "InputData_+2",
        "../InputData_1",
        r"C:\data\InputData_1",
        r"data\..\InputData_2",
    ] {
        assert!(read(invalid).is_err(), "{invalid}");
        assert!(save(invalid, "changed").is_err(), "{invalid}");
    }
    assert_eq!(read("InputData_1").unwrap(), "0011\n22\t中文");
}

#[test]
fn toolbox_edits_and_legacy_button_metadata_survive() {
    let (_dir, ctx) = setup();
    let get = || dispatch("GetAppConfig", &[], &ctx).unwrap();
    assert_eq!(get(), json!([{"groupName":"默认配置","buttons":[]}]));
    fs::write(ctx.data_dir.join("apps.json"),r#"[{"groupName":"默认配置","buttons":[{"label":"文档","path":"old","tag":"dev","tagType":"info"}]}]"#).unwrap();
    dispatch(
        "AddOrUpdateConfig",
        &[
            json!("默认配置"),
            json!("文档"),
            json!("https://example.invalid/"),
            json!(true),
        ],
        &ctx,
    )
    .unwrap();
    dispatch(
        "UpdateConfig",
        &[json!("工具"), json!(r"D:\Examples\编译器.preview.exe")],
        &ctx,
    )
    .unwrap();
    let apps = get();
    assert_eq!(apps[0]["buttons"].as_array().unwrap().len(), 1);
    assert_eq!(apps[0]["buttons"][0]["tag"], "dev");
    assert_eq!(apps[0]["buttons"][0]["tagType"], "info");
    assert_eq!(apps[0]["buttons"][0]["isLink"], true);
    assert_eq!(apps[1]["buttons"][0]["label"], "编译器.preview");
    assert!(dispatch("RenameCategory", &[json!("工具"), json!("默认配置")], &ctx).is_err());
    assert_eq!(get(), apps);
    dispatch("RenameCategory", &[json!("工具"), json!("工具二")], &ctx).unwrap();
    dispatch(
        "DeleteConfig",
        &[json!("工具二"), json!("编译器.preview")],
        &ctx,
    )
    .unwrap();
    assert_eq!(get()[1], json!({"groupName":"工具二","buttons":[]}));
    assert!(
        dispatch(
            "DeleteConfig",
            &[json!("工具二"), json!("编译器.preview")],
            &ctx
        )
        .is_err()
    );
}

#[test]
fn toolbox_repair_needs_a_successful_backup() {
    let (_dir, ctx) = setup();
    let path = ctx.data_dir.join("apps.json");
    let backup = path.with_extension("json.bak");
    let broken = br#"[{"groupName":"unfinished""#;
    fs::create_dir_all(&backup).unwrap();
    fs::write(&path, broken).unwrap();
    assert!(dispatch("GetAppConfig", &[], &ctx).is_err());
    assert_eq!(fs::read(&path).unwrap(), broken);
    fs::remove_dir(&backup).unwrap();
    let restored = dispatch("GetAppConfig", &[], &ctx).unwrap();
    assert_eq!(restored[0]["groupName"], "默认配置");
    assert_eq!(fs::read(&backup).unwrap(), broken);
    assert_ne!(fs::read(&path).unwrap(), broken);
    fs::write(&path, b"second bad file").unwrap();
    dispatch("GetAppConfig", &[], &ctx).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), broken);
    assert_eq!(
        fs::read(path.with_extension("json.bak.1")).unwrap(),
        b"second bad file"
    );
}

#[test]
fn concurrent_tool_edits_do_not_overwrite_other_buttons() {
    let (_dir, ctx) = setup();
    thread::scope(|s| {
        for i in 0..12 {
            let ctx = ctx.clone();
            s.spawn(move || {
                dispatch(
                    "UpdateConfig",
                    &[json!("默认配置"), json!(format!("demo{i}.exe"))],
                    &ctx,
                )
                .unwrap();
            });
        }
    });
    let apps = dispatch("GetAppConfig", &[], &ctx).unwrap();
    assert_eq!(apps[0]["buttons"].as_array().unwrap().len(), 12);
}

fn scheme() -> Value {
    json!({
        "id":"s1", "name":"中文方案", "inputKind":"text",
        "steps":[{"op":"base64_decode","params":{"alphabet":"url"}},{"op":"utf8_decode"}],
        "notes":"", "updatedAt":123,
        "baseline":{"kind":"text","text":"中文","size":6,"createdAt":123,"signature":"{\"inputKind\":\"text\"}"}
    })
}

#[test]
fn schemes_validate_the_saved_bytes_and_preserve_unreadable_originals() {
    let (_dir, ctx) = setup();
    let load = || dispatch("LoadAnalysisSchemes", &[], &ctx);
    let save = |doc: Value| dispatch("SaveAnalysisSchemes", &[json!(doc.to_string())], &ctx);
    assert_eq!(load().unwrap(), r#"{"version":1,"schemes":[]}"#);
    let valid = json!({"version":1,"schemes":[scheme()]});
    save(valid.clone()).unwrap();
    assert_eq!(load().unwrap(), valid.to_string());
    let path = ctx.data_dir.join("analysis_schemes.json");
    for (pointer, replacement) in [
        ("/version", json!(2)),
        ("/schemes", json!([scheme(), scheme()])),
        ("/schemes/0/name", json!(" ")),
        ("/schemes/0/updatedAt", json!(-1)),
        ("/schemes/0/inputKind", json!("base64")),
        ("/schemes/0/steps", json!([])),
        ("/schemes/0/steps", json!([{"op":"unknown"}])),
        ("/schemes/0/steps", json!([{"op":"protobuf_encode"}])),
        (
            "/schemes/0/steps",
            json!([{"op":"extension","params":{"extension":"x"}}]),
        ),
        ("/schemes/0/steps/0/params/alphabet", json!("invalid")),
        ("/schemes/0/baseline/size", json!(2)),
        ("/schemes/0/baseline/kind", json!("hex")),
        (
            "/schemes/0/baseline",
            json!({"kind":"bytes","text":"gg","size":1}),
        ),
    ] {
        let mut invalid = valid.clone();
        *invalid.pointer_mut(pointer).unwrap() = replacement;
        assert!(save(invalid).is_err(), "{pointer}");
        assert_eq!(load().unwrap(), valid.to_string());
    }
    let mut hex = valid.clone();
    hex["schemes"][0]["baseline"] = json!({"kind":"bytes","text":"00ff","size":2});
    save(hex.clone()).unwrap();
    assert_eq!(load().unwrap(), hex.to_string());
    fs::write(&path, "{\"version\":").unwrap();
    assert!(load().is_err());
    assert!(save(valid).unwrap_err().contains("已保留原文件"));
    assert_eq!(fs::read_to_string(path).unwrap(), "{\"version\":");
}

#[test]
fn schemes_can_use_the_app_codec_catalog() {
    let (_dir, ctx) = setup();
    set_codec_ops(vec![
        json!({"id":"example","params":[{"key":"a","type":"select","options":["b","c"],"required":true}]}),
    ]);
    let save = |params: Value| {
        let mut s = scheme();
        s["steps"] = json!([{"op":"example","params":params}]);
        let doc = json!({"version":1, "schemes":[s]});
        dispatch("SaveAnalysisSchemes", &[json!(doc.to_string())], &ctx)
    };
    save(json!({"a":"b"})).unwrap();
    for invalid in [
        json!({}),
        json!({"a":"bad"}),
        json!({"a":"c","unknown":"x"}),
    ] {
        assert!(save(invalid).is_err());
    }
}
