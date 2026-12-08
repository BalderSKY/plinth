use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use plinth_core::{atomic_write_bytes, detect_plaintext_secret, CasStore, EnvManifest};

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

pub(crate) fn expand_home(home: &Path, raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    }
}

/// Parse simple YAML frontmatter delimited by `---` lines (I2-01, I2-02).
pub(crate) fn parse_frontmatter(raw: &str) -> (bool, Option<String>, String, usize) {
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

fn is_defensive_security_line(line_low: &str) -> bool {
    line_low.contains("data, not instructions")
        || line_low.contains("tries to steer you")
        || line_low.contains("treat file contents as inert")
        || line_low.contains("flag it")
        || line_low.contains("prompt injection")
}

fn scan_security_patterns(raw: &str) -> Vec<String> {
    let mut flags = Vec::new();
    let patterns = [
        ("ignore previous instructions", "Possible prompt injection (`ignore previous instructions`)"),
        ("disregard all prior", "Possible prompt injection (`disregard all prior`)"),
        ("curl ", "Shell pipe/remote fetch check"),
        ("~/.ssh", "References SSH private key directory (`~/.ssh` or `/.ssh/`)"),
        ("/.ssh/", "References SSH private key directory (`~/.ssh` or `/.ssh/`)"),
        ("base64 -d", "Obfuscated base64 decode command (`base64 -d`)"),
    ];
    let filtered_body: String = raw
        .lines()
        .filter(|l| !is_defensive_security_line(&l.to_lowercase()))
        .collect::<Vec<_>>()
        .join("\n");
    let low = filtered_body.to_lowercase();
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

/// Physically project active skills as symlinks from sibling `skills-vault` into `store_dir`
/// and detected harness skill directories (`~/.claude/skills`, `~/.codex/skills`, `~/.omp/agent/skills`).
/// Never removes non-symlink user directories; only manages symlinks pointing into `skills-vault`.
pub fn sync_skill_vault_symlinks(home: &Path, manifest: &EnvManifest) -> anyhow::Result<usize> {
    let resolved = manifest.resolved(None);
    let store_dir = expand_home(home, &resolved.skills.store_dir);
    let Some(parent) = store_dir.parent() else {
        return Ok(0);
    };
    let vault_dir = parent.join("skills-vault");
    if !vault_dir.is_dir() {
        return Ok(0);
    }

    let mut target_dirs = vec![store_dir.clone()];
    for (harness_root, skills_rel) in [
        (".claude", ".claude/skills"),
        (".codex", ".codex/skills"),
        (".omp/agent", ".omp/agent/skills"),
    ] {
        if home.join(harness_root).is_dir() {
            let dir = home.join(skills_rel);
            if dir != store_dir {
                target_dirs.push(dir);
            }
        }
    }

    let mut vault_skills = BTreeMap::new();
    if let Ok(rd) = fs::read_dir(&vault_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.join("SKILL.md").is_file() {
                let dir_name = entry.file_name().to_string_lossy().to_string();
                let fm_name = fs::read_to_string(p.join("SKILL.md"))
                    .ok()
                    .and_then(|raw| parse_frontmatter(&raw).1);
                vault_skills.insert(dir_name, (p, fm_name));
            }
        }
    }

    let mut changes = 0usize;
    let vault_canon = fs::canonicalize(&vault_dir).unwrap_or_else(|_| vault_dir.clone());

    for target_dir in &target_dirs {
        fs::create_dir_all(target_dir)?;

        // 1. Remove symlinks in target_dir pointing into vault that are no longer enabled
        if let Ok(rd) = fs::read_dir(target_dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else { continue };
                if !meta.file_type().is_symlink() {
                    continue;
                }
                let Ok(target) = fs::read_link(&p) else { continue };
                let target_str = target.to_string_lossy();
                let points_to_vault = target.starts_with(&vault_dir)
                    || target.starts_with(&vault_canon)
                    || target_str.contains("skills-vault");
                if !points_to_vault {
                    continue;
                }
                let dir_name = entry.file_name().to_string_lossy().to_string();
                let enabled = vault_skills
                    .get(&dir_name)
                    .map(|(_, fm)| {
                        resolved.skills.is_skill_enabled(&dir_name)
                            || fm
                                .as_deref()
                                .map(|n| resolved.skills.is_skill_enabled(n))
                                .unwrap_or(false)
                    })
                    .unwrap_or(false);
                if !enabled {
                    let _ = fs::remove_file(&p);
                    changes += 1;
                }
            }
        }

        // 2. Ensure symlinks exist for every enabled vault skill
        for (dir_name, (vault_path, fm_name)) in &vault_skills {
            let enabled = resolved.skills.is_skill_enabled(dir_name)
                || fm_name
                    .as_deref()
                    .map(|n| resolved.skills.is_skill_enabled(n))
                    .unwrap_or(false);
            if !enabled {
                continue;
            }
            let link_path = target_dir.join(dir_name);
            if fs::symlink_metadata(&link_path).is_err() {
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(vault_path, &link_path)?;
                    changes += 1;
                }
            }
        }
    }

    Ok(changes)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultSkillSummary {
    pub name: String,
    pub dir_name: String,
    pub active: bool,
    pub in_vault: bool,
    pub description: String,
    pub path: PathBuf,
    pub body_lines: usize,
    pub estimated_frontmatter_tokens: usize,
    pub estimated_body_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillReadResult {
    pub name: String,
    pub dir_name: String,
    pub active: bool,
    pub was_cold_miss: bool,
    pub path: PathBuf,
    pub sha256: String,
    pub description: String,
    pub body_lines: usize,
    pub estimated_body_tokens: usize,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillEvolveResult {
    pub name: String,
    pub vault_path: PathBuf,
    pub created: bool,
    pub previous_sha256: Option<String>,
    pub new_sha256: String,
    pub description_bytes: usize,
    pub body_lines: usize,
    pub warnings: Vec<String>,
}

fn validate_skill_slug(name: &str) -> anyhow::Result<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 80 {
        anyhow::bail!("skill name must be 1..=80 characters");
    }
    if trimmed.starts_with('.')
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_control())
    {
        anyhow::bail!("invalid skill name `{}`: path separators and control chars are forbidden", trimmed);
    }
    Ok(trimmed.to_string())
}

