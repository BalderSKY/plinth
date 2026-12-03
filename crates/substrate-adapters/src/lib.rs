pub mod engine;
pub mod harnesses;
pub mod magpie;
pub mod patcher;

pub use engine::ProjectionEngine;
pub use harnesses::{compile_targets, import_local_manifest, run_audit};
pub use magpie::{inspect_magpie, MagpieReport};
pub use patcher::{
    canonical_json_key_hash, canonical_json_value_hash, canonical_toml_table_hash,
    patch_json_top_key, patch_toml_table,
};
