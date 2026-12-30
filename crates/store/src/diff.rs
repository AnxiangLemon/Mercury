use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use similar::{
    Algorithm, ChangeTag, DiffOp, DiffTag, capture_diff_slices_deadline, utils::diff_chars,
};

use super::StoreResult;

// Bound the number of per-row objects sent to the webview. Inline differences
// can generate hundreds of small JSON objects per line, so cap them separately.
const MAX_ROWS: usize = 500_000;
const MAX_INLINE_SEGMENTS: usize = 200_000;
const MAX_INLINE_CHARS: usize = 200;

fn lines(mut text: &str) -> StoreResult<Vec<&str>> {
    // Drop LF or CRLF suffixes before counting visible rows. A standalone CR
    // is content, including the first CR in "\r\r\n".
    while let Some(rest) = text.strip_suffix('\n') {
        text = rest.strip_suffix('\r').unwrap_or(rest);
    }
    let mut lines = Vec::new();
    for line in text.lines() {
        if lines.len() == MAX_ROWS {
            return Err(format!("比较单侧最多 {MAX_ROWS} 行，请分段比较"));
        }
        lines.push(line);
    }
    Ok(lines)
}

// Myers can spend its whole time budget on two unrelated blocks. After
// excluding common ends, a disjoint pair has just one possible replacement.
fn disjoint_blocks(old: &[&str], new: &[&str]) -> Option<Vec<DiffOp>> {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let left = &old[prefix..old.len() - suffix];
    let right = &new[prefix..new.len() - suffix];
    let (short, long) = if left.len() <= right.len() {
        (left, right)
    } else {
        (right, left)
    };
    if short.len() < 512 {
        return None;
    }
    let lookup: HashSet<&str> = short.iter().copied().collect();
    if long.iter().any(|line| lookup.contains(line)) {
        return None;
    }
    Some(vec![
        DiffOp::Equal {
            old_index: 0,
            new_index: 0,
            len: prefix,
        },
        DiffOp::Replace {
            old_index: prefix,
            old_len: left.len(),
            new_index: prefix,
            new_len: right.len(),
        },
        DiffOp::Equal {
            old_index: old.len() - suffix,
            new_index: new.len() - suffix,
            len: suffix,
        },
    ])
}

fn highlight(row: &mut Value, old: &str, new: &str, remaining: &mut usize) {
    if *remaining == 0
        || old.chars().nth(MAX_INLINE_CHARS).is_some()
        || new.chars().nth(MAX_INLINE_CHARS).is_some()
    {
        return;
    }
    let mut left = Vec::new();
    let mut right = Vec::new();
    for (tag, text) in diff_chars(Algorithm::Myers, old, new) {
        match tag {
            ChangeTag::Equal => {
                left.push(json!({"text": text}));
                right.push(json!({"text": text}));
            }
            ChangeTag::Delete => left.push(json!({"text": text, "hit": true})),
            ChangeTag::Insert => right.push(json!({"text": text, "hit": true})),
        }
    }
    *remaining = remaining.saturating_sub(left.len() + right.len());
    if !left.is_empty() {
        row["leftSegs"] = Value::Array(left);
    }
    if !right.is_empty() {
        row["rightSegs"] = Value::Array(right);
    }
}

pub(super) fn compare(left: &str, right: &str) -> StoreResult<Value> {
    let old = lines(left)?;
    let new = lines(right)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let ops = disjoint_blocks(&old, &new).unwrap_or_else(|| {
        capture_diff_slices_deadline(Algorithm::Myers, &old, &new, Some(deadline))
    });
    let mut rows = Vec::with_capacity(old.len().max(new.len()));
    let mut remaining = MAX_INLINE_SEGMENTS;
    for op in ops {
        let (tag, a, b) = op.as_tag_tuple();
        let len = a.len().max(b.len());
        if rows.len() + len > MAX_ROWS {
            return Err(format!("比较结果超过 {MAX_ROWS} 行，请分段比较"));
        }
        for i in 0..len {
            let l = a.start + i;
            let r = b.start + i;
            let row = if tag == DiffTag::Equal {
                json!({"kind":"eq", "leftNo":l+1, "rightNo":r+1, "left":old[l]})
            } else if i >= b.len() {
                json!({"kind":"del", "leftNo":l+1, "left":old[l]})
            } else if i >= a.len() {
                json!({"kind":"add", "rightNo":r+1, "right":new[r]})
            } else {
                let mut row = json!({"kind":"chg", "leftNo":l+1, "rightNo":r+1, "left":old[l], "right":new[r]});
                if Instant::now() < deadline {
                    highlight(&mut row, old[l], new[r], &mut remaining);
                }
                row
            };
            rows.push(row);
        }
    }
    Ok(Value::Array(rows))
}
