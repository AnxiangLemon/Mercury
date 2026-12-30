use crate::process::process_name_by_pid;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RedirectFilter {
    pub ports: Vec<u16>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub block_quic: bool,
    pub excluded_pids: Vec<u32>,
    /// Runtime restriction derived from the bound listener, carried to the helper.
    /// Older requests omit it and retain their original dual-stack behavior.
    pub ipv4_only: bool,
}

impl RedirectFilter {
    pub fn effective_ports(&self) -> Vec<u16> {
        if self.ports.is_empty() {
            vec![80, 443, 8080]
        } else {
            self.ports.clone()
        }
    }

    /// Build the WinDivert packet filter expression.
    pub fn expression(&self, shim_port: u16) -> String {
        let port_clauses: Vec<String> = self
            .effective_ports()
            .into_iter()
            .map(|p| format!("tcp.DstPort == {p}"))
            .collect();
        let mut expr = format!(
            "(tcp and ((outbound and !loopback and ({})) or tcp.SrcPort == {}))",
            port_clauses.join(" or "),
            shim_port
        );
        if self.block_quic {
            expr.push_str(" or (udp and outbound and !loopback and udp.DstPort == 443)");
        }
        // Scope the entire expression, including the reverse arm and UDP.
        let family = if self.ipv4_only { "ip" } else { "(ip or ipv6)" };
        format!("{family} and ({expr})")
    }

    #[cfg(windows)]
    pub(super) fn socket_expression(&self) -> &'static std::ffi::CStr {
        if self.ipv4_only {
            c"ip and (tcp or udp)"
        } else {
            c"tcp or udp"
        }
    }

    pub fn is_excluded_pid(&self, pid: Option<u32>) -> bool {
        pid.is_some_and(|p| self.excluded_pids.contains(&p))
    }

    pub fn wants_pid(&self, pid: Option<u32>) -> bool {
        if self.is_excluded_pid(pid) {
            return false;
        }
        if self.include.is_empty() && self.exclude.is_empty() {
            return true;
        }
        let Some(pid) = pid else {
            return self.include.is_empty();
        };
        let name = process_name_by_pid(pid);
        if matches_process(&self.exclude, pid, &name) {
            return false;
        }
        self.include.is_empty() || matches_process(&self.include, pid, &name)
    }

    pub fn describe(&self) -> String {
        let ports: Vec<String> = self.effective_ports().iter().map(u16::to_string).collect();
        let mut text = format!("TCP {}", ports.join("/"));
        if !self.include.is_empty() {
            text.push_str(&format!("，仅 {}", self.include.join("、")));
        }
        if !self.exclude.is_empty() {
            text.push_str(&format!("，排除 {}", self.exclude.join("、")));
        }
        if self.block_quic {
            text.push_str("，已阻断 QUIC");
        }
        text
    }
}

fn matches_process(entries: &[String], pid: u32, name: &str) -> bool {
    let pid_str = pid.to_string();
    let clean_name = name
        .trim()
        .to_ascii_lowercase()
        .trim_end_matches(".exe")
        .to_owned();
    for entry in entries {
        if entry == &pid_str {
            return true;
        }
        let clean_entry = entry
            .trim()
            .to_ascii_lowercase()
            .trim_end_matches(".exe")
            .to_owned();
        if !clean_name.is_empty() && clean_name == clean_entry {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_round_trip_restricts_both_tcp_directions_and_optional_quic() {
        for block_quic in [false, true] {
            let legacy: RedirectFilter = serde_json::from_value(serde_json::json!({
                "ports": [443, 8443],
                "blockQuic": block_quic
            }))
            .unwrap();
            assert!(!legacy.ipv4_only);
            let dual = legacy.expression(8889);
            let clauses = dual.strip_prefix("(ip or ipv6) and ").unwrap();
            assert!(clauses.contains("tcp.DstPort == 8443"));
            assert!(clauses.contains("tcp.SrcPort == 8889"));
            assert_eq!(clauses.contains("udp.DstPort == 443"), block_quic);
            let only_v4 = RedirectFilter {
                ipv4_only: true,
                ..legacy
            };
            let wire = serde_json::to_value(&only_v4).unwrap();
            assert_eq!(wire["ipv4Only"], true);
            let helper: RedirectFilter = serde_json::from_value(wire).unwrap();
            assert_eq!(helper.expression(8889), format!("ip and {clauses}"));
            #[cfg(windows)]
            {
                assert_eq!(helper.socket_expression(), c"ip and (tcp or udp)");
                assert_eq!(RedirectFilter::default().socket_expression(), c"tcp or udp");
            }
        }
    }
}
