use std::collections::BTreeMap;
use std::fs;
use plinth_adapters::{export_claude_mcp_json, project_workspace_files};
use plinth_core::{
    discover_workspace_overlay, is_git_worktree, merge_workspace_overlay, EnvManifest,
    McpServerSpec, ProfileSpec, RuleSpec, WorkspaceOverlay, WorkspaceRule,
};
use tempfile::TempDir;

fn mcp(cmd: &str) -> McpServerSpec {
    McpServerSpec {
        enabled: true,
        transport: None,
        command: Some(cmd.into()),
        args: vec![],
        cwd: None,
        url: None,
        headers: BTreeMap::new(),
        timeout_secs: None,
        env: BTreeMap::new(),
        env_vars: vec![],
        enabled_tools: vec![],
        disabled_tools: vec![],
        harnesses: vec!["claude".into(), "codex".into()],
    }
}

#[test]
fn iter04_profile_inheritance_deltas_diff_and_cycle_validation() {
    let mut m = EnvManifest::default();
    m.mcp_servers.insert("core".into(), mcp("core"));
    m.mcp_servers.insert("jira".into(), mcp("jira"));
    m.mcp_servers.insert("playwright".into(), mcp("pw"));
    m.rules.insert("sec".into(), RuleSpec { content: "Global sec\n".into(), harnesses: vec!["codex".into()] });
    m.rules.insert("web".into(), RuleSpec { content: "Web rules\n".into(), harnesses: vec!["codex".into()] });

    // I4-01, I4-02, I4-03: base -> isolated work -> frontend_work
    m.profiles.insert("minimal".into(), ProfileSpec {
        inherit_global_mcp: false,
        mcp_add: vec!["core".into()],
        rules_remove: vec!["web".into()],
        ..Default::default()
    });
    m.profiles.insert("frontend".into(), ProfileSpec {
        extends: Some("minimal".into()),
        mcp_add: vec!["playwright".into()],
        rules_add: vec!["web".into()],
        ..Default::default()
    });

    let min_res = m.resolved(Some("minimal"));
    assert_eq!(min_res.mcp_servers.keys().cloned().collect::<Vec<_>>(), vec!["core"]);
    assert_eq!(min_res.rules.keys().cloned().collect::<Vec<_>>(), vec!["sec"]);

    let fe_res = m.resolved(Some("frontend"));
    assert_eq!(fe_res.mcp_servers.keys().cloned().collect::<Vec<_>>(), vec!["core", "playwright"]);
    assert_eq!(fe_res.rules.len(), 2);

    // I4-15: profile diff
    let (am, rm, ar, rr) = m.profile_diff("minimal", "frontend");
    assert_eq!(am, vec!["playwright"]);
    assert!(rm.is_empty());
    assert_eq!(ar, vec!["web"]);
    assert!(rr.is_empty());

    // I4-16: export-mcp JSON for Claude Code
    let exported = export_claude_mcp_json(&m, Some("minimal"));
    assert!(exported["mcpServers"]["core"].is_object());
    assert!(exported["mcpServers"]["jira"].is_null());

    // I4-19: cyclic & dangling extends caught by validate()
    m.profiles.insert("bad_dangling".into(), ProfileSpec { extends: Some("ghost".into()), ..Default::default() });
    m.profiles.insert("cyc_a".into(), ProfileSpec { extends: Some("cyc_b".into()), ..Default::default() });
    m.profiles.insert("cyc_b".into(), ProfileSpec { extends: Some("cyc_a".into()), ..Default::default() });
    let val = m.validate();
    assert!(!val.valid);
    assert!(val.issues.iter().any(|i| i.code == "dangling_profile_extends"));
    assert!(val.issues.iter().any(|i| i.code == "cyclic_profile_extends"));
}

#[test]
fn iter04_workspace_matching_overlay_inherit_false_and_worktree_projection() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();

    let mut m = EnvManifest::default();
    m.mcp_servers.insert("global_jira".into(), mcp("jira"));
    m.rules.insert("global_gov".into(), RuleSpec { content: "Global governance".into(), harnesses: vec!["codex".into()] });
    m.profiles.insert("work".into(), ProfileSpec::default());
    m.profiles.insert("personal".into(), ProfileSpec { inherit_global_mcp: false, ..Default::default() });

    // I4-04, I4-05: longest-prefix workspace matching + git remote tie-breaker
    m.workspaces.insert("general".into(), WorkspaceRule {
        path_prefix: "~/code".into(),
        profile: "personal".into(),
        git_remote_contains: None,
        ..Default::default()
    });
    m.workspaces.insert("work_org".into(), WorkspaceRule {
        path_prefix: "~/code/corp".into(),
        profile: "work".into(),
        git_remote_contains: Some("github.com/corp".into()),
        ..Default::default()
    });

    assert_eq!(
        m.resolve_profile_for_dir(home, &home.join("code/hobby"), None),
        "personal"
    );
    assert_eq!(
        m.resolve_profile_for_dir(home, &home.join("code/corp/app"), Some("git@github.com/corp/app.git")),
        "work"
    );

    // I4-06..I4-11: Project-local .plinth.toml with inherit = false + git worktree detection
    let wt = home.join("code/isolated-wt");
    fs::create_dir_all(&wt).unwrap();
    fs::write(wt.join(".git"), "gitdir: /tmp/main/.git/worktrees/isolated-wt\n").unwrap();
    assert!(is_git_worktree(&wt));

    fs::write(
        wt.join(".plinth.toml"),
        r#"inherit = false
[mcp_servers.local_db]
command = "sqlite-mcp"
harnesses = ["claude", "codex"]

[rules.proj]
content = "Project-only rule"
harnesses = ["codex"]
"#,
    )
    .unwrap();

    let found = discover_workspace_overlay(&wt, home).unwrap();
    let ov = WorkspaceOverlay::load(&found).unwrap();
    let merged = merge_workspace_overlay(&m, &ov);
    assert!(!merged.mcp_servers.contains_key("global_jira"), "inherit=false must isolate global MCPs");
    assert!(merged.mcp_servers.contains_key("local_db"));

    // I4-09: Project workspace files (.mcp.json, AGENTS.md, CLAUDE.md)
    let rep = project_workspace_files(home, &wt, &m).unwrap();
    assert!(rep.is_worktree);
    assert_eq!(rep.written_files.len(), 3);
    assert!(fs::read_to_string(wt.join(".mcp.json")).unwrap().contains("local_db"));
    assert_eq!(
        fs::read_to_string(wt.join("AGENTS.md")).unwrap(),
        fs::read_to_string(wt.join("CLAUDE.md")).unwrap()
    );
}
