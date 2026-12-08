use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Support tier for a harness adapter in Plinth v1.0.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HarnessTier {
    /// Officially supported Tier-1 harness (CI-tested, full docs & zero-drift SLA).
    Official,
    /// Community / experimental Tier-2 harness.
    Community,
}

/// Declarative metadata describing a managed harness.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HarnessMetadata {
    pub id: String,
    pub display_name: String,
    pub tier: HarnessTier,
    pub supports_mcp: bool,
    pub supports_rules: bool,
    pub supports_hooks: bool,
    pub mcp_config_rel: Option<String>,
    pub rules_config_rel: Option<String>,
}

/// Canonical Harness Adapter trait eliminating hardcoded per-harness branching.
pub trait HarnessAdapter: Send + Sync {
    fn metadata(&self) -> HarnessMetadata;

    fn id(&self) -> String {
        self.metadata().id
    }

    fn tier(&self) -> HarnessTier {
        self.metadata().tier
    }

    fn mcp_config_path(&self, home: &Path) -> Option<PathBuf> {
        self.metadata().mcp_config_rel.map(|rel| home.join(rel))
    }

    fn rules_config_path(&self, home: &Path) -> Option<PathBuf> {
        self.metadata().rules_config_rel.map(|rel| home.join(rel))
    }
}

struct DeclarativeHarnessAdapter(HarnessMetadata);

impl HarnessAdapter for DeclarativeHarnessAdapter {
    fn metadata(&self) -> HarnessMetadata {
        self.0.clone()
    }
}

/// Central registry of all built-in and registered harness adapters.
pub struct HarnessRegistry {
    adapters: Vec<Box<dyn HarnessAdapter>>,
}

impl Default for HarnessRegistry {
    fn default() -> Self {
        Self::v1_default()
    }
}

impl HarnessRegistry {
    /// Construct the v1.0 registry: Official Tier-1 (`claude`, `codex`) + Community Tier-2 (`antigravity`, `omp`, `pi`).
    pub fn v1_default() -> Self {
        let specs = vec![
            HarnessMetadata {
                id: "claude".into(),
                display_name: "Claude Code".into(),
                tier: HarnessTier::Official,
                supports_mcp: true,
                supports_rules: false,
                supports_hooks: true,
                mcp_config_rel: Some(".claude.json".into()),
                rules_config_rel: None,
            },
            HarnessMetadata {
                id: "codex".into(),
                display_name: "Codex CLI".into(),
                tier: HarnessTier::Official,
                supports_mcp: true,
                supports_rules: true,
                supports_hooks: true,
                mcp_config_rel: Some(".codex/config.toml".into()),
                rules_config_rel: Some(".codex/AGENTS.md".into()),
            },
            HarnessMetadata {
                id: "antigravity".into(),
                display_name: "Antigravity".into(),
                tier: HarnessTier::Community,
                supports_mcp: true,
                supports_rules: true,
                supports_hooks: false,
                mcp_config_rel: Some(".gemini/config/mcp_config.json".into()),
                rules_config_rel: Some(".gemini/config/AGENTS.md".into()),
            },
            HarnessMetadata {
                id: "omp".into(),
                display_name: "OMP".into(),
                tier: HarnessTier::Community,
                supports_mcp: true,
                supports_rules: true,
                supports_hooks: false,
                mcp_config_rel: Some(".omp/agent/mcp.json".into()),
                rules_config_rel: Some(".omp/agent/AGENTS.md".into()),
            },
            HarnessMetadata {
                id: "pi".into(),
                display_name: "Pi".into(),
                tier: HarnessTier::Community,
                supports_mcp: false,
                supports_rules: false,
                supports_hooks: false,
                mcp_config_rel: None,
                rules_config_rel: None,
            },
        ];

        Self {
            adapters: specs
                .into_iter()
                .map(|m| Box::new(DeclarativeHarnessAdapter(m)) as Box<dyn HarnessAdapter>)
                .collect(),
        }
    }

    pub fn register(&mut self, adapter: Box<dyn HarnessAdapter>) {
        let id = adapter.id();
        self.adapters.retain(|a| a.id() != id);
        self.adapters.push(adapter);
    }

    pub fn get(&self, id: &str) -> Option<&dyn HarnessAdapter> {
        self.adapters
            .iter()
            .find(|a| a.id() == id)
            .map(|b| b.as_ref())
    }

    pub fn all_metadata(&self) -> Vec<HarnessMetadata> {
        self.adapters.iter().map(|a| a.metadata()).collect()
    }

    pub fn official_ids(&self) -> Vec<String> {
        self.adapters
            .iter()
            .filter(|a| a.tier() == HarnessTier::Official)
            .map(|a| a.id())
            .collect()
    }

    pub fn default_mcp_harnesses(&self) -> Vec<String> {
        self.adapters
            .iter()
            .filter(|a| a.metadata().supports_mcp)
            .map(|a| a.id())
            .collect()
    }
}
