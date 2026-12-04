use std::fs;
use std::net::SocketAddr;
use substrate_adapters::{
    clean_stale_pid_file, render_shell_hook, render_systemd_user_unit, run_doctor, CheckStatus,
    DaemonPidFile, ProjectionEngine,
};
use substrate_core::EnvManifest;
use substrate_server::bind_with_fallback;
use tempfile::TempDir;

#[test]
fn iter10_stale_pid_detection_cleanup_doctor_and_service_templates() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_path_buf();
    let data = home.join(".substrate");
    let manifest_path = data.join("env.toml");

    let m = EnvManifest::default();
    m.save(&manifest_path).unwrap();
    let _engine = ProjectionEngine::new(home.clone(), &data).unwrap();

    // Write a stale daemon.pid pointing to a non-existent PID
    let stale = DaemonPidFile {
        pid: 999_999,
        addr: "127.0.0.1:4242".into(),
        started_at: "2026-01-01T00:00:00Z".into(),
        exe: "/usr/local/bin/substrate".into(),
    };
    fs::write(data.join("daemon.pid"), serde_json::to_string(&stale).unwrap()).unwrap();

    // Doctor must detect the stale PID as Warn while overall healthy=true
    let rep = run_doctor(&home, &data);
    assert!(rep.healthy);
    let pid_chk = rep.checks.iter().find(|c| c.name == "daemon_pid").unwrap();
    assert_eq!(pid_chk.status, CheckStatus::Warn);
    assert!(pid_chk.detail.contains("Stale"));

    // Auto-clean removes stale daemon.pid
    assert!(clean_stale_pid_file(&data));
    assert!(!data.join("daemon.pid").exists());

    // Service templates
    let unit = render_systemd_user_unit("/home/dev/.local/bin/substrate", "127.0.0.1:4242");
    assert!(unit.contains("ExecStart=/home/dev/.local/bin/substrate daemon --addr 127.0.0.1:4242 --auto-port"));
    assert!(unit.contains("Restart=on-failure"));

    let hook = render_shell_hook("/home/dev/.local/bin/substrate");
    assert!(hook.contains("profile resolve"));
    assert!(hook.contains("profile export-mcp"));
}

#[tokio::test]
async fn iter10_bind_with_fallback_recovers_from_port_conflict() {
    // Occupy an ephemeral port first
    let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let busy_addr: SocketAddr = occupied.local_addr().unwrap();

    // auto_port=false must fail
    assert!(bind_with_fallback(busy_addr, false).await.is_err());

    // auto_port=true must cleanly bind a higher free port
    let (_listener, fallback_addr) = bind_with_fallback(busy_addr, true).await.unwrap();
    assert!(fallback_addr.port() > busy_addr.port());
}
