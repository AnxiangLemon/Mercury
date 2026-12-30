use crate::rules::{CompiledRule, Rule, compile_rule};
use mercury_core::{Context, atomic_write};
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::IpAddr;
use url::Url;

pub const SNIFF_SETTINGS_FILE: &str = "sniff_settings.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SniffSettings {
    pub upstream: UpstreamSettings,
    pub ssl: SslSettings,
    pub redirect: RedirectSettings,
    pub rules_enabled: bool,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct UpstreamSettings {
    pub enabled: bool,
    pub url: String,
    pub bypass: Vec<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SslSettings {
    pub mode: String, // "exclude" | "include"
    pub exclude: Vec<String>,
    pub include: Vec<String>,
    #[serde(default = "default_true")]
    pub auto_bypass_pinning: bool,
    /// Optional public CA certificates, scoped to this capture service.
    pub upstream_ca_pem: String,
}

impl Default for SslSettings {
    fn default() -> Self {
        Self {
            mode: "exclude".into(),
            include: Vec::new(),
            exclude: vec![
                "*.weixin.qq.com".into(),
                "*.wechat.com".into(),
                "*.wx.qq.com".into(),
                "*.servicewechat.com".into(),
                "*.weixinbridge.com".into(),
                "*.qpic.cn".into(),
                "*.qlogo.cn".into(),
                "*weixin*qq.com".into(),
            ],
            auto_bypass_pinning: true,
            upstream_ca_pem: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RedirectSettings {
    pub ports: Vec<u16>,
    pub include_processes: Vec<String>,
    pub exclude_processes: Vec<String>,
    #[serde(default = "default_true")]
    pub block_quic: bool,
}

impl Default for RedirectSettings {
    fn default() -> Self {
        Self {
            ports: vec![80, 443, 8080],
            include_processes: Vec::new(),
            exclude_processes: Vec::new(),
            block_quic: true,
        }
    }
}

impl Default for SniffSettings {
    fn default() -> Self {
        Self {
            upstream: UpstreamSettings {
                enabled: false,
                url: String::new(),
                bypass: vec![
                    "localhost".into(),
                    "127.*".into(),
                    "10.*".into(),
                    "192.168.*".into(),
                ],
            },
            ssl: SslSettings::default(),
            redirect: RedirectSettings::default(),
            rules_enabled: true,
            rules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ActiveSettings {
    pub settings: SniffSettings,
    pub upstream: Option<Url>,
    pub rules: Vec<CompiledRule>,
}

impl Default for ActiveSettings {
    fn default() -> Self {
        compile_settings(SniffSettings::default()).expect("default settings valid")
    }
}

impl SniffSettings {
    pub fn bypass_host(&self, raw_host: &str) -> Self {
        let host = strip_port(raw_host);
        let mut next = self.clone();
        if next.ssl.decrypts(&host) {
            if next.ssl.mode == "include" {
                next.ssl.include.retain(|p| !host_matches(p, &host));
            } else if !next
                .ssl
                .exclude
                .iter()
                .any(|p| p.eq_ignore_ascii_case(&host))
            {
                next.ssl.exclude.push(host);
            }
        }
        next
    }
}

impl SslSettings {
    pub fn decrypts(&self, host: &str) -> bool {
        if self.mode == "include" {
            self.include.iter().any(|p| host_matches(p, host))
        } else {
            !self.exclude.iter().any(|p| host_matches(p, host))
        }
    }
}

impl ActiveSettings {
    pub fn should_decrypt(&self, host: &str) -> bool {
        self.settings.ssl.decrypts(host)
    }

    pub fn upstream_for(&self, host: &str, self_port: u16) -> Option<&Url> {
        let upstream = self.upstream.as_ref()?;
        let clean = strip_port(host);
        if is_loopback_host(&clean) {
            return None;
        }
        // Prevent self-loop
        if upstream.port_or_known_default() == Some(self_port)
            && upstream.host_str().is_some_and(is_loopback_host)
        {
            return None;
        }
        if self
            .settings
            .upstream
            .bypass
            .iter()
            .any(|p| host_matches(p, &clean))
        {
            return None;
        }
        Some(upstream)
    }
}

pub fn strip_port(raw: &str) -> String {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix('[') {
        rest.split(']').next().unwrap_or(s).to_ascii_lowercase()
    } else if let Some((h, p)) = s.rsplit_once(':')
        && !h.contains(':')
        && p.chars().all(|c| c.is_ascii_digit())
    {
        h.to_ascii_lowercase()
    } else {
        s.to_ascii_lowercase()
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    let h = strip_port(host);
    if h == "localhost" {
        return true;
    }
    h.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

pub fn host_matches(pattern: &str, host: &str) -> bool {
    let host = strip_port(host);
    let pat = pattern.trim().to_ascii_lowercase();
    if pat.is_empty() || host.is_empty() {
        return false;
    }
    if let Some(rest) = pat.strip_prefix("*.")
        && host == rest
    {
        return true;
    }
    glob_match(&pat, &host)
}

pub fn glob_match(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let Some(mut rest) = text.strip_prefix(parts[0]) else {
        return false;
    };
    for part in &parts[1..parts.len() - 1] {
        let Some(pos) = rest.find(part) else {
            return false;
        };
        rest = &rest[pos + part.len()..];
    }
    rest.ends_with(parts[parts.len() - 1])
}

fn clean_list(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() && !out.iter().any(|x| x == trimmed) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

pub fn compile_settings(mut s: SniffSettings) -> Result<ActiveSettings, String> {
    if s.ssl.mode != "include" {
        s.ssl.mode = "exclude".into();
    }
    s.upstream.bypass = clean_list(s.upstream.bypass);
    s.ssl.exclude = clean_list(s.ssl.exclude);
    s.ssl.include = clean_list(s.ssl.include);
    s.redirect.include_processes = clean_list(s.redirect.include_processes);
    s.redirect.exclude_processes = clean_list(s.redirect.exclude_processes);

    if s.redirect.ports.is_empty() {
        s.redirect.ports = vec![80, 443, 8080];
    }
    s.redirect.ports.sort_unstable();
    s.redirect.ports.dedup();
    if s.redirect.ports.len() > 64 {
        return Err("透明捕获端口最多 64 个".into());
    }
    if s.redirect.ports.contains(&0) {
        return Err("端口不能为 0".into());
    }

    let upstream = if s.upstream.enabled {
        let raw = s.upstream.url.trim();
        if raw.is_empty() {
            return Err("请填写上游代理地址".into());
        }
        let with_scheme = if raw.contains("://") {
            raw.to_owned()
        } else {
            format!("http://{raw}")
        };
        let parsed = Url::parse(&with_scheme).map_err(|_| "上游代理地址无效".to_owned())?;
        if !matches!(parsed.scheme(), "http" | "https" | "socks5" | "socks5h") || !parsed.has_host()
        {
            return Err("上游代理仅支持 http://、https:// 或 socks5://".into());
        }
        Some(parsed)
    } else {
        None
    };

    let mut rules = Vec::with_capacity(s.rules.len());
    for (idx, rule) in s.rules.iter().enumerate() {
        let compiled = compile_rule(rule.clone())
            .map_err(|e| format!("规则 {}「{}」: {e}", idx + 1, rule.name))?;
        rules.push(compiled);
    }

    Ok(ActiveSettings {
        settings: s,
        upstream,
        rules,
    })
}

pub fn load_settings(ctx: &Context) -> Result<ActiveSettings, String> {
    let path = ctx.data_dir.join(SNIFF_SETTINGS_FILE);
    let raw = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ActiveSettings::default());
        }
        Err(e) => return Err(format!("读取抓包设置失败：{e}")),
    };
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Ok(ActiveSettings::default());
    }
    let parsed: SniffSettings =
        serde_json::from_str(trimmed).map_err(|e| format!("抓包设置无效：{e}"))?;
    compile_settings(parsed)
}

pub fn save_settings(ctx: &Context, settings: &SniffSettings) -> Result<(), String> {
    let path = ctx.data_dir.join(SNIFF_SETTINGS_FILE);
    let bytes =
        serde_json::to_vec_pretty(settings).map_err(|e| format!("序列化抓包设置失败：{e}"))?;
    atomic_write(&path, &bytes)
}
