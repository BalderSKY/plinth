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
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconcile_interval_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_harness_mode: BTreeMap<String, DriftMode>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_path_mode: BTreeMap<String, DriftMode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowlist_paths: Vec<String>,
}

fn default_cb_max() -> usize {
    5
}
fn default_cb_window() -> u64 {
    10
}
fn default_debounce_ms() -> u64 {
    25
}

impl DriftConfig {
    /// Deterministic tiered policy precedence (I8-04):
    /// allowlist_paths -> None (exempt) | per_path_mode | per_harness_mode | global mode.
    pub fn effective_mode(&self, harness: &str, target_path: &str) -> Option<DriftMode> {
        if self
            .allowlist_paths
            .iter()
            .any(|pat| !pat.is_empty() && (target_path == pat || target_path.ends_with(pat)))
        {
            return None;
        }
        for (k, m) in &self.per_path_mode {
            if target_path == k || target_path.ends_with(k) {
                return Some(m.clone());
            }
        }
        if let Some(m) = self.per_harness_mode.get(harness) {
            return Some(m.clone());
        }
        Some(self.mode.clone())
    }
}

impl Default for DriftConfig {
    fn default() -> Self {
        Self {
            mode: DriftMode::AutoHeal,
            circuit_breaker_max_heals: default_cb_max(),
            circuit_breaker_window_secs: default_cb_window(),
            debounce_ms: default_debounce_ms(),
            reconcile_interval_secs: None,
            per_harness_mode: BTreeMap::new(),
            per_path_mode: BTreeMap::new(),
            allowlist_paths: Vec::new(),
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProfileSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends: Option<String>,
    #[serde(default = "default_true")]
    pub inherit_global_mcp: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_add: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_remove: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules_add: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules_remove: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills_enabled: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills_disabled: Option<Vec<String>>,
}

impl Default for ProfileSpec {
    fn default() -> Self {
        Self {
            description: None,
            extends: None,
            inherit_global_mcp: true,
            mcp_servers: None,
            mcp_add: Vec::new(),
            mcp_remove: Vec::new(),
            rules: None,
            rules_add: Vec::new(),
            rules_remove: Vec::new(),
            skills_enabled: None,
            skills_disabled: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct WorkspaceRule {
    pub path_prefix: String,
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_remote_contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub aoci: bool,
    #[serde(default)]
    pub hooks: bool,
    #[serde(default)]
    pub project_mcp: bool,
    #[serde(default)]
    pub docs_scaffold: bool,
    #[serde(default)]
    pub matt: bool,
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentApiMode {
    DirectApply,
    ProposeOnly,
}

impl Default for AgentApiMode {
    fn default() -> Self {
        Self::DirectApply
    }
}

fn default_protected_mcps() -> Vec<String> {
    vec!["plinth".into()]
}

fn default_lease_scope() -> String {
    "read_only".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentApiSpec {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub mode: AgentApiMode,
    #[serde(default = "default_protected_mcps")]
    pub protected_mcps: Vec<String>,
    /// Even in `direct_apply` mode, unpinned external packages must be downgraded to human-approval proposals.
    #[serde(default = "default_true")]
    pub require_human_approval_for_unpinned: bool,
    /// Forbid agents from escalating lease scope to `write`, mounting privileged host paths, or mutating protected MCPs.
    #[serde(default = "default_true")]
    pub forbid_self_privilege_escalation: bool,
    /// Default least-privilege scope for ephemeral session leases (`read_only` or `write`).
    #[serde(default = "default_lease_scope")]
    pub default_lease_scope: String,
}

impl Default for AgentApiSpec {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: AgentApiMode::DirectApply,
            protected_mcps: default_protected_mcps(),
            require_human_approval_for_unpinned: true,
            forbid_self_privilege_escalation: true,
            default_lease_scope: default_lease_scope(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MarketSourceKind {
    Builtin,
    HttpJson,
    LocalDir,
    GitRepo,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarketSourceSpec {
    pub id: String,
    pub name: String,
    pub kind: MarketSourceKind,
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GatewaySpec {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hotbar: Vec<String>,
    #[serde(default = "default_lease_ttl_secs")]
    pub default_lease_ttl_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    /// Keep top-level MCP `tools/list` immutable mid-session (suppress `notifications/tools/list_changed`)
    /// so LLM prompt KV-Cache prefixes are never invalidated. Dynamic tools remain callable via
    /// `plinth_tool_search` and `plinth_tool_invoke` in the conversation tail.
    #[serde(default = "default_true")]
    pub prefix_stable_mode: bool,
}

fn default_lease_ttl_secs() -> u64 {
    1800
}

impl Default for GatewaySpec {
    fn default() -> Self {
        Self {
            enabled: false,
            hotbar: Vec::new(),
            default_lease_ttl_secs: default_lease_ttl_secs(),
            binary_path: None,
            prefix_stable_mode: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BudgetSpec {
    #[serde(default = "default_max_startup_tokens")]
    pub max_startup_tokens: usize,
    #[serde(default = "default_max_mcp_tools_warn")]
    pub max_mcp_tools_warn: usize,
}

impl Default for BudgetSpec {
    fn default() -> Self {
        Self {
            max_startup_tokens: default_max_startup_tokens(),
            max_mcp_tools_warn: default_max_mcp_tools_warn(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentSpec {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub mode: AgentApiMode,
    #[serde(default = "default_protected_mcps")]
    pub protected_mcps: Vec<String>,
    #[serde(default = "default_true")]
    pub require_human_approval_for_unpinned: bool,
    #[serde(default = "default_true")]
    pub forbid_self_privilege_escalation: bool,
    #[serde(default = "default_lease_scope")]
    pub default_lease_scope: String,
    #[serde(default)]
    pub gateway_enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<String>,
    #[serde(default = "default_lease_ttl_secs")]
    pub default_lease_ttl_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    #[serde(default = "default_true")]
    pub prefix_stable_mode: bool,
}

impl Default for AgentSpec {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: AgentApiMode::DirectApply,
            protected_mcps: default_protected_mcps(),
            require_human_approval_for_unpinned: true,
            forbid_self_privilege_escalation: true,
            default_lease_scope: default_lease_scope(),
            gateway_enabled: false,
            pinned: Vec::new(),
            default_lease_ttl_secs: default_lease_ttl_secs(),
            binary_path: None,
            prefix_stable_mode: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvManifest {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_profile")]
    pub active_profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<BudgetSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentSpec>,
    #[serde(default = "default_max_startup_tokens")]
    pub max_startup_tokens: usize,
    #[serde(default = "default_max_mcp_tools_warn")]
    pub max_mcp_tools_warn: usize,
    #[serde(default)]
    pub drift: DriftConfig,
    #[serde(default)]
    pub guardrails: GuardrailsSpec,
    #[serde(default)]
    pub agent_api: AgentApiSpec,
    #[serde(default)]
    pub gateway: GatewaySpec,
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workspaces: BTreeMap<String, WorkspaceRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub market_sources: Vec<MarketSourceSpec>,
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
                ..Default::default()
            },
        );
        Self {
            version: 1,
            active_profile: "default".into(),
            budget: None,
            agent: None,
            max_startup_tokens: default_max_startup_tokens(),
            max_mcp_tools_warn: default_max_mcp_tools_warn(),
            drift: DriftConfig::default(),
            guardrails: GuardrailsSpec::default(),
            agent_api: AgentApiSpec::default(),
            gateway: GatewaySpec::default(),
            mcp_servers: BTreeMap::new(),
            rules: BTreeMap::new(),
            hooks: BTreeMap::new(),
            skills: SkillsSpec::default(),
            profiles,
            workspaces: BTreeMap::new(),
            market_sources: Vec::new(),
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
    /// Normalize v1.0 grouped `[budget]` and `[agent]` tables into runtime fields.
    pub fn normalize_v1_groups(&mut self) {
        if let Some(b) = &self.budget {
            self.max_startup_tokens = b.max_startup_tokens;
            self.max_mcp_tools_warn = b.max_mcp_tools_warn;
        }
        if let Some(a) = &self.agent {
            self.agent_api.enabled = a.enabled;
            self.agent_api.mode = a.mode.clone();
            self.agent_api.protected_mcps = a.protected_mcps.clone();
            self.agent_api.require_human_approval_for_unpinned =
                a.require_human_approval_for_unpinned;
            self.agent_api.forbid_self_privilege_escalation = a.forbid_self_privilege_escalation;
            self.agent_api.default_lease_scope = a.default_lease_scope.clone();
            self.gateway.enabled = a.gateway_enabled;
            self.gateway.hotbar = a.pinned.clone();
            self.gateway.default_lease_ttl_secs = a.default_lease_ttl_secs;
            self.gateway.binary_path = a.binary_path.clone();
            self.gateway.prefix_stable_mode = a.prefix_stable_mode;
        }
    }

    /// Detect deprecated pre-v1.0 flat keys in a raw TOML string.
    pub fn detect_legacy_keys(raw: &str) -> Vec<String> {
        let mut found = Vec::new();
        if let Ok(val) = raw.parse::<toml::Value>() {
            if let Some(tbl) = val.as_table() {
                for key in ["max_startup_tokens", "max_mcp_tools_warn", "agent_api", "gateway"] {
                    if tbl.contains_key(key) {
                        found.push(key.to_string());
                    }
                }
            }
        }
        found
    }

    /// Parse TOML with lenient backward compatibility for both v1.0 grouped and legacy flat schemas.
    pub fn parse_str(raw: &str) -> Result<Self> {
        let mut manifest: Self = toml::from_str(raw)
            .with_context(|| "failed to parse TOML manifest")?;
        manifest.normalize_v1_groups();
        Ok(manifest)
    }

    /// Serialize this manifest into the canonical v1.0 grouped TOML format (`[budget]` + `[agent]`).
    pub fn to_v1_toml_string(&self) -> Result<String> {
        let mut copy = self.clone();
        copy.budget = Some(BudgetSpec {
            max_startup_tokens: self.max_startup_tokens,
            max_mcp_tools_warn: self.max_mcp_tools_warn,
        });
        copy.agent = Some(AgentSpec {
            enabled: self.agent_api.enabled,
            mode: self.agent_api.mode.clone(),
            protected_mcps: self.agent_api.protected_mcps.clone(),
            require_human_approval_for_unpinned: self.agent_api.require_human_approval_for_unpinned,
            forbid_self_privilege_escalation: self.agent_api.forbid_self_privilege_escalation,
            default_lease_scope: self.agent_api.default_lease_scope.clone(),
            gateway_enabled: self.gateway.enabled,
            pinned: self.gateway.hotbar.clone(),
            default_lease_ttl_secs: self.gateway.default_lease_ttl_secs,
            binary_path: self.gateway.binary_path.clone(),
            prefix_stable_mode: self.gateway.prefix_stable_mode,
        });
        let mut val = toml::Value::try_from(&copy)?;
        if let Some(tbl) = val.as_table_mut() {
            tbl.remove("max_startup_tokens");
            tbl.remove("max_mcp_tools_warn");
            tbl.remove("agent_api");
            tbl.remove("gateway");
        }
        toml::to_string_pretty(&val).context("failed to serialize canonical v1.0 manifest TOML")
    }

    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read manifest at {}", path.display()))?;
        Self::parse_str(&raw)
            .with_context(|| format!("failed to parse TOML manifest at {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = toml::to_string_pretty(self)?;
        let tmp = path.with_file_name(format!(".env-toml-{}.tmp", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Returns a cycle-safe resolved view of this manifest for the active (or specified) profile,
    /// supporting multi-level `extends`, `inherit_global_mcp = false`, and additive/subtractive deltas (I4-01..I4-03).
    pub fn resolved(&self, profile_override: Option<&str>) -> Self {
        let prof_name = profile_override.unwrap_or(&self.active_profile);
        if !self.profiles.contains_key(prof_name) {
            return self.clone();
        }
        // Build inheritance chain from root ancestor -> leaf (cycle-safe)
        let mut chain = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut cur = Some(prof_name.to_string());
        while let Some(name) = cur {
            if !seen.insert(name.clone()) {
                break;
            }
            if let Some(spec) = self.profiles.get(&name) {
                chain.push((name, spec));
                cur = spec.extends.clone();
            } else {
                break;
            }
        }
        chain.reverse();

        let all_mcps: std::collections::BTreeSet<String> =
            self.mcp_servers.keys().cloned().collect();
        let all_rules: std::collections::BTreeSet<String> = self.rules.keys().cloned().collect();

        let mut active_mcps = all_mcps.clone();
        let mut active_rules = all_rules.clone();
        let mut out = self.clone();
        out.active_profile = prof_name.to_string();

        for (_name, prof) in chain {
            if !prof.inherit_global_mcp {
                active_mcps.clear();
            }
            if let Some(list) = &prof.mcp_servers {
                active_mcps = list.iter().cloned().collect();
            }
            for add in &prof.mcp_add {
                if all_mcps.contains(add) {
                    active_mcps.insert(add.clone());
                }
            }
            for rem in &prof.mcp_remove {
                active_mcps.remove(rem);
            }
            if let Some(list) = &prof.rules {
                active_rules = list.iter().cloned().collect();
            }
            for add in &prof.rules_add {
                if all_rules.contains(add) {
                    active_rules.insert(add.clone());
                }
            }
            for rem in &prof.rules_remove {
                active_rules.remove(rem);
            }
            if let Some(se) = &prof.skills_enabled {
                out.skills.enabled = se.clone();
            }
            if let Some(sd) = &prof.skills_disabled {
                out.skills.disabled = sd.clone();
            }
        }

        out.mcp_servers.retain(|k, _| active_mcps.contains(k));
        out.rules.retain(|k, _| active_rules.contains(k));
        out
    }

    /// Longest-prefix deterministic workspace matcher (I4-04, I4-05).
    pub fn resolve_profile_for_dir(&self, home: &Path, dir: &Path, git_remote: Option<&str>) -> String {
        let dir_str = dir.to_string_lossy();
        let mut best: Option<(usize, String)> = None;
        for rule in self.workspaces.values() {
            let expanded = if let Some(rest) = rule.path_prefix.strip_prefix("~/") {
                home.join(rest).to_string_lossy().to_string()
            } else {
                rule.path_prefix.clone()
            };
            let path_match = dir_str.starts_with(&expanded);
            let remote_match = match (&rule.git_remote_contains, git_remote) {
                (Some(needle), Some(rem)) => rem.contains(needle.as_str()),
                (Some(_), None) => false,
                (None, _) => true,
            };
            if path_match && remote_match {
                let score = expanded.len() + if rule.git_remote_contains.is_some() { 1000 } else { 0 };
                if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                    best = Some((score, rule.profile.clone()));
                }
            }
        }
        best.map(|(_, p)| p)
            .unwrap_or_else(|| self.active_profile.clone())
    }

    /// Compare two profiles and return (added_mcps, removed_mcps, added_rules, removed_rules) (I4-15).
    pub fn profile_diff(&self, a: &str, b: &str) -> (Vec<String>, Vec<String>, Vec<String>, Vec<String>) {
        let ma = self.resolved(Some(a));
        let mb = self.resolved(Some(b));
        let ka: std::collections::BTreeSet<_> = ma.mcp_servers.keys().cloned().collect();
        let kb: std::collections::BTreeSet<_> = mb.mcp_servers.keys().cloned().collect();
        let ra: std::collections::BTreeSet<_> = ma.rules.keys().cloned().collect();
        let rb: std::collections::BTreeSet<_> = mb.rules.keys().cloned().collect();
        (
            kb.difference(&ka).cloned().collect(),
            ka.difference(&kb).cloned().collect(),
            rb.difference(&ra).cloned().collect(),
            ra.difference(&rb).cloned().collect(),
        )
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
        // I4-19: Validate profile inheritance cycles and dangling extends references
        for (pname, pspec) in &self.profiles {
            if let Some(parent) = &pspec.extends {
                if !self.profiles.contains_key(parent) {
                    issues.push(ValidationIssue {
                        is_error: true,
                        code: "dangling_profile_extends".into(),
                        path: format!("profiles.{}.extends", pname),
                        message: format!("Profile `{}` extends unknown profile `{}`", pname, parent),
                    });
                } else {
                    let mut seen = std::collections::BTreeSet::new();
                    let mut cur = Some(pname.clone());
                    while let Some(c) = cur {
                        if !seen.insert(c.clone()) {
                            issues.push(ValidationIssue {
                                is_error: true,
                                code: "cyclic_profile_extends".into(),
                                path: format!("profiles.{}.extends", pname),
                                message: format!("Cyclic profile inheritance detected involving `{}`", pname),
                            });
                            break;
                        }
                        cur = self.profiles.get(&c).and_then(|p| p.extends.clone());
                    }
                }
            }
        }
        // Validate configured marketplace sources
        let mut seen_market_ids = std::collections::BTreeSet::new();
        for (idx, src) in self.market_sources.iter().enumerate() {
            let sid = src.id.trim();
            if sid.is_empty() {
                issues.push(ValidationIssue {
                    is_error: true,
                    code: "market_source_empty_id".into(),
                    path: format!("market_sources[{}].id", idx),
                    message: "Market source id cannot be empty".into(),
                });
            } else if !seen_market_ids.insert(sid.to_string()) {
                issues.push(ValidationIssue {
                    is_error: true,
                    code: "market_source_duplicate_id".into(),
                    path: format!("market_sources[{}].id", idx),
                    message: format!("Duplicate market source id `{}`", sid),
                });
            }
            if src.kind != MarketSourceKind::Builtin && src.url.trim().is_empty() {
                issues.push(ValidationIssue {
                    is_error: true,
                    code: "market_source_empty_url".into(),
                    path: format!("market_sources[{}].url", idx),
                    message: format!("Market source `{}` must specify a non-empty url/path", sid),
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
