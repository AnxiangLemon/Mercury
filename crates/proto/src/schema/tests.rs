use super::*;
use crate::{decode_text, dispatch};
use tempfile::tempdir;

const USER: &str = r#"
syntax = "proto3";
package demo;
import "demo/common.proto";
import "google/protobuf/timestamp.proto";
message User {
  int64 id = 1;
  string display_name = 2;
  sint32 delta = 3;
  Tag tag = 4;
  google.protobuf.Timestamp at = 5;
  message Child { int32 n = 1; }
  map<string, Child> extras = 6;
}
service Users {
  rpc Get(User) returns (stream User);
  rpc Add(stream User) returns (Tag);
}
"#;
const COMMON: &str = r#"syntax="proto3"; package demo; message Tag { string label = 1; }"#;

fn source(name: &str, content: &str) -> Source {
    Source {
        name: name.into(),
        kind: "proto".into(),
        content: content.into(),
    }
}

fn demo() -> Vec<Source> {
    vec![source("user.proto", USER), source("common.proto", COMMON)]
}

#[test]
fn typed_editor_reports_discarded_nested_and_map_fields_at_original_wire_size() {
    let pool = compile(&demo()).unwrap();
    let bytes = [
        0x22, 3, 0x50, 0x81, 0, // tag: padded unknown varint
        0x32, 7, 0x0a, 1, b'k', 0x12, 2, 0x10, 1, // extras["k"]: unknown child field
        0x50, 1, // top-level unknown field
    ];
    let (_, unknown) = decode_json(&pool, "demo.User", &bytes).unwrap();
    assert_eq!(unknown, 7);
}

#[test]
fn schema_registry_is_atomic_sorted_and_persistent() {
    let dir = tempdir().unwrap();
    let ctx = Context::new(dir.path().to_owned());
    let info = add(&ctx, demo()).unwrap();
    assert_eq!(info["files"], json!(["user.proto", "common.proto"]));
    assert_eq!(
        info["messages"],
        json!(["demo.Tag", "demo.User", "demo.User.Child"])
    );
    assert_eq!(
        info["methods"],
        json!([
            {"path":"/demo.Users/Add","input":"demo.User","output":"demo.Tag","clientStream":true,"serverStream":false},
            {"path":"/demo.Users/Get","input":"demo.User","output":"demo.User","clientStream":false,"serverStream":true}
        ])
    );
    let path = dir.path().join(STORE);
    let saved = fs::read(&path).unwrap();
    assert!(add(&ctx, vec![source("common.proto", "message {")]).is_err());
    assert!(remove(&ctx, "common.proto").is_err());
    assert_eq!(fs::read(&path).unwrap(), saved);
    assert_eq!(Registry::load(path.clone()).unwrap().info(), info);
    assert_eq!(dispatch("GetProtoSchemas", &[], &ctx).unwrap(), info);
    assert_eq!(
        dispatch("RemoveProtoSchema", &[json!("user.proto")], &ctx).unwrap()["messages"],
        json!(["demo.Tag"])
    );
    assert_eq!(remove(&ctx, "").unwrap()["files"], json!([]));
    assert_eq!(fs::read(path).unwrap(), b"[]");
}

