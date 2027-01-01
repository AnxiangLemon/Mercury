//! Detail-only diagnostics. Keep only fixed labels, line numbers and counts.
//! A match says the rule applied to this phase, not that it changed the wire.
use super::CompiledRule;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::time::Instant;

const MAX_ROWS: usize = 64;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleTrace {
    enabled: bool,
    rule_count: usize,
    #[serde(default)]
    upgrade: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    request: Option<Box<PhaseTrace>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response: Option<Box<PhaseTrace>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PhaseTrace {
    elapsed_us: u64,
    visited: usize,
    matched: usize,
    #[serde(deserialize_with = "read_rows")]
    rows: Vec<Step>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) body: Option<BodyResult>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Step {
    line: usize,
    action: Action,
    result: Outcome,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Action {
    Rewrite,
    MapLocal,
    MapRemote,
    Breakpoint,
    Block,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Outcome {
    Matched,
    Missed,
    Disabled,
    NotApplicable,
    Unavailable,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum BodyResult {
    Changed,
    Unchanged,
    Skipped,
}

#[derive(Clone, Copy)]
pub(crate) enum Phase {
    Request,
    Response,
}

impl RuleTrace {
    pub(crate) fn new(enabled: bool, rule_count: usize, upgrade: bool) -> Self {
        Self {
            enabled,
            rule_count,
            upgrade,
            request: None,
            response: None,
        }
    }

    /// Measure synchronous rule work only. Network reads and breakpoint waits
    /// happen outside these scopes. Absent phases were never measured.
    pub(crate) fn measure<T>(
        &mut self,
        phase: Phase,
        run: impl FnOnce(Option<&mut PhaseTrace>) -> T,
    ) -> T {
        if !self.enabled || self.rule_count == 0 {
            return run(None);
        }
        let trace = match phase {
            Phase::Request => &mut self.request,
            Phase::Response => &mut self.response,
        }
        .get_or_insert_default();
        let start = Instant::now();
        let result = run(Some(trace));
        trace.elapsed_us = trace
            .elapsed_us
            .saturating_add(start.elapsed().as_micros() as u64);
        result
    }
}

impl PhaseTrace {
    pub(super) fn visit(&mut self, rule: &CompiledRule, phase: Phase, matched: bool) {
        self.visited += 1;
        if !matched && self.rows.len() == MAX_ROWS {
            return;
        }
        let request = matches!(phase, Phase::Request);
        let (action, applicable) = match rule.rule.action.as_str() {
            "rewrite" => (
                Action::Rewrite,
                rule.edits
                    .iter()
                    .any(|edit| match edit.edit.target.as_str() {
                        "url" | "requestHeader" | "requestBody" => request,
                        "status" | "responseHeader" | "responseBody" => !request,
                        _ => false,
                    }),
            ),
            "mapLocal" => (Action::MapLocal, request),
            "mapRemote" => (Action::MapRemote, request),
            "block" => (Action::Block, request),
            "breakpoint" => (
                Action::Breakpoint,
                if request {
                    rule.rule.on_request
                } else {
                    rule.rule.on_response
                },
            ),
            _ => (Action::Unknown, false),
        };
        let result = if !rule.rule.enabled {
            Outcome::Disabled
        } else if !applicable {
            Outcome::NotApplicable
        } else if matched {
            self.matched += 1;
            Outcome::Matched
        } else {
            Outcome::Missed
        };
        if self.rows.len() == MAX_ROWS {
            // Retain later hits in preference to misses, including the last
            // terminal action. Totals still cover every visited rule.
            if !matches!(result, Outcome::Matched) {
                return;
            }
            let index = if self.matched > MAX_ROWS {
                MAX_ROWS - 1
            } else {
                self.rows
                    .iter()
                    .rposition(|row| !matches!(row.result, Outcome::Matched | Outcome::Unavailable))
                    .unwrap_or(MAX_ROWS - 1)
            };
            self.rows.remove(index);
        }
        self.rows.push(Step {
            line: self.visited,
            action,
            result,
        });
    }

    pub(super) fn mapping_unavailable(&mut self) {
        if let Some(row) = self.rows.last_mut()
            && row.line == self.visited
        {
            row.result = Outcome::Unavailable;
        }
    }
}

// Apply the same bound to imported v3 snapshots without allocating the rest.
fn read_rows<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Step>, D::Error> {
    struct Rows;
    impl<'de> de::Visitor<'de> for Rows {
        type Value = Vec<Step>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("rule trace rows")
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut rows = Vec::new();
            while rows.len() < MAX_ROWS {
                let Some(step) = seq.next_element()? else {
                    return Ok(rows);
                };
                rows.push(step);
            }
            while seq.next_element::<de::IgnoredAny>()?.is_some() {}
            Ok(rows)
        }
    }
    deserializer.deserialize_seq(Rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{RequestRuleOutcome, compile_rule, plan_request, plan_response};
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

    fn compiled(rule: Value) -> CompiledRule {
        compile_rule(serde_json::from_value(rule).unwrap()).unwrap()
    }

    #[test]
    fn records_real_order_after_url_changes_without_copying_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let rules = [
            compiled(json!({"action":"block","match":"canary","enabled":false})),
            compiled(json!({"action":"block","match":"canary","enabled":true,"method":"POST"})),
            compiled(
                json!({"action":"mapRemote","match":"canary-start","enabled":true,
                "target":"http://local.test/canary-new"}),
            ),
            compiled(
                json!({"action":"mapLocal","match":"canary-new","enabled":true,
                "file":dir.path().join("canary-missing")}),
            ),
            compiled(
                json!({"action":"rewrite","match":"canary-new","enabled":true,
                "name":"canary-name", "id":"canary-id",
                "edits":[{"target":"status","op":"set","value":"206"}]}),
            ),
            compiled(
                json!({"action":"breakpoint","match":"canary-new","enabled":true,
                "onRequest":true}),
            ),
        ];
        let mut url = String::from("http://local.test/canary-start");
        let mut trace = RuleTrace::new(true, rules.len(), false);
        let mut headers = BTreeMap::new();
        let outcome = trace.measure(Phase::Request, |phase| {
            plan_request(
                &rules,
                "GET",
                &mut url,
                &mut headers,
                &mut Vec::new(),
                phase,
            )
        });
        assert!(matches!(
            outcome,
            RequestRuleOutcome::Continue { breakpoint: true }
        ));
        assert_eq!(url, "http://local.test/canary-new");
        let mut status = 200;
        let pause = trace.measure(Phase::Response, |phase| {
            plan_response(
                &rules,
                "GET",
                &url,
                &mut status,
                &mut headers,
                &mut Vec::new(),
                phase,
            )
        });
        assert!(!pause);
        assert_eq!(status, 206);
        let trace = json!(trace);
        assert!(!trace.to_string().contains("canary"));
        assert_eq!(trace["request"]["matched"], 3);
        assert_eq!(
            trace["request"]["rows"],
            json!([
                {"line":1,"action":"block","result":"disabled"},
                {"line":2,"action":"block","result":"missed"},
                {"line":3,"action":"mapRemote","result":"matched"},
                {"line":4,"action":"mapLocal","result":"unavailable"},
                {"line":5,"action":"rewrite","result":"notApplicable"},
                {"line":6,"action":"breakpoint","result":"matched"},
            ])
        );
        assert_eq!(trace["response"]["matched"], 1);
        assert_eq!(trace["response"]["rows"][4]["result"], "matched");
        assert_eq!(trace["response"]["rows"][5]["result"], "notApplicable");
    }

    #[test]
    fn bounded_trace_keeps_late_block_and_marks_later_rules_unvisited() {
        let miss = compiled(json!({"action":"block","match":"miss","enabled":true}));
        let mut rules = vec![miss; MAX_ROWS + 3];
        rules[MAX_ROWS + 1] = compiled(json!({"action":"block","match":"hit","enabled":true}));
        let mut trace = RuleTrace::new(true, rules.len(), false);
        let outcome = trace.measure(Phase::Request, |phase| {
            plan_request(
                &rules,
                "GET",
                &mut "http://local.test/hit".to_string(),
                &mut BTreeMap::new(),
                &mut Vec::new(),
                phase,
            )
        });
        assert!(matches!(outcome, RequestRuleOutcome::Respond(_)));
        let mut data = json!(trace);
        let request = &data["request"];
        assert_eq!(request["visited"], MAX_ROWS + 2);
        assert_eq!(request["matched"], 1);
        assert_eq!(request["rows"].as_array().unwrap().len(), MAX_ROWS);
        assert_eq!(
            request["rows"][MAX_ROWS - 1],
            json!({
                "line":MAX_ROWS+2, "action":"block", "result":"matched"
            })
        );
        assert!(data["response"].is_null());

        data["request"]["rows"][0]["action"] = "canary".into();
        data["request"]["rows"]
            .as_array_mut()
            .unwrap()
            .push(json!({"extra":"canary"}));
        let imported: RuleTrace = serde_json::from_value(data).unwrap();
        assert_eq!(
            json!(imported)["request"]["rows"].as_array().unwrap().len(),
            MAX_ROWS
        );
        assert!(!json!(imported).to_string().contains("canary"));
    }
}
