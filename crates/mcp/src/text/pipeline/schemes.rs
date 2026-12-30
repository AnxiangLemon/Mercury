//! Read-only projection of the desktop catalogue. Never call the desktop
//! runner: it can run extensions and accepts operations outside the MCP set.
use std::collections::BTreeMap;

use mercury_core::Context;
use schemars::JsonSchema;
use serde::{
    Deserialize,
    de::{DeserializeOwned, IgnoredAny},
};
use serde_json::json;

use super::{Step, ToolResult};
use crate::{text::valid_message, tools::MAX_TEXT};

const LOAD_ERROR: &str = "无法读取本机分析方案，请在 Data 页检查";
const RESTRICTED: &str = "此方案包含 MCP 不支持的操作或保存参数，请在 Data 页运行";

#[derive(Deserialize)]
struct Catalogue<P> {
    schemes: Vec<Scheme<P>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scheme<P> {
    id: String,
    name: String,
    input_kind: String,
    steps: Vec<SavedStep<P>>,
}

#[derive(Deserialize)]
struct SavedStep<P> {
    op: String,
    params: Option<P>,
}

fn load<P: DeserializeOwned>(ctx: &Context) -> Result<Vec<Scheme<P>>, String> {
    // Do not forward validation diagnostics: these may quote local fields.
    let raw = mercury_store::dispatch("LoadAnalysisSchemes", &[], ctx).map_err(|_| LOAD_ERROR)?;
    let data: Catalogue<P> =
        serde_json::from_str(raw.as_str().ok_or(LOAD_ERROR)?).map_err(|_| LOAD_ERROR)?;
    Ok(data.schemes)
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct List {
    /// 跳过已读取的方案数，默认从第一项开始。
    #[serde(default)]
    offset: usize,
}

pub(crate) fn list(ctx: &Context, input: List) -> ToolResult {
    // Keep pages valid JSON. Applying the generic text truncation to a
    // large catalogue could otherwise cut a record in half.
    let mut out = String::from("[");
    for item in load::<IgnoredAny>(ctx)?.into_iter().skip(input.offset) {
        let steps = item
            .steps
            .into_iter()
            .map(|step| step.op)
            .collect::<Vec<_>>();
        let row =
            json!({"id":item.id, "name":item.name, "inputKind":item.input_kind, "steps":steps})
                .to_string();
        if out.len() + row.len() + 2 > MAX_TEXT {
            break;
        }
        if out.len() > 1 {
            out.push(',');
        }
        out.push_str(&row);
    }
    out.push(']');
    Ok(out)
}

#[derive(Default, Deserialize)]
struct Options {
    alphabet: Option<String>,
    message: Option<String>,
    #[serde(flatten)]
    other: BTreeMap<String, IgnoredAny>,
}

impl SavedStep<Options> {
    fn checked(self) -> Result<Step, String> {
        let opt = self.params.unwrap_or_default();
        if !opt.other.is_empty() {
            return Err(RESTRICTED.into());
        }
        // Reconstruct parameters explicitly. Never pass an arbitrary stored
        // parameter map, text selector, file path, or action to a codec.
        let mut step = Step {
            op: self.op,
            params: Default::default(),
            saved_message: None,
        };
        match (step.op.as_str(), opt.alphabet, opt.message) {
            ("base64_decode" | "base64_encode", alphabet, None) => {
                if let Some(value) = alphabet {
                    if !matches!(value.as_str(), "standard" | "url") {
                        return Err(RESTRICTED.into());
                    }
                    step.params.insert("alphabet".into(), value);
                }
            }
            ("protobuf", None, message) => {
                if let Some(name) = message.filter(|m| !m.is_empty()) {
                    if !valid_message(&name) {
                        return Err(RESTRICTED.into());
                    }
                    step.saved_message = Some(name);
                }
            }
            (
                "decompress" | "utf8_decode" | "hex_encode" | "hex_decode" | "slice" | "reverse"
                | "url_encode" | "url_decode" | "msgpack_decode" | "msgpack_encode" | "cbor_decode"
                | "cbor_encode" | "grpc_unframe" | "grpc_frame",
                None,
                None,
            ) => {}
            _ => return Err(RESTRICTED.into()),
        }
        Ok(step)
    }
}

pub(super) fn resolve(ctx: &Context, reference: &str) -> Result<Vec<Step>, String> {
    let mut items = load::<Options>(ctx)?;
    let index = if let Some(i) = items.iter().position(|item| item.id == reference) {
        i
    } else {
        let name = reference.trim().to_lowercase();
        let mut matches = items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.name.trim().to_lowercase() == name);
        let (i, _) = matches
            .next()
            .ok_or("未找到该方案，请用 analysis_list_schemes 查看")?;
        if matches.next().is_some() {
            return Err("存在同名分析方案，请改用 id".into());
        }
        i
    };
    let steps = items
        .swap_remove(index)
        .steps
        .into_iter()
        .map(SavedStep::checked)
        .collect::<Result<Vec<_>, _>>()?;
    let mut names = steps
        .iter()
        .filter_map(|step| step.saved_message.as_deref())
        .peekable();
    if names.peek().is_some() {
        let pool = mercury_proto::descriptor_pool(ctx).map_err(|_| RESTRICTED)?;
        if names.any(|n| {
            pool.get_message_by_name(n.trim_start_matches('.'))
                .is_none()
        }) {
            return Err(RESTRICTED.into());
        }
    }
    Ok(steps)
}
