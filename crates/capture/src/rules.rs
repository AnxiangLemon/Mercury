use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use url::Url;

pub mod trace;
use trace::{BodyResult, Phase, PhaseTrace};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub method: String,
    #[serde(rename = "match")]
    pub match_expr: String,
    pub regex: bool,
    pub action: String, // rewrite | mapLocal | mapRemote | breakpoint | block

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<RuleEdit>,

    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,

    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub status: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content_type: String,

    #[serde(default, skip_serializing_if = "is_false")]
    pub on_request: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub on_response: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RuleEdit {
    pub target: String, // url | requestHeader | requestBody | status | responseHeader | responseBody
    pub op: String,     // set | remove | replace
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub find: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub regex: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct CompiledEdit {
    pub edit: RuleEdit,
    pub find_re: Option<Regex>,
}

#[derive(Debug, Clone)]
pub struct CompiledRule {
    pub rule: Rule,
    pub pattern: Option<Regex>,
    pub edits: Vec<CompiledEdit>,
}

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}
fn is_false(v: &bool) -> bool {
    !*v
}

pub fn compile_rule(mut rule: Rule) -> Result<CompiledRule, String> {
    rule.match_expr = rule.match_expr.trim().to_owned();
    if rule.match_expr.is_empty() {
        return Err("匹配条件不能为空".into());
    }
    let pattern = if rule.regex {
        Some(Regex::new(&rule.match_expr).map_err(|e| format!("正则无效: {e}"))?)
    } else if rule.match_expr.contains('*') {
        let escaped = regex::escape(&rule.match_expr).replace(r"\*", "(.*)");
        Some(Regex::new(&format!("(?is)^{escaped}$")).map_err(|e| format!("通配符编译失败: {e}"))?)
    } else {
        None
    };

    let mut edits = Vec::new();
    match rule.action.as_str() {
        "rewrite" => {
            for e in &rule.edits {
                edits.push(compile_edit(e.clone())?);
            }
        }
        "mapRemote" => {
            if rule.enabled && rule.target.trim().is_empty() {
                return Err("请填写目标 URL".into());
            }
        }
        "mapLocal" | "block" => {
            if rule.status != 0 && !(200..=599).contains(&rule.status) {
                return Err("状态码需在 200–599 之间".into());
            }
        }
        "breakpoint" => {
            if rule.enabled && !rule.on_request && !rule.on_response {
                return Err("断点需要至少选择请求或响应".into());
            }
        }
        other => return Err(format!("未知动作: {other}")),
    }

    Ok(CompiledRule {
        rule,
        pattern,
        edits,
    })
}

fn compile_edit(edit: RuleEdit) -> Result<CompiledEdit, String> {
    match edit.target.as_str() {
        "requestHeader" | "responseHeader" => {
            if edit.name.trim().is_empty() {
                return Err("请填写 Header 名称".into());
            }
        }
        "status" => {
            let code: u16 = edit
                .value
                .trim()
                .parse()
                .map_err(|_| "状态码需在 200–599 之间".to_owned())?;
            if !(200..=599).contains(&code) {
                return Err("状态码需在 200–599 之间".into());
            }
        }
        "url" | "requestBody" | "responseBody" => {}
        other => return Err(format!("未知修改位置: {other}")),
    }

    let find_re = match edit.op.as_str() {
        "replace" => {
            if edit.find.is_empty() {
                return Err("替换内容不能为空".into());
            }
            if edit.regex {
                Some(Regex::new(&edit.find).map_err(|e| format!("替换正则无效: {e}"))?)
            } else {
                None
            }
        }
        "set" | "remove" => None,
        other => return Err(format!("未知操作: {other}")),
    };

    Ok(CompiledEdit { edit, find_re })
}

impl CompiledRule {
    pub fn matches(&self, method: &str, url: &str) -> bool {
        if !self.rule.enabled {
            return false;
        }
        if !self.rule.method.is_empty() && !self.rule.method.eq_ignore_ascii_case(method) {
            return false;
        }
        match &self.pattern {
            Some(re) => re.is_match(url),
            None => url
                .to_ascii_lowercase()
                .contains(&self.rule.match_expr.to_ascii_lowercase()),
        }
    }

