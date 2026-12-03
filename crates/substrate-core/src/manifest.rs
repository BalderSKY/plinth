use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DriftMode {
    AutoHeal,
    AlertOnly,
}

impl Default for DriftMode {
    fn default() -> Self {
        Self::AutoHeal
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftConfig {
    #[serde(default)]
    pub mode: DriftMode,
    #[serde(default = "default_cb_max")]
    pub circuit_breaker_max_heals: usize,
    #[serde(default = "default_cb_window")]
    pub circuit_breaker_window_secs: u64,
}

fn default_cb_max() -> usize {
    5
}
fn default_cb_window() -> u64 {
    10
}

impl Default for DriftConfig {
    fn default() -> Self {
        Self {
            mode: DriftMode::AutoHeal,
            circuit_breaker_max_heals: default_cb_max(),
            circuit_breaker_window_secs: default_cb_window(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    Stdio,
    Http,
    Sse,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpServerSpec {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<McpTransport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_vars: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enabled_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_tools: Vec<String>,
    #[serde(default = "default_harnesses")]
    pub harnesses: Vec<String>,
}

impl McpServerSpec {
    pub fn inferred_transport(&self) -> McpTransport {
        if let Some(t) = &self.transport {
            return t.clone();
        }
        if let Some(u) = &self.url {
            if u.ends_with("/sse") || u.contains("/sse?") {
                return McpTransport::Sse;
            }
            return McpTransport::Http;
        }
        McpTransport::Stdio
    }
}

fn default_harnesses() -> Vec<String> {
    vec![
        "claude".into(),
        "codex".into(),
        "antigravity".into(),
        "omp".into(),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RuleSpec {
    pub content: String,
    #[serde(default = "default_rule_harnesses")]
    pub harnesses: Vec<String>,
}

fn default_rule_harnesses() -> Vec<String> {
    vec!["codex".into(), "omp".into()]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HookSpec {
    pub harness: String,
    pub target_rel: String,
    pub raw_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillsSpec {
    #[serde(default = "default_skills_dir")]
    pub store_dir: String,
    #[serde(default = "default_skills_enabled")]
    pub enabled: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled: Vec<String>,
}

fn default_skills_dir() -> String {
    "~/.agents/skills".into()
}
fn default_skills_enabled() -> Vec<String> {
    vec!["*".into()]
}

impl SkillsSpec {
    /// Evaluate whether a skill name is enabled (disabled blocklist always wins over enabled allowlist).
    pub fn is_skill_enabled(&self, name: &str) -> bool {
        if self.disabled.iter().any(|d| d == name || d == "*") {
            return false;
        }
        self.enabled.iter().any(|e| {
            if e == "*" {
                true
            } else if let Some(prefix) = e.strip_suffix('*') {
                name.starts_with(prefix)
            } else {
                e == name
            }
        })
    }
}

impl Default for SkillsSpec {
    fn default() -> Self {
        Self {
            store_dir: default_skills_dir(),
            enabled: default_skills_enabled(),
            disabled: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ProfileSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills_enabled: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills_disabled: Option<Vec<String>>,
}

fn default_max_startup_tokens() -> usize {
    12_000
}
fn default_max_mcp_tools_warn() -> usize {
    100
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GuardrailsSpec {
    #[serde(default = "default_true")]
    pub block_self_modification: bool,
    #[serde(default = "default_true")]
    pub block_destructive_fs: bool,
    #[serde(default = "default_true")]
    pub block_force_push: bool,
    #[serde(default = "default_true")]
    pub block_secret_exfil: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_protected_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_blocked_patterns: Vec<String>,
}

impl Default for GuardrailsSpec {
    fn default() -> Self {
        Self {
            block_self_modification: true,
            block_destructive_fs: true,
            block_force_push: true,
            block_secret_exfil: true,
            extra_protected_paths: Vec::new(),
            extra_blocked_patterns: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvManifest {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_profile")]
    pub active_profile: String,
    #[serde(default = "default_max_startup_tokens")]
    pub max_startup_tokens: usize,
    #[serde(default = "default_max_mcp_tools_warn")]
    pub max_mcp_tools_warn: usize,
    #[serde(default)]
    pub drift: DriftConfig,
    #[serde(default)]
    pub guardrails: GuardrailsSpec,
    #[serde(default)]
    pub mcp_servers: BTreeMap<String, McpServerSpec>,
    #[serde(default)]
    pub rules: BTreeMap<String, RuleSpec>,
    #[serde(default)]
    pub hooks: BTreeMap<String, HookSpec>,
    #[serde(default)]
    pub skills: SkillsSpec,
    #[serde(default)]
    pub profiles: BTreeMap<String, ProfileSpec>,
}

fn default_version() -> u32 {
    1
}
fn default_profile() -> String {
    "default".into()
}

impl Default for EnvManifest {
    fn default() -> Self {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "default".into(),
            ProfileSpec {
                description: Some("Full development environment".into()),
                mcp_servers: None,
                rules: None,
                skills_enabled: None,
                skills_disabled: None,
            },
        );
        Self {
            version: 1,
            active_profile: "default".into(),
            max_startup_tokens: default_max_startup_tokens(),
            max_mcp_tools_warn: default_max_mcp_tools_warn(),
            drift: DriftConfig::default(),
            guardrails: GuardrailsSpec::default(),
            mcp_servers: BTreeMap::new(),
            rules: BTreeMap::new(),
            hooks: BTreeMap::new(),
            skills: SkillsSpec::default(),
            profiles,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationIssue {
    pub is_error: bool,
    pub code: String,
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationReport {
    pub valid: bool,
    pub errors: usize,
    pub warnings: usize,
    pub issues: Vec<ValidationIssue>,
}

/// Detect common plaintext API key/token patterns (I1-02).
pub fn detect_plaintext_secret(val: &str) -> Option<&'static str> {
    if val.contains("${env:") || val.contains("${secret:") {
        return None;
    }
    let prefixes = [
        ("sk-", "OpenAI/Anthropic-style key"),
        ("ghp_", "GitHub personal access token"),
        ("github_pat_", "GitHub fine-grained PAT"),
        ("xoxb-", "Slack bot token"),
        ("xoxp-", "Slack user token"),
        ("AIza", "Google API key"),
        ("AKIA", "AWS access key ID"),
        ("sbp_", "Supabase token"),
        ("Bearer ", "Raw Bearer token"),
    ];
    for (p, label) in prefixes {
        if val.starts_with(p) || (p == "Bearer " && val.contains("Bearer ") && val.len() > 20) {
            return Some(label);
        }
    }
    None
}

/// Extract `${env:VAR}` variable names referenced inside a string (I1-03).
pub fn extract_env_refs(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = input;
    while let Some(idx) = rest.find("${env:") {
        let after = &rest[idx + 6..];
        if let Some(end) = after.find('}') {
            let var = after[..end].trim();
            if !var.is_empty() {
                out.push(var.to_string());
            }
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    out
}

/// Resolve `${env:VAR}` references against current process environment.
/// Returns `(resolved_string, missing_var_names)`.
pub fn resolve_env_refs(input: &str) -> (String, Vec<String>) {
    let mut out = String::with_capacity(input.len());
    let mut missing = Vec::new();
    let mut rest = input;
    while let Some(idx) = rest.find("${env:") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + 6..];
        if let Some(end) = after.find('}') {
            let var = after[..end].trim();
            match std::env::var(var) {
                Ok(val) => out.push_str(&val),
                Err(_) => {
                    missing.push(var.to_string());
                    out.push_str(&format!("${{env:{}}}", var));
                }
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[idx..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    (out, missing)
}

impl EnvManifest {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read manifest at {}", path.display()))?;
        let manifest: Self = toml::from_str(&raw)
            .with_context(|| format!("failed to parse TOML manifest at {}", path.display()))?;
        Ok(manifest)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = toml::to_string_pretty(self)?;
        std::fs::write(path, body)?;
        Ok(())
    }

    /// Returns a filtered view of this manifest for the active (or specified) profile.
    pub fn resolved(&self, profile_override: Option<&str>) -> Self {
        let prof_name = profile_override.unwrap_or(&self.active_profile);
        let Some(prof) = self.profiles.get(prof_name) else {
            return self.clone();
        };
        let mut out = self.clone();
        out.active_profile = prof_name.to_string();
        if let Some(allowed_mcp) = &prof.mcp_servers {
            out.mcp_servers.retain(|k, _| allowed_mcp.contains(k));
        }
        if let Some(allowed_rules) = &prof.rules {
            out.rules.retain(|k, _| allowed_rules.contains(k));
        }
        if let Some(se) = &prof.skills_enabled {
            out.skills.enabled = se.clone();
        }
        if let Some(sd) = &prof.skills_disabled {
            out.skills.disabled = sd.clone();
        }
        out
    }

    /// Strict pre-flight validation of manifest schema, secrets, hooks JSON, and env refs (I1-12).
    pub fn validate(&self) -> ValidationReport {
        let mut issues = Vec::new();
        if self.version == 0 {
            issues.push(ValidationIssue {
                is_error: true,
                code: "invalid_version".into(),
                path: "version".into(),
                message: "manifest version must be >= 1".into(),
            });
        }
        for (name, spec) in &self.mcp_servers {
            let has_cmd = spec.command.as_ref().map(|s| !s.trim().is_empty()).unwrap_or(false);
            let has_url = spec.url.as_ref().map(|s| !s.trim().is_empty()).unwrap_or(false);
            if !has_cmd && !has_url {
                issues.push(ValidationIssue {
                    is_error: true,
                    code: "mcp_missing_endpoint".into(),
                    path: format!("mcp_servers.{}", name),
                    message: "MCP server must define either `command` or `url`".into(),
                });
            }
            if has_cmd && has_url {
                issues.push(ValidationIssue {
                    is_error: true,
                    code: "mcp_ambiguous_endpoint".into(),
                    path: format!("mcp_servers.{}", name),
                    message: "MCP server cannot set both `command` and `url`".into(),
                });
            }
            if spec.harnesses.is_empty() {
                issues.push(ValidationIssue {
                    is_error: false,
                    code: "mcp_no_harnesses".into(),
                    path: format!("mcp_servers.{}.harnesses", name),
                    message: "MCP server targets 0 harnesses".into(),
                });
            }
            // Check plaintext secrets in env & headers
            for (k, v) in &spec.env {
                if let Some(kind) = detect_plaintext_secret(v) {
                    issues.push(ValidationIssue {
                        is_error: false,
                        code: "plaintext_secret".into(),
                        path: format!("mcp_servers.{}.env.{}", name, k),
                        message: format!("Plaintext {} detected; prefer `${{env:{}}}`", kind, k),
                    });
                }
            }
            for (k, v) in &spec.headers {
                if let Some(kind) = detect_plaintext_secret(v) {
                    issues.push(ValidationIssue {
                        is_error: false,
                        code: "plaintext_secret".into(),
                        path: format!("mcp_servers.{}.headers.{}", name, k),
                        message: format!("Plaintext {} in HTTP header; prefer `${{env:...}}`", kind),
                    });
                }
            }
            // Check foreign Claude var leaking into non-Claude harnesses (I1-05)
            let targets_non_claude = spec.harnesses.iter().any(|h| h != "claude");
            if targets_non_claude {
                let joined = format!(
                    "{} {}",
                    spec.command.as_deref().unwrap_or(""),
                    spec.args.join(" ")
                );
                if joined.contains("${CLAUDE_PLUGIN_ROOT}") || joined.contains("$CLAUDE_PLUGIN_ROOT") {
                    issues.push(ValidationIssue {
                        is_error: false,
                        code: "foreign_var_leak".into(),
                        path: format!("mcp_servers.{}", name),
                        message: "Contains `${CLAUDE_PLUGIN_ROOT}` while targeting non-Claude harnesses (breaks Codex handshake)".into(),
                    });
                }
            }
        }
        for (name, hook) in &self.hooks {
            if serde_json::from_str::<serde_json::Value>(&hook.raw_json).is_err() {
                issues.push(ValidationIssue {
                    is_error: true,
                    code: "invalid_hook_json".into(),
                    path: format!("hooks.{}.raw_json", name),
                    message: "Hook raw_json is not valid JSON".into(),
                });
            }
        }
        let errors = issues.iter().filter(|i| i.is_error).count();
        let warnings = issues.len() - errors;
        ValidationReport {
            valid: errors == 0,
            errors,
            warnings,
            issues,
        }
    }

    pub fn sha256(&self) -> String {
        use sha2::{Digest, Sha256};
        let s = toml::to_string(self).unwrap_or_default();
        hex::encode(Sha256::digest(s.as_bytes()))
    }
}
