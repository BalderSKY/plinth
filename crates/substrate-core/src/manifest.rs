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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpServerSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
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
}

fn default_skills_dir() -> String {
    "~/.agents/skills".into()
}
fn default_skills_enabled() -> Vec<String> {
    vec!["*".into()]
}

impl Default for SkillsSpec {
    fn default() -> Self {
        Self {
            store_dir: default_skills_dir(),
            enabled: default_skills_enabled(),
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvManifest {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_profile")]
    pub active_profile: String,
    #[serde(default)]
    pub drift: DriftConfig,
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
            },
        );
        Self {
            version: 1,
            active_profile: "default".into(),
            drift: DriftConfig::default(),
            mcp_servers: BTreeMap::new(),
            rules: BTreeMap::new(),
            hooks: BTreeMap::new(),
            skills: SkillsSpec::default(),
            profiles,
        }
    }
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
        out
    }

    pub fn sha256(&self) -> String {
        use sha2::{Digest, Sha256};
        let s = toml::to_string(self).unwrap_or_default();
        hex::encode(Sha256::digest(s.as_bytes()))
    }
}