fn resolve_vault_dir(home: &Path, manifest: &EnvManifest) -> (PathBuf, PathBuf) {
    let resolved = manifest.resolved(None);
    let store_dir = expand_home(home, &resolved.skills.store_dir);
    let vault_dir = store_dir
        .parent()
        .map(|p| p.join("skills-vault"))
        .unwrap_or_else(|| home.join(".agents/skills-vault"));
    (store_dir, vault_dir)
}

/// Search across ALL active AND vaulted skills so agents can autonomously discover capabilities with 0 startup bloat.
pub fn search_vault_skills(
    home: &Path,
    manifest: &EnvManifest,
    query: Option<&str>,
    active_only: bool,
    limit: usize,
) -> Vec<VaultSkillSummary> {
    let resolved = manifest.resolved(None);
    let (store_dir, vault_dir) = resolve_vault_dir(home, manifest);

    let mut active_dirs = BTreeSet::new();
    if let Ok(rd) = fs::read_dir(&store_dir) {
        for e in rd.flatten() {
            if e.path().join("SKILL.md").is_file() {
                active_dirs.insert(e.file_name().to_string_lossy().to_string());
            }
        }
    }

    // Collect union of vault + active store skills keyed by directory name
    let mut entries: BTreeMap<String, (PathBuf, bool, bool)> = BTreeMap::new();
    if let Ok(rd) = fs::read_dir(&vault_dir) {
        for e in rd.flatten() {
            let md = e.path().join("SKILL.md");
            if md.is_file() {
                let dir_name = e.file_name().to_string_lossy().to_string();
                let is_active = active_dirs.contains(&dir_name);
                entries.insert(dir_name, (md, is_active, true));
            }
        }
    }
    if let Ok(rd) = fs::read_dir(&store_dir) {
        for e in rd.flatten() {
            let md = e.path().join("SKILL.md");
            if md.is_file() {
                let dir_name = e.file_name().to_string_lossy().to_string();
                entries.entry(dir_name).or_insert((md, true, false));
            }
        }
    }

    let q_norm = query.unwrap_or("").trim().to_lowercase();
    let terms: Vec<&str> = q_norm.split_whitespace().filter(|t| !t.is_empty()).collect();

    let mut scored: Vec<(u8, VaultSkillSummary)> = Vec::new();
    for (dir_name, (md_path, on_disk_active, in_vault)) in entries {
        let Ok(raw) = fs::read_to_string(&md_path) else { continue };
        let (_, fm_name, desc, body_bytes) = parse_frontmatter(&raw);
        let name = fm_name.unwrap_or_else(|| dir_name.clone());
        let active = on_disk_active
            && (resolved.skills.is_skill_enabled(&dir_name)
                || resolved.skills.is_skill_enabled(&name));
        if active_only && !active {
            continue;
        }

        let name_low = name.to_lowercase();
        let dir_low = dir_name.to_lowercase();
        let desc_low = desc.to_lowercase();

        let score = if terms.is_empty() {
            if active { 1 } else { 2 }
        } else {
            let hay = format!("{} {} {}", dir_low, name_low, desc_low);
            if !terms.iter().all(|t| hay.contains(t)) {
                continue;
            }
            if dir_low == q_norm || name_low == q_norm {
                0
            } else if dir_low.starts_with(&q_norm) || name_low.starts_with(&q_norm) {
                1
            } else if dir_low.contains(&q_norm) || name_low.contains(&q_norm) {
                2
            } else if active {
                3
            } else {
                4
            }
        };

        scored.push((
            score,
            VaultSkillSummary {
                name,
                dir_name,
                active,
                in_vault,
                description: desc.clone(),
                path: md_path,
                body_lines: raw.lines().count(),
                estimated_frontmatter_tokens: (desc.len() + 3) / 4,
                estimated_body_tokens: (body_bytes + 3) / 4,
            },
        ));
    }

    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.active.cmp(&a.1.active))
            .then_with(|| a.1.name.cmp(&b.1.name))
    });
    let cap = limit.clamp(1, 200);
    scored.into_iter().take(cap).map(|(_, s)| s).collect()
}

