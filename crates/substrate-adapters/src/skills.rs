use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use substrate_core::{CasStore, EnvManifest};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillEntry {
    pub name: String,
    pub path: PathBuf,
    pub enabled: bool,
    pub sha256: String,
    pub frontmatter_valid: bool,
    pub description_bytes: usize,
    pub body_bytes: usize,
    pub body_lines: usize,
    pub estimated_frontmatter_tokens: usize,
    pub estimated_body_tokens: usize,
    pub warnings: Vec<String>,
    pub security_flags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillDuplicate {
    pub skill_name: String,
    pub locations: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillOverlap {
    pub skill_a: String,
    pub skill_b: String,
    pub similarity: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillsReport {
    pub store_dir: PathBuf,
    pub total_installed: usize,
    pub total_enabled: usize,
    pub total_frontmatter_tokens: usize,
    pub skills: Vec<SkillEntry>,
    pub duplicates: Vec<SkillDuplicate>,
    pub overlaps: Vec<SkillOverlap>,
}

fn expand_home(home: &Path, raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    }
}

/// Parse simple YAML frontmatter delimited by `---` lines (I2-01, I2-02).
fn parse_frontmatter(raw: &str) -> (bool, Option<String>, String, usize) {
    let mut lines = raw.lines();
    if lines.next().map(|l| l.trim()) != Some("---") {
        return (false, None, String::new(), raw.len());
    }
    let mut fm_lines = Vec::new();
    let mut found_end = false;
    let mut consumed = 4usize; // "---\n"
    for line in lines {
        consumed += line.len() + 1;
        if line.trim() == "---" {
            found_end = true;
            break;
        }
        fm_lines.push(line);
    }
    if !found_end {
        return (false, None, String::new(), raw.len());
    }

    let mut name: Option<String> = None;
    let mut desc = String::new();
    let mut in_desc = false;
    for l in &fm_lines {
        let trimmed = l.trim();
        if let Some(rest) = trimmed.strip_prefix("name:") {
            in_desc = false;
            let v = rest.trim().trim_matches('"').trim_matches('\'');
            if !v.is_empty() {
                name = Some(v.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("description:") {
            in_desc = true;
            let v = rest.trim().trim_matches('"').trim_matches('\'');
            if v != ">" && v != "|" && !v.is_empty() {
                desc.push_str(v);
            }
        } else if in_desc && (l.starts_with(' ') || l.starts_with('\t')) {
            if !desc.is_empty() {
                desc.push(' ');
            }
            desc.push_str(trimmed);
        } else if !trimmed.is_empty() && trimmed.contains(':') {
            in_desc = false;
        }
    }

    let valid = name.is_some() && !desc.trim().is_empty();
    let body_bytes = raw.len().saturating_sub(consumed);
    (valid, name, desc, body_bytes)
}

fn tokenize_for_overlap(s: &str) -> BTreeSet<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "use", "when", "this", "that", "from", "into", "your",
        "you", "are", "can", "all", "any", "not", "user", "asks", "skill", "should",
    ];
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3 && !STOP.contains(w))
        .map(String::from)
        .collect()
}

fn scan_security_patterns(raw: &str) -> Vec<String> {
    let low = raw.to_lowercase();
    let mut flags = Vec::new();
    let patterns = [
        ("ignore previous instructions", "Possible prompt injection (`ignore previous instructions`)"),
        ("disregard all prior", "Possible prompt injection (`disregard all prior`)"),
        ("curl ", "Shell pipe/remote fetch check"),
        ("~/.ssh", "References SSH private key directory (`~/.ssh` or `/.ssh/`)"),
        ("/.ssh/", "References SSH private key directory (`~/.ssh` or `/.ssh/`)"),
        ("base64 -d", "Obfuscated base64 decode command (`base64 -d`)"),
    ];
    for (pat, label) in patterns {
        if pat == "curl " {
            if low.contains("curl ") && (low.contains("| sh") || low.contains("| bash")) {
                flags.push("Remote pipe-to-shell execution (`curl ... | sh/bash`)".into());
            }
        } else if low.contains(pat) {
            flags.push(label.into());
        }
    }
    flags
}

/// Comprehensive skills scanner covering bloat, broken frontmatter, duplicates,
/// Jaccard description overlap, hardcoded foreign paths, and security flags (I2-01..I2-08, I2-14, I2-15).
pub fn scan_skills(home: &Path, manifest: &EnvManifest) -> SkillsReport {
    let resolved = manifest.resolved(None);
    let store_dir = expand_home(home, &resolved.skills.store_dir);

    let mut skills = Vec::new();
    let mut desc_tokens: Vec<(String, BTreeSet<String>)> = Vec::new();

    if let Ok(rd) = fs::read_dir(&store_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            let skill_md = p.join("SKILL.md");
            if !skill_md.is_file() {
                continue;
            }
            let dir_name = entry.file_name().to_string_lossy().to_string();
            let Ok(raw) = fs::read_to_string(&skill_md) else { continue };
            let sha256 = CasStore::sha256_bytes(raw.as_bytes());
            let (fm_valid, fm_name, desc, body_bytes) = parse_frontmatter(&raw);
            let name = fm_name.unwrap_or(dir_name);
            let body_lines = raw.lines().count();
            let desc_bytes = desc.len();
            let enabled = resolved.skills.is_skill_enabled(&name);

            let mut warnings = Vec::new();
            if !fm_valid {
                warnings.push("Missing or malformed YAML frontmatter (`name` + `description` required)".into());
            }
            if body_lines > 500 || body_bytes > 24_576 {
                warnings.push(format!(
                    "Documentation dump bloat: {} lines / {}B body (recommend progressive disclosure)",
                    body_lines, body_bytes
                ));
            }
            if desc_bytes > 1200 {
                warnings.push(format!(
                    "Heavy frontmatter description ({}B injected every turn)",
                    desc_bytes
                ));
            }
            if raw.contains("/Users/") || raw.contains("C:\\Users\\") {
                warnings.push("Hardcoded foreign machine path (`/Users/` or `C:\\Users\\`)".into());
            }

            let security_flags = scan_security_patterns(&raw);

            if !desc.is_empty() && enabled {
                let toks = tokenize_for_overlap(&desc);
                if toks.len() >= 4 {
                    desc_tokens.push((name.clone(), toks));
                }
            }

            skills.push(SkillEntry {
                name,
                path: skill_md,
                enabled,
                sha256,
                frontmatter_valid: fm_valid,
                description_bytes: desc_bytes,
                body_bytes,
                body_lines,
                estimated_frontmatter_tokens: (desc_bytes + 3) / 4,
                estimated_body_tokens: (body_bytes + 3) / 4,
                warnings,
                security_flags,
            });
        }
    }

    // I2-15: Sort heaviest first (by frontmatter + body tokens descending)
    skills.sort_by(|a, b| {
        (b.estimated_frontmatter_tokens + b.estimated_body_tokens)
            .cmp(&(a.estimated_frontmatter_tokens + a.estimated_body_tokens))
    });

    // I2-05: Duplicate detection across all 5 harness skill dirs
    let harness_dirs = [
        store_dir.clone(),
        home.join(".claude/skills"),
        home.join(".codex/skills"),
        home.join(".gemini/config/skills"),
        home.join(".omp/agent/skills"),
    ];
    let mut by_name: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for dir in &harness_dirs {
        if let Ok(rd) = fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.join("SKILL.md").is_file() {
                    let n = e.file_name().to_string_lossy().to_string();
                    by_name.entry(n).or_default().push(p);
                }
            }
        }
    }
    let duplicates: Vec<SkillDuplicate> = by_name
        .into_iter()
        .filter_map(|(skill_name, locs)| {
            // Only flag true distinct duplicates (not symlinks resolving to the same canonical target)
            let mut canonical_set = BTreeSet::new();
            for l in &locs {
                let canon = fs::canonicalize(l).unwrap_or_else(|_| l.clone());
                canonical_set.insert(canon);
            }
            if canonical_set.len() > 1 {
                Some(SkillDuplicate {
                    skill_name,
                    locations: locs,
                })
            } else {
                None
            }
        })
        .collect();

    // I2-06: Pairwise Jaccard overlap detection (>= 0.55)
    let mut overlaps = Vec::new();
    for i in 0..desc_tokens.len() {
        for j in (i + 1)..desc_tokens.len() {
            let (na, ta) = &desc_tokens[i];
            let (nb, tb) = &desc_tokens[j];
            let inter = ta.intersection(tb).count();
            let union = ta.union(tb).count();
            if union > 0 {
                let sim = inter as f64 / union as f64;
                if sim >= 0.55 {
                    overlaps.push(SkillOverlap {
                        skill_a: na.clone(),
                        skill_b: nb.clone(),
                        similarity: (sim * 100.0).round() / 100.0,
                    });
                }
            }
        }
    }

    let total_installed = skills.len();
    let total_enabled = skills.iter().filter(|s| s.enabled).count();
    let total_frontmatter_tokens = skills
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.estimated_frontmatter_tokens)
        .sum();

    SkillsReport {
        store_dir,
        total_installed,
        total_enabled,
        total_frontmatter_tokens,
        skills,
        duplicates,
        overlaps,
    }
}
