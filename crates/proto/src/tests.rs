use super::*;
use prost::encoding::{WireType, encode_key, encode_varint};
use std::collections::HashSet;

fn call(method: &str, args: &[Value]) -> Result<Value, String> {
    let dir = tempfile::tempdir().unwrap();
    dispatch(method, args, &Context::new(dir.path().to_owned()))
}

fn with_bytes(tag: u32, payload: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    encode_key(tag, WireType::LengthDelimited, &mut data);
    encode_varint(payload.len() as u64, &mut data);
    data.extend_from_slice(payload);
    data
}

#[test]
fn fields_round_trip_convert_and_nested_edit() {
    let input = "089601120568656c6c6f1a040803100125000080bf29000000000000f03f32020080380540ffffffffffffffffff01";
    let mut doc = call("DecodeProto", &[json!(input), json!(""), json!(0)]).unwrap();
    assert_eq!(doc["fields"][0]["value"], "150");
    assert_eq!(doc["fields"][2]["type"], "message");
    assert_eq!(doc["fields"][5]["type"], "bytes");
    assert_eq!(doc["fields"][7]["value"], "-1");
    assert_eq!(
        call("EncodeProto", &[doc.clone(), json!(false)]).unwrap(),
        input
    );
    for (index, kind, value) in [
        (6, "sint", "-3"),
        (3, "float", "-1"),
        (4, "double", "1"),
        (2, "bytes", "08031001"),
    ] {
        let initial = &doc["fields"][index];
        let converted = call(
            "ConvertProtoField",
            &[json!(initial.to_string()), json!(kind)],
        )
        .unwrap();
        assert_eq!(converted["value"], value);
        assert_eq!(converted["number"], initial["number"]);
        let original = call(
            "ConvertProtoField",
            &[json!(converted.to_string()), initial["type"].clone()],
        )
        .unwrap();
        assert_eq!(original, *initial);
    }
    doc["fields"][2]["fields"][0]["value"] = json!("300");
    let edited = call("EncodeProto", &[doc, json!(false)]).unwrap();
    assert!(edited.as_str().unwrap().contains("1a0508ac021001"));
}

#[test]
fn conversion_preserves_binary_fields_and_rejects_invalid_text() {
    let field = json!({"number":9,"type":"bytes","value":"00 80"});
    assert!(
        call(
            "ConvertProtoField",
            &[json!(field.to_string()), json!("string")]
        )
        .is_err()
    );
    assert!(
        call(
            "ConvertProtoField",
            &[json!(field.to_string()), json!("message")]
        )
        .is_err()
    );
    assert!(
        call(
            "ConvertProtoField",
            &[json!(field.to_string()), json!("unknown")]
        )
        .is_err()
    );
    let changed = call(
        "ConvertProtoField",
        &[json!(field.to_string()), json!("double")],
    )
    .unwrap();
    assert_eq!(changed, json!({"number":9,"type":"double","value":"0"}));
    let raw = "0a03088100";
    let doc = call("DecodeProto", &[json!(raw), json!("")]).unwrap();
    assert_eq!(doc["fields"][0]["type"], "bytes");
    assert_eq!(call("EncodeProto", &[doc]).unwrap(), raw);
}

#[test]
fn integer_boundaries_and_malformed_editor_fields() {
    let field =
        |n: u32, kind: &str, text: &str| json!({"fields":[{"number":n,"type":kind,"value":text}]});
    for bad in [
        field(0, "varint", "1"),
        field(1 << 29, "string", "no"),
        field(1, "fixed32", "4294967296"),
        field(1, "fixed32", "-2147483649"),
        field(1, "fixed64", "18446744073709551616"),
        field(1, "sint", "9223372036854775808"),
        field(1, "varint", "-9223372036854775809"),
        field(1, "varint", "-"),
        field(1, "bytes", "f"),
        field(1, "invalid", "1"),
    ] {
        assert!(call("EncodeProto", &[bad]).is_err());
    }
    for (kind, value, expected) in [
        ("fixed32", "-1", "0dffffffff"),
        ("fixed64", "0x0102030405060708", "090807060504030201"),
        ("sint", "-9223372036854775808", "08ffffffffffffffffff01"),
        ("sint", "-3", "0805"),
        ("varint", "18446744073709551615", "08ffffffffffffffffff01"),
        ("string", " 带空格 ", "0a0b20e5b8a6e7a9bae6a0bc20"),
    ] {
        assert_eq!(
            call("EncodeProto", &[field(1, kind, value)]).unwrap(),
            expected
        );
    }
}