    pub fn map_remote_url(&self, url: &str) -> Result<String, String> {
        let target = self.rule.target.trim();
        if let Some(re) = &self.pattern
            && let Some(caps) = re.captures(url)
        {
            if target.contains('*') && !self.rule.regex {
                let mut result = String::new();
                let mut group = 1usize;
                for ch in target.chars() {
                    if ch == '*' {
                        if let Some(m) = caps.get(group) {
                            result.push_str(m.as_str());
                            group += 1;
                        }
                    } else {
                        result.push(ch);
                    }
                }
                return Ok(result);
            }
            let mut out = String::new();
            caps.expand(target, &mut out);
            return Ok(out);
        }
        Ok(target.to_owned())
    }
}

#[derive(Debug)]
pub struct ShortCircuitResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

pub enum RequestRuleOutcome {
    Continue { breakpoint: bool },
    Respond(ShortCircuitResponse),
}

/// Apply all enabled request-phase rules (block, mapLocal, mapRemote, rewrite, breakpoint).
pub fn apply_request_rules(
    rules: &[CompiledRule],
    method: &str,
    url: &mut String,
    headers: &mut BTreeMap<String, String>,
    body: &mut Vec<u8>,
) -> RequestRuleOutcome {
    let mut edits = Vec::new();
    let outcome = plan_request(rules, method, url, headers, &mut edits, None);
    if let Ok(Some(result)) = edit_body(body, &edits, 16 << 20) {
        *body = result;
    }
    outcome
}

/// URL edits affect later matches. Defer only the body edits until the forwarding
/// path has determined whether the complete request fits the edit budget.
pub(crate) fn plan_request<'a>(
    rules: &'a [CompiledRule],
    method: &str,
    url: &mut String,
    headers: &mut BTreeMap<String, String>,
    edits: &mut Vec<&'a CompiledEdit>,
    mut trace: Option<&mut PhaseTrace>,
) -> RequestRuleOutcome {
    let mut breakpoint = false;
    for cr in rules {
        let matched = cr.matches(method, url);
        if let Some(trace) = trace.as_deref_mut() {
            trace.visit(cr, Phase::Request, matched);
        }
        if !matched {
            continue;
        }
        match cr.rule.action.as_str() {
            "block" => {
                let status = if cr.rule.status != 0 {
                    cr.rule.status
                } else {
                    403
                };
                return RequestRuleOutcome::Respond(ShortCircuitResponse {
                    status,
                    content_type: "text/plain; charset=utf-8".into(),
                    body: b"Blocked by Mercury rule".to_vec(),
                });
            }
            "mapLocal" => {
                if let Some(resp) = build_map_local_response(&cr.rule, url) {
                    return RequestRuleOutcome::Respond(resp);
                }
                if let Some(trace) = trace.as_deref_mut() {
                    trace.mapping_unavailable();
                }
            }
            "mapRemote" => {
                if let Ok(mapped) = cr.map_remote_url(url)
                    && !mapped.is_empty()
                {
                    *url = mapped;
                } else if let Some(trace) = trace.as_deref_mut() {
                    trace.mapping_unavailable();
                }
            }
            "rewrite" => {
                for ce in &cr.edits {
                    match ce.edit.target.as_str() {
                        "url" => apply_string_edit(url, ce),
                        "requestHeader" => apply_header_edit(headers, ce),
                        "requestBody" => {
                            edits.push(ce);
                            if let Some(trace) = trace.as_deref_mut() {
                                trace.body = Some(BodyResult::Skipped);
                            }
                        }
                        _ => {}
                    }
                }
            }
            "breakpoint" if cr.rule.on_request => {
                breakpoint = true;
            }
            _ => {}
        }
    }
    RequestRuleOutcome::Continue { breakpoint }
}

/// Apply all enabled response-phase rules (rewrite, breakpoint). Returns whether response breakpoint is triggered.
pub fn apply_response_rules(
    rules: &[CompiledRule],
    method: &str,
    url: &str,
    status: &mut u16,
    headers: &mut BTreeMap<String, String>,
    body: &mut Vec<u8>,
) -> bool {
    let mut edits = Vec::new();
    let pause = plan_response(rules, method, url, status, headers, &mut edits, None);
    if let Ok(Some(result)) = edit_body(body, &edits, 16 << 20) {
        *body = result;
    }
    pause
}

