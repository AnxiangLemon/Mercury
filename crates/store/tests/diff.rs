use mercury_core::Context;
use mercury_store::dispatch;
use serde_json::{Value, json};

fn diff(left: &str, right: &str) -> Vec<Value> {
    let ctx = Context::new(Default::default());
    let Value::Array(rows) = dispatch("DiffPlain", &[json!(left), json!(right)], &ctx).unwrap()
    else {
        panic!("expected row array");
    };
    rows
}

fn check(rows: &[Value], left: &str, right: &str) {
    for (side, original) in [("left", left), ("right", right)] {
        let mut lines = Vec::new();
        let num = format!("{side}No");
        let seg_key = format!("{side}Segs");
        for row in rows {
            if row[&num].is_null() {
                continue;
            }
            assert_eq!(row[&num], lines.len() + 1);
            let text = &row[if row["kind"] == "eq" { "left" } else { side }];
            if let Some(segs) = row[&seg_key].as_array() {
                let joined = segs
                    .iter()
                    .map(|s| s["text"].as_str().unwrap())
                    .collect::<String>();
                assert_eq!(joined, text.as_str().unwrap());
            }
            lines.push(text.as_str().unwrap());
        }
        assert_eq!(
            lines.join("\n"),
            original.replace("\r\n", "\n").trim_end_matches('\n')
        );
    }
}

#[test]
fn row_alignment_empty_lines_and_inline_highlighting() {
    assert_eq!(diff("", "\r\n\n"), Vec::<Value>::new());
    for (left, right, expected) in [
        ("a", "a\r\nb\r\n", vec!["eq", "add"]),
        ("a\nb\nc", "a\ninsert\nb\nc", vec!["eq", "add", "eq", "eq"]),
        ("a\nb\nc", "a\nc", vec!["eq", "del", "eq"]),
        ("a\n\nc", "a\nchange\nc", vec!["eq", "chg", "eq"]),
        ("a\nb\nc", "a\nreplace", vec!["eq", "chg", "del"]),
    ] {
        let rows = diff(left, right);
        check(&rows, left, right);
        assert_eq!(
            rows.iter()
                .map(|r| r["kind"].as_str().unwrap())
                .collect::<Vec<_>>(),
            expected
        );
    }
    let rows = diff("const FEEDBACK_URL = 'x'", "const FEDBACK_URL = 'x'");
    assert_eq!(rows[0]["kind"], "chg");
    let hits = rows[0]["leftSegs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["hit"] == true)
        .map(|s| s["text"].as_str().unwrap())
        .collect::<String>();
    assert_eq!(hits, "E");
    let rows = diff(&"测".repeat(201), &"试".repeat(201));
    assert_eq!(rows[0]["kind"], "chg");
    assert!(rows[0]["leftSegs"].is_null());
    assert!(rows[0]["rightSegs"].is_null());
}

#[test]
fn rows_and_inline_segments_rebuild_both_inputs() {
    let words = [
        "a", "ab", "b", "abc", "bc", "c", "中文", "文", "🛠", "", "汉字", "◌́",
    ];
    let mut seed = 5u32;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed as usize) % n
    };
    let mut text = || {
        (0..1 + next(9))
            .map(|_| words[next(words.len())])
            .collect::<Vec<_>>()
            .join("\n")
    };
    for _ in 0..1000 {
        let (left, right) = (text(), text());
        check(&diff(&left, &right), &left, &right);
    }
}

#[test]
fn trailing_crlf_is_normalized_before_the_visible_row_limit() {
    assert_eq!(
        diff(&("head".to_string() + &"\r\n".repeat(500_001)), "head"),
        diff("head", "head")
    );
    assert_eq!(diff("\r", "\r\n")[0]["left"], "\r");
}

#[test]
fn large_disjoint_middle_preserves_anchors_and_inline_changes() {
    let old = "start\n".to_owned() + &"abc\n".repeat(14_000) + "end";
    let new = "start\n".to_owned() + &"axc\n".repeat(14_000) + "end";
    let rows = diff(&old, &new);
    assert_eq!(rows.len(), 14_002);
    assert_eq!(rows[0]["kind"], "eq");
    assert_eq!(rows[1]["leftSegs"][1]["text"], "b");
    assert_eq!(rows[14_001]["kind"], "eq");
    check(&rows, &old, &new);
}

#[test]
fn distinct_lines_beyond_utf16_index_range() {
    let mut lines = (0..70000).map(|n| format!("{n:08x}")).collect::<Vec<_>>();
    let left = lines.join("\n");
    lines[60000] = "changed".into();
    let right = lines.join("\n");
    let rows = diff(&left, &right);
    assert_eq!(rows.len(), 70000);
    assert_eq!(rows[60000]["kind"], "chg");
    assert_eq!(rows.iter().filter(|v| v["kind"] != "eq").count(), 1);
    check(&rows, &left, &right);
}
