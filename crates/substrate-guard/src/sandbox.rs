use anyhow::{anyhow, Context, Result};
use std::path::PathBuf;
use std::process::Command;

/// Launch a command inside an unprivileged Linux user+mount namespace (`unshare -r -m`)
/// where every specified Class A file is read-only bind-mounted (`EROFS`), making even
/// `chmod +w` and `rename()` physically impossible inside the child process.
pub fn exec_in_ro_sandbox(ro_files: &[PathBuf], cmd: &[String]) -> Result<i32> {
    if cmd.is_empty() {
        return Err(anyhow!("no command provided to `substrate exec`"));
    }

    let mut script = String::from("set -e\n");
    for f in ro_files {
        if f.exists() {
            let real = std::fs::canonicalize(f).unwrap_or_else(|_| f.clone());
            let q_real = shell_quote(&real.to_string_lossy());
            let q_target = shell_quote(&f.to_string_lossy());
            script.push_str(&format!(
                "mount --bind {} {} && mount -o remount,bind,ro {}\n",
                q_real, q_target, q_target
            ));
        }
    }
    let quoted_cmd: Vec<String> = cmd.iter().map(|a| shell_quote(a)).collect();
    script.push_str(&format!("exec {}\n", quoted_cmd.join(" ")));

    let status = Command::new("unshare")
        .args(["-r", "-m", "bash", "-c", &script])
        .status()
        .context("failed to spawn unprivileged `unshare -r -m` sandbox")?;

    Ok(status.code().unwrap_or(1))
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}