pub(crate) fn plan_response<'a>(
    rules: &'a [CompiledRule],
    method: &str,
    url: &str,
    status: &mut u16,
    headers: &mut BTreeMap<String, String>,
    edits: &mut Vec<&'a CompiledEdit>,
    mut trace: Option<&mut PhaseTrace>,
) -> bool {
    let mut breakpoint = false;
    for cr in rules {
        let matched = cr.matches(method, url);
        if let Some(trace) = trace.as_deref_mut() {
            trace.visit(cr, Phase::Response, matched);
        }
        if !matched {
            continue;
        }
        match cr.rule.action.as_str() {
            "rewrite" => {
                for ce in &cr.edits {
                    match ce.edit.target.as_str() {
                        "status" => {
                            if let Ok(code) = ce.edit.value.trim().parse::<u16>()
                                && (200..=599).contains(&code)
                            {
                                *status = code;
                            }
                        }
                        "responseHeader" => apply_header_edit(headers, ce),
                        "responseBody" => {
                            edits.push(ce);
                            if let Some(trace) = trace.as_deref_mut() {
                                trace.body = Some(BodyResult::Skipped);
                            }
                        }
                        _ => {}
                    }
                }
            }
            "breakpoint" if cr.rule.on_response => {
                breakpoint = true;
            }
            _ => {}
        }
    }
    breakpoint
}

fn build_map_local_response(rule: &Rule, url: &str) -> Option<ShortCircuitResponse> {
    let status = if rule.status != 0 { rule.status } else { 200 };
    if rule.file.trim().is_empty() {
        let ct = if rule.content_type.trim().is_empty() {
            "text/plain; charset=utf-8".to_owned()
        } else {
            rule.content_type.trim().to_owned()
        };
        return Some(ShortCircuitResponse {
            status,
            content_type: ct,
            body: rule.body.as_bytes().to_vec(),
        });
    }
    let base = Path::new(rule.file.trim());
    let file_path = if base.is_dir() {
        let parsed = Url::parse(url).ok()?;
        let rel = parsed.path().trim_start_matches('/');
        let candidate = base.join(rel);
        if candidate.is_file() {
            candidate
        } else {
            return None;
        }
    } else if base.is_file() {
        base.to_path_buf()
    } else {
        return None;
    };

    let bytes = fs::read(&file_path).ok()?;
    let ct = if !rule.content_type.trim().is_empty() {
        rule.content_type.trim().to_owned()
    } else {
        guess_content_type(&file_path)
    };
    Some(ShortCircuitResponse {
        status,
        content_type: ct,
        body: bytes,
    })
}

fn guess_content_type(path: &Path) -> String {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("json") => "application/json; charset=utf-8",
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("xml") => "application/xml; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
    .to_owned()
}

fn apply_string_edit(target: &mut String, ce: &CompiledEdit) {
    match ce.edit.op.as_str() {
        "set" => *target = ce.edit.value.clone(),
        "remove" => target.clear(),
        "replace" => {
            if let Some(re) = &ce.find_re {
                *target = re.replace_all(target, ce.edit.value.as_str()).into_owned();
            } else {
                *target = target.replace(&ce.edit.find, &ce.edit.value);
            }
        }
        _ => {}
    }
}

fn apply_header_edit(headers: &mut BTreeMap<String, String>, ce: &CompiledEdit) {
    let target_name = ce.edit.name.trim();
    let existing_key = headers
        .keys()
        .find(|k| k.eq_ignore_ascii_case(target_name))
        .cloned();
    match ce.edit.op.as_str() {
        "remove" => {
            if let Some(k) = existing_key {
                headers.remove(&k);
            }
        }
        "set" => {
            if let Some(k) = existing_key {
                headers.insert(k, ce.edit.value.clone());
            } else {
                headers.insert(target_name.to_owned(), ce.edit.value.clone());
            }
        }
        "replace" => {
            if let Some(k) = existing_key
                && let Some(val) = headers.get_mut(&k)
            {
                apply_string_edit(val, ce);
            }
        }
        _ => {}
    }
}

