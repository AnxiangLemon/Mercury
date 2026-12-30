use crate::settings::host_matches;
use mercury_core::{Context, atomic_write};
use parking_lot::RwLock;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;

pub const CONFIG_SUBDIR: &str = "dissectors";
pub const CONFIG_SUFFIX: &str = ".dissector.json";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MatchRule {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<String>,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub priority: i32,
    pub protocol: Vec<String>,
    pub dst_port: Vec<String>,
    pub process: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub method: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub host: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub host_suffix: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub path_prefix: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub path_contains: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path_regex: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub url_contains: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub content_type: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct HttpConfig {
    pub url: String,
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DissectorConfig {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub transport: String,
    pub http: Option<HttpConfig>,
    pub timeout_ms: i32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub history_order: String,
    pub r#match: MatchRule,
}

pub struct HttpMatchInput<'a> {
    pub protocol: &'a str,
    pub method: &'a str,
    pub host: &'a str,
    pub path: &'a str,
    pub url: &'a str,
    pub content_type: &'a str,
    pub app_name: &'a str,
}

impl DissectorConfig {
    pub fn supports_binding(&self, binding: &str) -> bool {
        if self.r#match.bindings.is_empty() {
            return binding == "tcp-stream";
        }
        self.r#match
            .bindings
            .iter()
            .any(|b| b.eq_ignore_ascii_case(binding))
    }

    pub fn matches_http(&self, binding: &str, input: &HttpMatchInput<'_>) -> bool {
        if !self.enabled || !self.supports_binding(binding) {
            return false;
        }
        let m = &self.r#match;
        if !m.protocol.is_empty()
            && !m
                .protocol
                .iter()
                .any(|p| p.eq_ignore_ascii_case(input.protocol))
        {
            return false;
        }
        if !m.method.is_empty()
            && !m
                .method
                .iter()
                .any(|v| v.eq_ignore_ascii_case(input.method))
        {
            return false;
        }
        if !m.host.is_empty() && !m.host.iter().any(|p| host_matches(p, input.host)) {
            return false;
        }
        if !m.host_suffix.is_empty() {
            let h = crate::settings::strip_port(input.host);
            let ok = m.host_suffix.iter().any(|suf| {
                let s = suf.trim().to_ascii_lowercase();
                if let Some(bare) = s.strip_prefix('.') {
                    h == bare || h.ends_with(&s)
                } else {
                    h.ends_with(&s)
                }
            });
            if !ok {
                return false;
            }
        }
        if !m.path_prefix.is_empty() && !m.path_prefix.iter().any(|p| input.path.starts_with(p)) {
            return false;
        }
        if !m.path_contains.is_empty() && !m.path_contains.iter().any(|p| input.path.contains(p)) {
            return false;
        }
        if !m.path_regex.trim().is_empty() {
            let Ok(re) = Regex::new(m.path_regex.trim()) else {
                return false;
            };
            if !re.is_match(input.path) {
                return false;
            }
        }
        if !m.url_contains.is_empty() && !m.url_contains.iter().any(|p| input.url.contains(p)) {
            return false;
        }
        if !m.content_type.is_empty() {
            let ct = input.content_type.to_ascii_lowercase();
            if !m
                .content_type
                .iter()
                .any(|p| ct.contains(&p.to_ascii_lowercase()))
            {
                return false;
            }
        }
        if !m.process.is_empty() {
            let app = input.app_name.to_ascii_lowercase();
            if !m
                .process
                .iter()
                .any(|p| app.contains(&p.to_ascii_lowercase()))
            {
                return false;
            }
        }
        true
    }
}

pub struct DissectorStore {
    dir: PathBuf,
    items: RwLock<HashMap<String, DissectorConfig>>,
}

impl DissectorStore {
    pub fn new(ctx: &Context) -> Self {
        Self {
            dir: ctx.data_dir.join(CONFIG_SUBDIR),
            items: RwLock::new(HashMap::new()),
        }
    }

    pub fn dir(&self) -> &PathBuf {
        &self.dir
    }

    pub fn load(&self) -> Result<(), String> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.items.write().clear();
                return Ok(());
            }
            Err(e) => return Err(format!("读取解析器目录失败: {e}")),
        };
        let mut next = HashMap::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(CONFIG_SUFFIX) {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(&path)
                && let Ok(mut cfg) = serde_json::from_str::<DissectorConfig>(&raw)
            {
                if cfg.id.trim().is_empty() {
                    cfg.id = name.trim_end_matches(CONFIG_SUFFIX).to_owned();
                }
                if cfg.transport.is_empty() {
                    cfg.transport = "http".into();
                }
                if cfg.timeout_ms <= 0 {
                    cfg.timeout_ms = 5000;
                }
                next.insert(cfg.id.clone(), cfg);
            }
        }
        *self.items.write() = next;
        Ok(())
    }

    pub fn list(&self) -> Vec<DissectorConfig> {
        let mut out: Vec<DissectorConfig> = self.items.read().values().cloned().collect();
        out.sort_by(|a, b| {
            b.r#match
                .priority
                .cmp(&a.r#match.priority)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    pub fn get(&self, id: &str) -> Option<DissectorConfig> {
        self.items.read().get(id).cloned()
    }

    pub fn save(&self, mut cfg: DissectorConfig) -> Result<(), String> {
        cfg.id = cfg.id.trim().to_owned();
        if cfg.id.is_empty() || cfg.id.contains(['/', '\\', '.', ':', '*']) {
            return Err("解析器 ID 无效（仅允许字母、数字、连字符和下划线）".into());
        }
        if cfg.name.trim().is_empty() {
            cfg.name = cfg.id.clone();
        }
        if cfg.transport.is_empty() {
            cfg.transport = "http".into();
        }
        if cfg.timeout_ms <= 0 {
            cfg.timeout_ms = 5000;
        }
        let url = cfg.http.as_ref().map(|h| h.url.trim()).unwrap_or("");
        if url.is_empty() {
            return Err("解析器 HTTP URL 不能为空".into());
        }
        let _ = url::Url::parse(url).map_err(|_| "解析器 HTTP URL 格式无效".to_owned())?;
        if !cfg.r#match.path_regex.trim().is_empty() {
            Regex::new(cfg.r#match.path_regex.trim())
                .map_err(|e| format!("pathRegex 无效: {e}"))?;
        }

        fs::create_dir_all(&self.dir).map_err(|e| format!("创建解析器目录失败: {e}"))?;
        let file = self.dir.join(format!("{}{CONFIG_SUFFIX}", cfg.id));
        let bytes =
            serde_json::to_vec_pretty(&cfg).map_err(|e| format!("序列化解析器配置失败: {e}"))?;
        atomic_write(&file, &bytes)?;
        self.items.write().insert(cfg.id.clone(), cfg);
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("解析器 ID 不能为空".into());
        }
        let file = self.dir.join(format!("{id}{CONFIG_SUFFIX}"));
        if file.is_file() {
            fs::remove_file(&file).map_err(|e| format!("删除解析器配置失败: {e}"))?;
        }
        self.items.write().remove(id);
        Ok(())
    }
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}