#[test]
fn json_fields_are_typed_and_preserve_names_and_64_bit_precision() {
    let pool = compile(&demo()).unwrap();
    let text = r#"{"id":"9007199254740993","displayName":"中","delta":-3,"tag":{"label":"x"},"at":"2025-03-22T00:00:00Z"}"#;
    let mut bytes = encode_json(&pool, ".demo.User", text).unwrap();
    bytes.extend_from_slice(&[0x50, 1]);
    let (out, unknown) = decode_json(&pool, "demo.User", &bytes).unwrap();
    let object: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(unknown, 2);
    let (_, unknown) = decode_json(&pool, "demo.User", &[0x50, 0x81, 0]).unwrap();
    assert_eq!(
        unknown, 3,
        "warn about all discarded bytes, including a padded varint"
    );
    assert_eq!(object["display_name"], "中");
    assert_eq!(object["id"], "9007199254740993");
    assert_eq!(object["delta"], -3);
    assert_eq!(object["tag"]["label"], "x");
    assert_eq!(object["at"], "2025-03-22T00:00:00Z");
    assert_eq!(
        encode_json(&pool, "demo.User", &out).unwrap(),
        bytes[..bytes.len() - 2]
    );
    assert!(encode_json(&pool, "demo.User", r#"{"noSuchField":1}"#).is_err());
    assert!(encode_json(&pool, "demo.User", "{} {}").is_err());
    assert!(decode_json(&pool, "demo.Unknown", &[]).is_err());
    assert!(encode_json(&pool, "demo.Tag", "  ").unwrap().is_empty());
}

#[test]
fn file_descriptor_sets_can_share_dependencies_and_import_well_known_types() {
    let pool = compile(&demo()).unwrap();
    let set = FileDescriptorSet {
        file: ["demo/common.proto", "user.proto"]
            .iter()
            .map(|name| {
                pool.get_file_by_name(name)
                    .unwrap()
                    .file_descriptor_proto()
                    .clone()
            })
            .collect(),
    };
    let dir = tempdir().unwrap();
    let path = dir.path().join("fixture.desc");
    fs::write(&path, set.encode_to_vec()).unwrap();
    let mut sources = read_files([path], None).unwrap();
    let mut second = sources[0].clone();
    second.name = "second.pb".to_owned();
    sources.push(second);
    let reloaded = compile(&sources).unwrap();
    assert!(
        decode_json(&reloaded, "demo.Tag", &[0x0a, 1, b'x'])
            .unwrap()
            .0
            .contains("\"x\"")
    );
    sources[0].content = STANDARD.encode([1, 2, 3]);
    assert!(compile(&sources).is_err());
}

#[test]
fn directory_import_preserves_paths_and_does_not_follow_unselected_imports() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("demo-schemas");
    fs::create_dir_all(root.join("demo")).unwrap();
    assert!(read_directory(&root).is_err());
    fs::write(root.join("demo/common.proto"), COMMON).unwrap();
    fs::write(root.join("user.PROTO"), USER).unwrap();
    fs::write(root.join("skip.desc"), "ignored").unwrap();
    let files = read_directory(&root).unwrap();
    assert_eq!(files.len(), 2);
    assert!(files.iter().any(|s| s.name == "demo/common.proto"));
    assert!(compile(&files).is_ok());
    // The unselected file really exists, but imports must stay in memory.
    fs::write(dir.path().join("outside.proto"), COMMON).unwrap();
    let bad = source(
        "user.proto",
        r#"syntax="proto3"; import "../outside.proto";"#,
    );
    assert!(compile(&[bad]).is_err());
}

#[test]
fn compatible_store_serves_json_editor_and_multiframe_analysis() {
    let dir = tempdir().unwrap();
    let ctx = Context::new(dir.path().to_owned());
    let stored = json!([{"name":"single.proto","kind":"proto","content":COMMON}]);
    fs::write(dir.path().join(STORE), stored.to_string()).unwrap();
    let encoded = dispatch(
        "EncodeProto",
        &[
            json!({"message":"demo.Tag","json":r#"{"label":"a"}"#}),
            json!(true),
        ],
        &ctx,
    )
    .unwrap();
    assert_eq!(encoded, "00000000030a0161");
    let both = "00000000030a016100000000050a01625001";
    let doc = dispatch(
        "DecodeProto",
        &[json!(both), json!("demo.Tag"), json!(1)],
        &ctx,
    )
    .unwrap();
    assert_eq!(doc["frames"], 2);
    assert_eq!(doc["unknown"], 2);
    assert!(doc["json"].as_str().unwrap().contains("\"b\""));
    let result = decode_text(&ctx, &hex::decode(both).unwrap(), "demo.Tag").unwrap();
    assert_eq!(result, "{\n  \"label\": \"a\"\n}\n{\n  \"label\": \"b\"\n}");
}

#[test]
fn malformed_store_is_visible_and_not_overwritten() {
    let dir = tempdir().unwrap();
    let ctx = Context::new(dir.path().to_owned());
    let path = dir.path().join(STORE);
    fs::write(&path, b"[not JSON").unwrap();
    assert!(info(&ctx)["error"].as_str().unwrap().contains(STORE));
    assert!(add(&ctx, demo()).is_err());
    assert_eq!(fs::read(path).unwrap(), b"[not JSON");
}

#[test]
fn nested_maps_have_deterministic_binary_and_json_for_analysis_baselines() {
    let schema = r#"syntax = "proto3";
        message Keys { map<int32, string> nums = 1; }
        message Record { int32 id = 1; map<string, Keys> rows = 2; repeated Keys more = 3; }"#;
    let pool = compile(&[source("maps.proto", schema)]).unwrap();
    let input = r#"{"id":42,"rows":{"b":{"nums":{"12":"a","-1":"b","2":"c"}},"a":{}},
                   "more":[{"nums":{"9":"z","0":"x","1":"y"}},{"nums":{"3":"y","2":"x"}}]}"#;
    let bytes = encode_json(&pool, "Record", input).unwrap();
    let (text, unknown) = decode_json(&pool, "Record", &bytes).unwrap();
    assert_eq!(unknown, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        serde_json::from_str::<Value>(input).unwrap()
    );
    for _ in 0..8 {
        assert_eq!(encode_json(&pool, "Record", input).unwrap(), bytes);
        assert_eq!(decode_json(&pool, "Record", &bytes).unwrap().0, text);
    }
}

#[test]
fn long_import_chains_are_iterative_and_cycles_return_an_error() {
    let mut files = (0..256)
        .map(|i| {
            source(
                &format!("{i}.proto"),
                &format!("import \"{}.proto\";", i + 1),
            )
        })
        .collect::<Vec<_>>();
    files.push(source("256.proto", "message Last {}"));
    assert!(
        compile(&files)
            .unwrap()
            .get_message_by_name("Last")
            .is_some()
    );
    files[256] = source("256.proto", "import \"0.proto\";");
    assert!(compile(&files).unwrap_err().contains("循环"));
}

#[test]
fn typed_blank_document_can_be_created_from_the_command_palette() {
    let dir = tempdir().unwrap();
    let ctx = Context::new(dir.path().to_owned());
    add(&ctx, demo()).unwrap();
    let mut doc = dispatch(
        "DecodeProto",
        &[json!(""), json!("demo.Tag"), json!(0)],
        &ctx,
    )
    .unwrap();
    assert_eq!(doc["frames"], 0);
    assert_eq!(doc["json"], "{}");
    assert_eq!(doc["unknown"], 0);
    doc["json"] = json!(r#"{"label":"hi"}"#);
    assert_eq!(
        dispatch("EncodeProto", &[doc, json!(false)], &ctx).unwrap(),
        "0a026869"
    );
    for (input, name) in [("", "missing.Name"), (" ", "demo.Tag"), ("ff", "demo.Tag")] {
        assert!(dispatch("DecodeProto", &[json!(input), json!(name)], &ctx).is_err());
    }
}

fn descriptor_source(name: &str, pool: &DescriptorPool, files: &[&str]) -> Source {
    let set = FileDescriptorSet {
        file: files
            .iter()
            .map(|path| {
                pool.get_file_by_name(path)
                    .unwrap()
                    .file_descriptor_proto()
                    .clone()
            })
            .collect(),
    };
    Source {
        name: name.into(),
        kind: "descriptor".into(),
        content: STANDARD.encode(set.encode_to_vec()),
    }
}

#[test]
fn equivalent_text_and_descriptor_definitions_can_share_a_registry() {
    let text = source("demo/common.proto", COMMON);
    let set = descriptor_source(
        "complete.pb",
        &compile(&demo()).unwrap(),
        &["demo/common.proto", "user.proto"],
    );
    for sources in [vec![set.clone(), text.clone()], vec![text, set.clone()]] {
        let pool = compile(&sources).unwrap();
        assert!(pool.get_message_by_name("demo.User").is_some());
        assert_eq!(
            encode_json(&pool, "demo.Tag", r#"{"label":"hi"}"#).unwrap(),
            b"\x0a\x02hi"
        );
    }
    let bad = source(
        "demo/common.proto",
        r#"syntax="proto3"; package demo; message Tag { bytes label = 1; }"#,
    );
    assert!(compile(&[bad, set]).is_err());
}

#[test]
fn descriptor_missing_an_unreferenced_dependency_keeps_usable_messages() {
    let a = source("metadata.proto", r#"syntax="proto3"; message Metadata {}"#);
    let b = source(
        "reading.proto",
        r#"syntax="proto3"; import "metadata.proto"; message Reading { uint32 n=1; }"#,
    );
    let pool = compile(&[a, b.clone()]).unwrap();
    let set = descriptor_source("record.pb", &pool, &["reading.proto"]);
    let partial = compile(std::slice::from_ref(&set)).unwrap();
    assert_eq!(
        encode_json(&partial, "Reading", r#"{"n":42}"#).unwrap(),
        [8, 42]
    );
    assert!(
        compile(&[b]).is_err(),
        "source text must declare real inputs"
    );
    assert!(compile(&[set, source("other.proto", r#"import "metadata.proto";"#)]).is_err());
    let user_only = descriptor_source("partial.pb", &compile(&demo()).unwrap(), &["user.proto"]);
    assert!(
        compile(&[user_only]).is_err(),
        "must not guess the wire type of a missing field"
    );
}
