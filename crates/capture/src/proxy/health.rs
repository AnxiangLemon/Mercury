use super::CaptureManager;
use crate::redir::GlobalRedirectManager;
use crate::settings::{ActiveSettings, is_loopback_host};
use crate::types::MAX_CAPTURE_SESSIONS;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

impl CaptureManager {
    /// Read-only snapshot. Never return URLs, proxy strings, file paths, process
    /// names, certificates or arbitrary diagnostic messages across this bridge.
    pub(crate) fn health(
        &self,
        configured_port: Option<u16>,
        redir: &GlobalRedirectManager,
    ) -> Value {
        let status = self.status();
        let port = if status.running {
            Some(status.port)
        } else {
            configured_port
        };
        let active = self.active_settings();
        let settings = &active.settings;
        let ssl = &settings.ssl;
        let cert = if self.isolated {
            None
        } else {
            crate::cert::existing_cert_status()
        };
        let redirect = (!self.isolated).then(|| redir.status(status.running, status.port));
        // An empty process name is ambiguous (including lack of access). Do
        // not infer that the address is available or attempt to bind to it.
        let listener_detected = !self.isolated
            && !status.running
            && port.is_some_and(|p| !crate::process::listener_process(p).is_empty());
        let self_loop = active.upstream.as_ref().is_some_and(|url| {
            port.is_some()
                && url.port_or_known_default() == port
                && url.host_str().is_some_and(is_loopback_host)
        });
        let process_key = |entry: &String| {
            entry
                .to_ascii_lowercase()
                .trim_end_matches(".exe")
                .to_owned()
        };
        let excluded: HashSet<_> = settings
            .redirect
            .exclude_processes
            .iter()
            .map(process_key)
            .collect();
        let overlaps = settings
            .redirect
            .include_processes
            .iter()
            .map(process_key)
            .filter(|entry| excluded.contains(entry))
            .count();

        json!({
            "running": status.running,
            "draining": status.draining,
            "port": port,
            "listenerDetected": listener_detected,
            "systemProxyState": status.system_proxy_state,
            "pacDetected": (!self.isolated).then(|| self.sysproxy.pac_enabled()).flatten(),
            "winHttpSyncLimited": status.win_http_sync_limited,
            "transparentMode": status.transparent_mode,
            "elevated": (!self.isolated).then(crate::process::is_elevated),
            "helperConnected": redirect.as_ref().map(|r| r.helper_connected),
            "shimRunning": redirect.as_ref().map(|r| r.shim_running),
            "windivertReady": redirect.as_ref().map(|r| r.windivert_ready),
            "processOverlaps": overlaps,
            "mitmEnabled": status.mitm_enabled,
            "certExists": cert.as_ref().map(|c| c.exists),
            "certInstalled": cert.as_ref().map(|c| c.installed),
            "sslIncludeOnly": ssl.mode == "include",
            "sslPatterns": if ssl.mode == "include" { ssl.include.len() } else { ssl.exclude.len() },
            "sslBypassAll": ssl.mode != "include" && ssl.exclude.iter().any(|p| p == "*"),
            "autoBypassed": self.auto_pinned_hosts.read().len(),
            "upstreamEnabled": active.upstream.is_some(),
            "upstreamBypass": settings.upstream.bypass.len(),
            "upstreamBypassAll": settings.upstream.bypass.iter().any(|p| p == "*"),
            "upstreamSelfLoop": self_loop,
            "rulesEnabled": settings.rules_enabled,
            "enabledRuleCount": active.rules.iter().filter(|r| r.rule.enabled).count(),
            "ruleConflict": first_rule_conflict(&active),
            "requestCount": status.request_count,
            "lastRequestAt": self.last_request.read().latest_at,
            "storeBytes": status.store_bytes,
            "storeLimit": status.store_limit,
            "storeFull": status.store_full,
            "persistBodies": status.persist_bodies,
            "historyCount": self.store.session_count(),
            "historyLimit": self.store.get_history_limit().ok(),
            "sessionLimit": MAX_CAPTURE_SESSIONS,
            "historyError": !self.store.history_load_error().is_empty(),
        })
    }
}