/// Apply a complete rule set atomically. Check the size before appending any
/// literal or capture so even a replacement which repeats $0 cannot grow the
/// buffer past the budget. A failed edit leaves the original entity untouched.
pub(crate) fn edit_body(
    body: &[u8],
    edits: &[&CompiledEdit],
    limit: usize,
) -> Result<Option<Vec<u8>>, &'static str> {
    use std::borrow::Cow;
    let mut input = Cow::Borrowed(body);
    for edit in edits {
        let rule = &edit.edit;
        match rule.op.as_str() {
            "remove" => input = Cow::Borrowed(&[]),
            "set" if rule.value.len() <= limit => input = Cow::Borrowed(rule.value.as_bytes()),
            "set" => return Err("编辑结果超过正文上限"),
            "replace" => {
                let text =
                    std::str::from_utf8(&input).map_err(|_| "非 UTF-8 正文不能执行文本替换")?;
                let mut output = Vec::new();
                let mut append = |value: &str| {
                    if value.len() > limit - output.len() {
                        return Err("编辑结果超过正文上限");
                    }
                    output.extend_from_slice(value.as_bytes());
                    Ok(())
                };
                let mut last = 0;
                if let Some(pattern) = &edit.find_re {
                    for captures in pattern.captures_iter(text) {
                        let Some(m) = captures.get(0) else { continue };
                        append(&text[last..m.start()])?;
                        expand_into(&captures, &rule.value, &mut append)?;
                        last = m.end();
                    }
                } else {
                    for (offset, found) in text.match_indices(&rule.find) {
                        append(&text[last..offset])?;
                        append(&rule.value)?;
                        last = offset + found.len();
                    }
                }
                append(&text[last..])?;
                input = Cow::Owned(output);
            }
            _ => {}
        }
    }
    Ok((input.as_ref() != body).then(|| input.into_owned()))
}

// regex::Captures::expand accepts only a String and cannot stop mid-expansion.
// Preserve its $name, $1, ${name}, and $$ syntax with a fallible output sink.
fn expand_into(
    captures: &regex::Captures<'_>,
    mut replacement: &str,
    append: &mut impl FnMut(&str) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    while let Some((literal, tail)) = replacement.split_once('$') {
        append(literal)?;
        replacement = tail;
        if let Some(rest) = tail.strip_prefix('$') {
            append("$")?;
            replacement = rest;
            continue;
        }
        let (key, rest) =
            if let Some((key, rest)) = tail.strip_prefix('{').and_then(|s| s.split_once('}')) {
                (key, rest)
            } else {
                let n = tail
                    .bytes()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
                    .count();
                if n == 0 {
                    append("$")?;
                    continue;
                }
                tail.split_at(n)
            };
        let group = match key.parse::<usize>() {
            Ok(idx) => captures.get(idx),
            Err(_) => captures.name(key),
        };
        if let Some(group) = group {
            append(group.as_str())?;
        }
        replacement = rest;
    }
    append(replacement)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_is_bounded_before_each_capture_and_atomic() {
        let first = compile_edit(RuleEdit {
            target: "responseBody".into(),
            op: "replace".into(),
            find: "x".into(),
            value: "123".into(),
            ..Default::default()
        })
        .unwrap();
        let second = compile_edit(RuleEdit {
            target: "responseBody".into(),
            op: "replace".into(),
            find: "(?P<digits>[0-9]+)".into(),
            regex: true,
            value: "${digits}$$$1_$1$0".into(),
            ..Default::default()
        })
        .unwrap();
        let expected = second
            .find_re
            .as_ref()
            .unwrap()
            .replace_all("123", second.edit.value.as_str());
        assert_eq!(expected, "123$123123");
        let original = b"x";
        assert_eq!(
            edit_body(original, &[&first, &second], expected.len())
                .unwrap()
                .unwrap(),
            expected.as_bytes()
        );
        assert!(edit_body(original, &[&first, &second], expected.len() - 1).is_err());
        assert!(edit_body(b"xx", &[&first], 5).is_err());
        assert!(edit_body(b"\xffx", &[&first], 10).is_err());
    }
}