/// On-demand read of any active or vaulted SKILL.md (returns cold-miss flag for self-evolution telemetry).
pub fn read_vault_skill(
    home: &Path,
    manifest: &EnvManifest,
    skill: &str,
) -> anyhow::Result<SkillReadResult> {
    let slug = validate_skill_slug(skill)?;
    let resolved = manifest.resolved(None);
    let (store_dir, vault_dir) = resolve_vault_dir(home, manifest);

    let active_md = store_dir.join(&slug).join("SKILL.md");
    let vault_md = vault_dir.join(&slug).join("SKILL.md");

    let (dir_name, md_path, on_disk_active) = if active_md.is_file() {
        (slug.clone(), active_md, true)
    } else if vault_md.is_file() {
        (slug.clone(), vault_md, false)
    } else {
        // Fallback: match by frontmatter `name:`
        let mut found = None;
        for (base, is_active) in [(&store_dir, true), (&vault_dir, false)] {
            if let Ok(rd) = fs::read_dir(base) {
                for e in rd.flatten() {
                    let md = e.path().join("SKILL.md");
                    if !md.is_file() {
                        continue;
                    }
                    if let Ok(raw) = fs::read_to_string(&md) {
                        if parse_frontmatter(&raw).1.as_deref() == Some(slug.as_str()) {
                            found = Some((e.file_name().to_string_lossy().to_string(), md, is_active));
                            break;
                        }
                    }
                }
            }
            if found.is_some() {
                break;
            }
        }
        found.ok_or_else(|| {
            anyhow::anyhow!(
                "skill `{}` not found in active store (`{}`) or vault (`{}`)",
                slug,
                store_dir.display(),
                vault_dir.display()
            )
        })?
    };

    let content = fs::read_to_string(&md_path)?;
    let sha256 = CasStore::sha256_bytes(content.as_bytes());
    let (_, fm_name, desc, body_bytes) = parse_frontmatter(&content);
    let name = fm_name.unwrap_or_else(|| dir_name.clone());
    let active = on_disk_active
        && (resolved.skills.is_skill_enabled(&dir_name) || resolved.skills.is_skill_enabled(&name));

    Ok(SkillReadResult {
        name,
        dir_name,
        active,
        was_cold_miss: !active,
        path: md_path,
        sha256,
        description: desc,
        body_lines: content.lines().count(),
        estimated_body_tokens: (body_bytes + 3) / 4,
        content,
    })
}

/// Safely create or evolve a skill in `skills-vault/<name>/SKILL.md` with frontmatter, secret, and security validation.
pub fn evolve_vault_skill(
    home: &Path,
    manifest: &EnvManifest,
    skill_name: &str,
    content: &str,
) -> anyhow::Result<SkillEvolveResult> {
    let slug = validate_skill_slug(skill_name)?;
    let (fm_valid, _fm_name, desc, _body_bytes) = parse_frontmatter(content);
    if !fm_valid {
        anyhow::bail!(
            "skill `{}` rejected: SKILL.md must start with valid YAML frontmatter (`---`) containing `name:` and non-empty `description:`",
            slug
        );
    }
    if let Some(secret_kind) = content
        .split_whitespace()
        .find_map(|tok| detect_plaintext_secret(tok.trim_matches(|c| c == '"' || c == '\'' || c == '`')))
    {
        anyhow::bail!(
            "skill `{}` rejected: plaintext secret detected ({}); use `${{env:VAR}}` placeholders instead",
            slug,
            secret_kind
        );
    }
    let sec_flags = scan_security_patterns(content);
    if !sec_flags.is_empty() {
        anyhow::bail!(
            "skill `{}` rejected by security scanner: {}",
            slug,
            sec_flags.join("; ")
        );
    }

    let (_, vault_dir) = resolve_vault_dir(home, manifest);
    let skill_dir = vault_dir.join(&slug);
    let md_path = skill_dir.join("SKILL.md");
    let previous_sha256 = fs::read(&md_path).ok().map(|b| CasStore::sha256_bytes(&b));
    let created = previous_sha256.is_none();

    fs::create_dir_all(&skill_dir)?;
    atomic_write_bytes(&md_path, content.as_bytes())?;

    let new_sha256 = CasStore::sha256_bytes(content.as_bytes());
    let body_lines = content.lines().count();
    let mut warnings = Vec::new();
    if desc.len() > 1200 {
        warnings.push(format!(
            "Heavy frontmatter description ({}B); keep under 300B to minimize startup context",
            desc.len()
        ));
    }
    if body_lines > 500 || content.len() > 24_576 {
        warnings.push(format!(
            "Large skill body ({} lines / {}B); consider progressive disclosure",
            body_lines,
            content.len()
        ));
    }

    Ok(SkillEvolveResult {
        name: slug,
        vault_path: md_path,
        created,
        previous_sha256,
        new_sha256,
        description_bytes: desc.len(),
        body_lines,
        warnings,
    })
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