// Only report provable request-phase conflicts. A file mapping can fall
// through, and an intervening URL edit can change a later rule's input.
fn first_rule_conflict(active: &ActiveSettings) -> Option<[usize; 2]> {
    if !active.settings.rules_enabled {
        return None;
    }
    let mut terminal: HashMap<_, HashMap<String, usize>> = HashMap::new();
    for (index, compiled) in active.rules.iter().enumerate() {
        let rule = &compiled.rule;
        if !rule.enabled {
            continue;
        }
        let action = rule.action.as_str();
        let changes_url = action == "mapRemote"
            || (action == "rewrite" && rule.edits.iter().any(|edit| edit.target == "url"));
        if matches!(action, "block" | "mapLocal")
            || changes_url
            || (action == "breakpoint" && rule.on_request)
            || (action == "rewrite" && rule.edits.iter().any(|e| e.target.starts_with("request")))
        {
            let pattern = if rule.regex {
                rule.match_expr.clone()
            } else {
                rule.match_expr.to_ascii_lowercase()
            };
            let methods = terminal.entry((rule.regex, pattern)).or_default();
            let method = rule.method.to_ascii_uppercase();
            if let Some(&earlier) = methods.get("").or_else(|| methods.get(&method)) {
                return Some([earlier, index + 1]);
            }
            if action == "block" || (action == "mapLocal" && rule.file.trim().is_empty()) {
                methods.insert(method, index + 1);
            }
        }
        if changes_url {
            terminal.clear();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Rule;
    use crate::settings::{SniffSettings, compile_settings};
    use crate::types::CaptureRequest;
    use crate::{CaptureService, Context};

    fn rule(action: &str) -> Rule {
        Rule {
            enabled: true,
            action: action.into(),
            match_expr: "secret.invalid".into(),
            ..Rule::default()
        }
    }

    #[test]
    fn only_unreachable_request_rules_are_flagged() {
        let check = |rules| {
            let active = compile_settings(SniffSettings {
                rules,
                ..Default::default()
            })
            .unwrap();
            first_rule_conflict(&active)
        };
        let block = rule("block");
        let local = Rule {
            method: "GET".into(),
            ..rule("mapLocal")
        };
        assert_eq!(check(vec![block.clone(), local.clone()]), Some([1, 2]));
        assert_eq!(check(vec![local.clone(), block.clone()]), None);
        for prior in [
            Rule {
                enabled: false,
                ..block.clone()
            },
            Rule {
                method: "POST".into(),
                ..block.clone()
            },
            Rule {
                regex: true,
                ..block.clone()
            },
            Rule {
                file: "secret-file".into(),
                ..local.clone()
            },
        ] {
            assert_eq!(check(vec![prior, local.clone()]), None);
        }
        let response = Rule {
            on_response: true,
            ..rule("breakpoint")
        };
        assert_eq!(check(vec![block.clone(), response]), None);
        let mapping = Rule {
            target: "elsewhere".into(),
            match_expr: "another".into(),
            ..rule("mapRemote")
        };
        assert_eq!(check(vec![block, mapping, local]), None);
    }

    #[tokio::test]
    async fn health_is_read_only_redacted_and_tracks_live_requests_across_refreshes() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = CaptureService::isolated(Context::new(tmp.path().to_owned()));
        let mut settings = SniffSettings::default();
        settings.upstream.enabled = true;
        settings.upstream.url = "http://user:secret@localhost:8081".into();
        settings.redirect.include_processes = vec!["secret.exe".into()];
        settings.redirect.exclude_processes = vec!["SECRET".into()];
        settings.rules = vec![rule("block"), rule("mapLocal")];
        svc.proxy.save_settings(settings.clone()).unwrap();
        let args = [json!(8081)];
        let stopped = svc.dispatch("GetCaptureHealth", &args).await.unwrap();
        assert_eq!(stopped["port"], 8081);
        assert_eq!(stopped["upstreamSelfLoop"], true);
        assert_eq!(stopped["processOverlaps"], 1);
        assert_eq!(stopped["ruleConflict"], json!([1, 2]));
        assert_eq!(stopped["historyCount"], 0);
        for key in [
            "certInstalled",
            "helperConnected",
            "elevated",
            "lastRequestAt",
        ] {
            assert!(stopped[key].is_null());
        }
        assert!(!stopped.to_string().contains("secret"));
        assert!(!tmp.path().join("certs").exists());
        settings.rules_enabled = false;
        svc.proxy.save_settings(settings).unwrap();
        let now = chrono::Utc::now();
        for (id, timestamp) in [("new", now), ("old", now - chrono::Duration::seconds(2))] {
            assert!(
                svc.proxy
                    .record_capture(CaptureRequest {
                        id: id.into(),
                        timestamp,
                        url: format!("https://secret.invalid/{id}"),
                        ..Default::default()
                    })
                    .await
            );
        }
        let before = svc.proxy.status();
        let report = svc
            .dispatch("GetCaptureHealth", &[json!(8082)])
            .await
            .unwrap();
        assert_eq!(report["requestCount"], 2);
        assert_eq!(report["historyCount"], 2);
        assert_eq!(report["lastRequestAt"], json!(now));
        assert_eq!(report["upstreamSelfLoop"], false);
        assert!(report["ruleConflict"].is_null());
        assert!(!report.to_string().contains("secret"));
        assert!(before.last_request.ends_with("/old"));
        assert_eq!(svc.proxy.status().revision, before.revision);
        assert_eq!(svc.proxy.status().last_request, before.last_request);
    }
}