#[test]
fn tree_labels_and_clipboard_text_are_stable() {
    let result = call("UnPbByHex", &[json!("08 96 01 \n 12 03 00 22 0A")]).unwrap();
    let tree: Value = serde_json::from_str(result["json"].as_str().unwrap()).unwrap();
    assert_eq!(
        tree[0]["label"],
        "08 (1) [Varint] {hex=9601, val=150, zigzag=75}"
    );
    assert_eq!(tree[1]["label"], "12 (2) [Length-delimited]");
    let text = result["text"].as_str().unwrap();
    assert!(!text.contains('\0'));
    assert!(text.contains(r#"str="\u0000\"\n""#));
    assert!(text.contains("\n    {len=3, data=00220A,"));
    assert!(!text.ends_with('\n'));
    let mut negative = vec![0x20];
    encode_varint(-229369545i64 as u64, &mut negative);
    let (_, text) = unpb(&negative).unwrap();
    assert!(text.contains("val=-229369545"));
    assert!(!text.contains("zigzag"));
}

#[test]
fn large_nested_and_packed_payloads_are_not_misclassified() {
    let mut inner = with_bytes(1, &[b'A'; 600]);
    inner.extend_from_slice(&[0x10, 1]);
    let outer = with_bytes(24, &inner);
    let (_, text) = unpb(&outer).unwrap();
    assert!(text.contains("(24) [Length-delimited]"));
    assert!(text.contains("(1) [Length-delimited]"));
    assert!(text.contains("(2) [Varint]"));
    assert!(!text.contains("data=0AD8044141"));
    let (_, packed) = unpb(&with_bytes(1, &[0x96, 1, 0x97, 1])).unwrap();
    assert!(packed.contains("9601 {val=150}"));
    assert!(packed.contains("9701 {val=151}"));
}

#[test]
fn grpc_frames_clamp_select_and_reencode() {
    let both = "0000000002080500000000020806";
    let raw = hex::decode(both).unwrap();
    let (_, text) = unpb(&raw).unwrap();
    assert!(text.contains("gRPC 消息 2 {len=2}"));
    assert!(text.contains("val=5, zigzag=-3"));
    for (frame, expected) in [(-1, "5"), (0, "5"), (1, "6"), (20, "6")] {
        let doc = call("DecodeProto", &[json!(both), json!(""), json!(frame)]).unwrap();
        assert_eq!(doc["frames"], 2);
        assert_eq!(doc["fields"][0]["value"], expected);
        assert_eq!(
            call("EncodeProto", &[doc, json!(true)]).unwrap(),
            format!("0000000002080{expected}")
        );
    }
    assert_eq!(unpb(&[0, 0, 0, 0, 0]).unwrap().1, "gRPC 消息 1 {len=0}");
    // The shared decompressor must accept compressed gRPC payloads.
    let compressed =
        mercury_codec::dispatch("Compress", &[json!("0805")], &Context::new(".".into())).unwrap();
    let compressed = hex::decode(compressed.as_str().unwrap()).unwrap();
    let mut frame = vec![1];
    frame.extend_from_slice(&(compressed.len() as u32).to_be_bytes());
    frame.extend_from_slice(&compressed);
    assert!(unpb(&frame).unwrap().1.contains("val=5, zigzag=-3"));
}

#[test]
fn invalid_wire_data_and_excessive_expansion_fail_cleanly() {
    for input in [
        "",
        "  ",
        "0",
        "abz0",
        "00",
        "0800ff",
        "0a02ff",
        "0b0c",
        "090001",
        "0d00",
        "0aFFFFFFFFFFFFFFFFFF01",
        "08ffffffffffffffffffff",
        "00000000030801",
    ] {
        assert!(call("UnPbByHex", &[json!(input)]).is_err(), "{input}");
        assert!(
            call("DecodeProto", &[json!(input), json!("")]).is_err(),
            "{input}"
        );
    }
    let mut deep = vec![8, 1];
    for _ in 0..65 {
        deep = with_bytes(1, &deep);
    }
    assert!(unpb(&deep).unwrap_err().contains("64"));
    assert!(fields::decode(&deep).is_err());
    let wide = [8, 1].repeat(100001);
    assert!(fields::decode(&wide).is_err());
    assert!(unpb(&wide).unwrap_err().contains("100000"));
}

#[test]
fn tree_ids_are_distinct_across_parallel_commands() {
    let calls: Vec<_> = (0..16)
        .map(|_| {
            std::thread::spawn(|| {
                let (nodes, _) = unpb(&[8, 1]).unwrap();
                let tree: Value = serde_json::from_str(&nodes).unwrap();
                tree[0]["id"].as_str().unwrap().to_owned()
            })
        })
        .collect();
    let ids: HashSet<_> = calls.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(ids.len(), 16);
}

#[test]
fn scalar_literals_use_the_original_base_and_reject_overflow() {
    let encode_literal = |kind: &str, value: &str| {
        call(
            "EncodeProto",
            &[json!({"fields":[{"number":1, "type":kind, "value":value}]})],
        )
    };
    for (kind, text, expected) in [
        ("varint", "010", "0808"),
        ("varint", "1_000", "08e807"),
        ("sint", "-0b_100", "0807"),
        ("fixed32", "0X_FF_00", "0d00ff0000"),
        ("fixed64", "-0o_10", "09f8ffffffffffffff"),
        ("float", "1_2.5", "0d00004841"),
        ("double", "1e1_0", "09000000205fa00242"),
    ] {
        assert_eq!(encode_literal(kind, text).unwrap(), expected, "{text}");
    }
    for (kind, text) in [
        ("varint", "08"),
        ("varint", "-+1"),
        ("fixed64", "0x+2"),
        ("fixed32", "1__2"),
        ("sint", "1_"),
        ("float", "1e50"),
        ("float", "1_.2"),
        ("double", "1e999"),
    ] {
        assert!(encode_literal(kind, text).is_err(), "{text}");
    }
}

#[test]
fn packed_preview_never_consumes_the_budget_of_an_opaque_field() {
    // This is binary data, not a packed field. The final varint is incomplete.
    let mut data = vec![0; 100_005];
    data.push(0xff);
    let (_, text) = unpb(&with_bytes(2, &data)).unwrap();
    assert!(text.contains("len=100006, data=0000"));
}

#[test]
fn packed_preview_displays_signed_elements_like_the_regular_viewer() {
    let mut data = vec![0x96, 1, 0x97, 1];
    encode_varint(u64::MAX, &mut data);
    let (_, text) = unpb(&with_bytes(1, &data)).unwrap();
    assert!(text.contains("FFFFFFFFFFFFFFFFFF01 {val=-1}"), "{text}");
}
