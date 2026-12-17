use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_phonecut"))
}

fn write_script(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms).unwrap();
    }
}

fn fake_tool(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    write_script(&path, &format!("#!/bin/sh\n{body}\n"));
}

#[test]
fn help_lists_serve_install_and_doctor() {
    let out = bin().arg("--help").output().unwrap();
    assert!(out.status.success(), "status: {:?}\nstderr: {}", out.status, String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("serve"), "stdout: {stdout}");
    assert!(stdout.contains("install"), "stdout: {stdout}");
    assert!(stdout.contains("doctor"), "stdout: {stdout}");
}

#[test]
fn install_writes_all_configs_and_is_idempotent() {
    let home = tempfile::tempdir().unwrap();
    let out = bin().env("HOME", home.path()).arg("install").output().unwrap();
    assert!(out.status.success(), "status: {:?}\nstderr: {}\nstdout: {}", out.status, String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let created_count = stdout.lines().filter(|l| l.starts_with("created: ")).count();
    assert_eq!(created_count, 3, "stdout: {stdout}");

    let opencode_path = home.path().join(".config/opencode/opencode.json");
    let cursor_path = home.path().join(".cursor/mcp.json");
    let claude_path = home.path().join(".claude.json");
    for p in [&opencode_path, &cursor_path, &claude_path] {
        assert!(p.exists(), "missing {}", p.display());
    }

    let opencode: serde_json::Value = serde_json::from_str(&fs::read_to_string(&opencode_path).unwrap()).unwrap();
    let cmd = opencode["mcp"]["phonecut"]["command"].as_array().unwrap();
    assert_eq!(cmd.len(), 2);
    assert!(cmd[0].as_str().unwrap().contains("phonecut"));
    assert_eq!(cmd[1].as_str().unwrap(), "serve");
    assert_eq!(opencode["mcp"]["phonecut"]["type"], "local");
    assert_eq!(opencode["mcp"]["phonecut"]["enabled"], true);

    let cursor: serde_json::Value = serde_json::from_str(&fs::read_to_string(&cursor_path).unwrap()).unwrap();
    assert!(cursor["mcpServers"]["phonecut"]["command"].as_str().unwrap().contains("phonecut"));
    assert_eq!(cursor["mcpServers"]["phonecut"]["args"][0], "serve");

    let claude: serde_json::Value = serde_json::from_str(&fs::read_to_string(&claude_path).unwrap()).unwrap();
    assert!(claude["mcpServers"]["phonecut"]["command"].as_str().unwrap().contains("phonecut"));
    assert_eq!(claude["mcpServers"]["phonecut"]["args"][0], "serve");

    let bytes_before: Vec<(PathBuf, Vec<u8>)> = [&opencode_path, &cursor_path, &claude_path]
        .iter()
        .map(|p| (p.to_path_buf(), fs::read(p).unwrap()))
        .collect();

    let out2 = bin().env("HOME", home.path()).arg("install").output().unwrap();
    assert!(out2.status.success(), "status: {:?}\nstderr: {}", out2.status, String::from_utf8_lossy(&out2.stderr));
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    let unchanged_count = stdout2.lines().filter(|l| l.starts_with("unchanged: ")).count();
    assert_eq!(unchanged_count, 3, "stdout: {stdout2}");

    for (p, before) in bytes_before {
        let after = fs::read(&p).unwrap();
        assert_eq!(before, after, "bytes changed for {}", p.display());
    }
}

#[test]
fn install_fails_on_malformed_config_without_writing_others() {
    let home = tempfile::tempdir().unwrap();
    let claude_path = home.path().join(".claude.json");
    fs::write(&claude_path, "{not json").unwrap();

    let out = bin().env("HOME", home.path()).arg("install").output().unwrap();
    assert!(!out.status.success(), "expected failure, got success. stdout: {}", String::from_utf8_lossy(&out.stdout));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("created:"), "stdout should not claim created: {stdout}");

    assert!(!home.path().join(".config/opencode/opencode.json").exists());
    assert!(!home.path().join(".cursor/mcp.json").exists());
    assert_eq!(fs::read_to_string(&claude_path).unwrap(), "{not json");
}

#[test]
fn doctor_succeeds_when_all_fake_tools_exist() {
    let dir = tempfile::tempdir().unwrap();
    fake_tool(dir.path(), "adb", "exit 0");
    fake_tool(dir.path(), "xcrun", "exit 0");
    fake_tool(dir.path(), "idb", "exit 0");

    let path_env = format!("{}:/usr/bin:/bin", dir.path().display());
    let home = tempfile::tempdir().unwrap();

    let out = bin()
        .arg("doctor")
        .env("PATH", &path_env)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join(".config"))
        .env_remove("PHONECUT_CONFIG")
        .output()
        .unwrap();
    assert!(out.status.success(), "status: {:?}\nstderr: {}\nstdout: {}", out.status, String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("config: ok"), "stdout: {stdout}");
    assert!(stdout.contains("adb: ok"), "stdout: {stdout}");
    assert!(stdout.contains("simctl: ok"), "stdout: {stdout}");
    assert!(stdout.contains("idb: ok"), "stdout: {stdout}");
    assert!(stdout.lines().any(|l| l.starts_with("devices:")), "stdout: {stdout}");
}

#[test]
fn doctor_exits_zero_when_tools_missing() {
    let empty_path = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let out = bin()
        .arg("doctor")
        .env("PATH", empty_path.path())
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join(".config"))
        .env_remove("PHONECUT_CONFIG")
        .output()
        .unwrap();
    assert!(out.status.success(), "status: {:?}\nstderr: {}\nstdout: {}", out.status, String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("adb: failed"), "stdout: {stdout}");
    assert!(stdout.contains("simctl: failed"), "stdout: {stdout}");
    assert!(stdout.contains("idb: failed"), "stdout: {stdout}");
}

#[test]
fn doctor_fails_when_config_malformed() {
    let dir = tempfile::tempdir().unwrap();
    fake_tool(dir.path(), "adb", "exit 0");
    fake_tool(dir.path(), "xcrun", "exit 0");
    fake_tool(dir.path(), "idb", "exit 0");
    let path_env = format!("{}:/usr/bin:/bin", dir.path().display());

    let bad_config = dir.path().join("bad.json");
    fs::write(&bad_config, "{bad").unwrap();

    let home = tempfile::tempdir().unwrap();
    let out = bin()
        .arg("doctor")
        .env("PATH", &path_env)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join(".config"))
        .env("PHONECUT_CONFIG", &bad_config)
        .output()
        .unwrap();
    assert!(!out.status.success(), "expected failure. stdout: {}", String::from_utf8_lossy(&out.stdout));
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stderr.contains("bad.json") || stderr.to_lowercase().contains("parse") || stderr.to_lowercase().contains("json"), "stderr: {stderr}");
    assert!(!stdout.contains("config: ok"), "stdout: {stdout}");
}
