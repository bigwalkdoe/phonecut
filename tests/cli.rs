use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use image::GenericImageView;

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
    assert!(
        out.status.success(),
        "status: {:?}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("serve"), "stdout: {stdout}");
    assert!(stdout.contains("install"), "stdout: {stdout}");
    assert!(stdout.contains("doctor"), "stdout: {stdout}");
}

#[test]
fn version_prints_crate_version() {
    let out = bin().arg("--version").output().unwrap();
    assert!(
        out.status.success(),
        "status: {:?}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(env!("CARGO_PKG_VERSION")),
        "stdout: {stdout}"
    );
}

#[test]
fn install_writes_all_configs_and_is_idempotent() {
    let home = tempfile::tempdir().unwrap();
    let out = bin()
        .env("HOME", home.path())
        .arg("install")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "status: {:?}\nstderr: {}\nstdout: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let created_count = stdout
        .lines()
        .filter(|l| l.starts_with("created: "))
        .count();
    assert_eq!(created_count, 3, "stdout: {stdout}");

    let opencode_path = home.path().join(".config/opencode/opencode.json");
    let cursor_path = home.path().join(".cursor/mcp.json");
    let claude_path = home.path().join(".claude.json");
    for p in [&opencode_path, &cursor_path, &claude_path] {
        assert!(p.exists(), "missing {}", p.display());
    }

    let opencode: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&opencode_path).unwrap()).unwrap();
    let cmd = opencode["mcp"]["phonecut"]["command"].as_array().unwrap();
    assert_eq!(cmd.len(), 2);
    assert!(cmd[0].as_str().unwrap().contains("phonecut"));
    assert_eq!(cmd[1].as_str().unwrap(), "serve");
    assert_eq!(opencode["mcp"]["phonecut"]["type"], "local");
    assert_eq!(opencode["mcp"]["phonecut"]["enabled"], true);

    let cursor: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cursor_path).unwrap()).unwrap();
    assert!(cursor["mcpServers"]["phonecut"]["command"]
        .as_str()
        .unwrap()
        .contains("phonecut"));
    assert_eq!(cursor["mcpServers"]["phonecut"]["args"][0], "serve");

    let claude: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&claude_path).unwrap()).unwrap();
    assert!(claude["mcpServers"]["phonecut"]["command"]
        .as_str()
        .unwrap()
        .contains("phonecut"));
    assert_eq!(claude["mcpServers"]["phonecut"]["args"][0], "serve");

    let bytes_before: Vec<(PathBuf, Vec<u8>)> = [&opencode_path, &cursor_path, &claude_path]
        .iter()
        .map(|p| (p.to_path_buf(), fs::read(p).unwrap()))
        .collect();

    let out2 = bin()
        .env("HOME", home.path())
        .arg("install")
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "status: {:?}\nstderr: {}",
        out2.status,
        String::from_utf8_lossy(&out2.stderr)
    );
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    let unchanged_count = stdout2
        .lines()
        .filter(|l| l.starts_with("unchanged: "))
        .count();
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

    let out = bin()
        .env("HOME", home.path())
        .arg("install")
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "expected failure, got success. stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains("created:"),
        "stdout should not claim created: {stdout}"
    );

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
    assert!(
        out.status.success(),
        "status: {:?}\nstderr: {}\nstdout: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("config: ok"), "stdout: {stdout}");
    assert!(stdout.contains("adb: ok"), "stdout: {stdout}");
    assert!(stdout.contains("simctl: ok"), "stdout: {stdout}");
    assert!(stdout.contains("idb: ok"), "stdout: {stdout}");
    assert!(
        stdout.lines().any(|l| l.starts_with("devices:")),
        "stdout: {stdout}"
    );
}

#[test]
fn doctor_exits_nonzero_when_tools_missing() {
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
    assert!(!out.status.success(), "expected failure, got success");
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
    assert!(
        !out.status.success(),
        "expected failure. stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stderr.contains("bad.json")
            || stderr.to_lowercase().contains("parse")
            || stderr.to_lowercase().contains("json"),
        "stderr: {stderr}"
    );
    assert!(!stdout.contains("config: ok"), "stdout: {stdout}");
}

const DIRECT_ADB: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_LOG"
case "$*" in
  "devices -l")
    printf 'List of devices attached\nemulator-5554\tdevice\tmodel:MockDevice\n'
    ;;
  *"getprop ro.build.version.release"*)
    printf '14\n'
    ;;
  *"shell wm size"*)
    printf 'Physical size: 400x300\n'
    ;;
  *"uiautomator dump /dev/tty"*)
    cat "$FAKE_DIR/ui.xml"
    ;;
  *"dumpsys window windows"*)
    printf 'mCurrentFocus=Window{u0a123/com.example.app/.MainActivity l 1 2}\n'
    ;;
  *"exec-out screencap -p"*)
    cat "$FAKE_DIR/shot.png"
    ;;
  *"input tap"*|*"input swipe"*|*"input text"*|*"input keyevent"*)
    exit 0
    ;;
  *"logcat -d"*)
    cat "$FAKE_DIR/logcat.txt"
    ;;
  *)
    printf 'unexpected adb: %s\n' "$*" >&2
    exit 1
    ;;
esac
"#;

const DIRECT_XCRUN: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_LOG"
printf 'fake xcrun: iOS unavailable\n' >&2
exit 1
"#;

const DIRECT_IDB: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_LOG"
exit 1
"#;

fn direct_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("bin");
    let data = dir.path().join("data");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(dir.path().join("home")).unwrap();

    let ui = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy><node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="com.example.app" content-desc="" clickable="false" enabled="true" focused="false" checked="false" bounds="[0,0][400,300]"><node index="1" text="Save" resource-id="com.example:id/save" class="android.widget.Button" package="com.example.app" content-desc="" clickable="true" enabled="true" focused="false" checked="false" bounds="[100,100][300,200]" /><node index="2" text="Cancel" resource-id="com.example:id/cancel" class="android.widget.Button" package="com.example.app" content-desc="" clickable="true" enabled="true" focused="false" checked="false" bounds="[100,220][300,280]" /></node></hierarchy>"#;
    fs::write(data.join("ui.xml"), ui).unwrap();
    fs::write(
        data.join("logcat.txt"),
        "I/ActivityManager: Start com.example.app\nW/ActivityManager: warn com.example.app\nE/AndroidRuntime: fatal com.example.app\n",
    )
    .unwrap();
    let shot = image::RgbaImage::from_pixel(400, 300, image::Rgba([255, 0, 0, 255]));
    shot.save(data.join("shot.png")).unwrap();

    fake_tool(&bin_dir, "adb", DIRECT_ADB);
    fake_tool(&bin_dir, "xcrun", DIRECT_XCRUN);
    fake_tool(&bin_dir, "idb", DIRECT_IDB);

    let config = dir.path().join("config.json");
    fs::write(&config, r#"{"settle_ms":0}"#).unwrap();

    dir
}

fn direct_env(fixture: &tempfile::TempDir) -> Vec<(String, String)> {
    vec![
        (
            "PATH".to_string(),
            format!("{}:/usr/bin:/bin", fixture.path().join("bin").display()),
        ),
        (
            "HOME".to_string(),
            fixture.path().join("home").display().to_string(),
        ),
        (
            "PHONECUT_CONFIG".to_string(),
            fixture.path().join("config.json").display().to_string(),
        ),
        (
            "PHONECUT_CACHE_PATH".to_string(),
            fixture.path().join("refs.json").display().to_string(),
        ),
        (
            "FAKE_LOG".to_string(),
            fixture.path().join("adb.log").display().to_string(),
        ),
        (
            "FAKE_DIR".to_string(),
            fixture.path().join("data").display().to_string(),
        ),
        ("RUST_LOG".to_string(), "error".to_string()),
        ("PHONECUT_ANDROID_FAST_PATH".to_string(), "0".to_string()),
        ("PHONECUT_ANDROID_DAEMON".to_string(), "0".to_string()),
    ]
}

fn run_direct(fixture: &tempfile::TempDir, args: &[&str]) -> std::process::Output {
    let mut cmd = bin();
    cmd.args(args);
    for (key, value) in direct_env(fixture) {
        cmd.env(key, value);
    }
    cmd.output().unwrap()
}

#[test]
fn direct_cli_tree_then_tap_uses_persisted_ref() {
    let fixture = direct_fixture();
    let tree = run_direct(&fixture, &["tree"]);
    assert!(
        tree.status.success(),
        "tree failed: {}",
        String::from_utf8_lossy(&tree.stderr)
    );
    let tree_stdout = String::from_utf8_lossy(&tree.stdout);
    assert!(tree_stdout.contains("[1]"), "stdout: {tree_stdout}");
    assert!(tree_stdout.contains("Save"), "stdout: {tree_stdout}");
    assert!(
        fixture.path().join("refs.json").exists(),
        "cache was not written"
    );

    let tap = run_direct(&fixture, &["tap", "1"]);
    assert!(
        tap.status.success(),
        "tap failed: {}",
        String::from_utf8_lossy(&tap.stderr)
    );
    let log = fs::read_to_string(fixture.path().join("adb.log")).unwrap();
    assert!(log.contains("input tap 200 150"), "adb log: {log}");
}

#[test]
fn direct_cli_type_screenshot_and_logs() {
    let fixture = direct_fixture();
    assert!(run_direct(&fixture, &["tree"]).status.success());

    let typed = run_direct(&fixture, &["type", "1", "hello world", "--submit"]);
    assert!(
        typed.status.success(),
        "type failed: {}",
        String::from_utf8_lossy(&typed.stderr)
    );
    let log = fs::read_to_string(fixture.path().join("adb.log")).unwrap();
    assert!(log.contains("input text hello%sworld"), "adb log: {log}");
    assert!(log.contains("input keyevent 66"), "adb log: {log}");

    let shot_path = fixture.path().join("shot.png");
    let shot = run_direct(
        &fixture,
        &[
            "screenshot",
            "-o",
            &shot_path.to_string_lossy(),
            "--max-dimension",
            "200",
        ],
    );
    assert!(
        shot.status.success(),
        "screenshot failed: {}",
        String::from_utf8_lossy(&shot.stderr)
    );
    let decoded = image::load_from_memory(&fs::read(&shot_path).unwrap()).unwrap();
    assert_eq!(decoded.dimensions(), (200, 150));

    let logs = run_direct(
        &fixture,
        &[
            "logs",
            "--package",
            "com.example.app",
            "--level",
            "error",
            "--tail",
            "50",
        ],
    );
    assert!(
        logs.status.success(),
        "logs failed: {}",
        String::from_utf8_lossy(&logs.stderr)
    );
    let logs_stdout = String::from_utf8_lossy(&logs.stdout);
    assert!(
        logs_stdout.contains("fatal com.example.app"),
        "logs: {logs_stdout}"
    );
    assert!(
        !logs_stdout.contains("warn com.example.app"),
        "logs: {logs_stdout}"
    );
}

#[test]
fn direct_cli_missing_cache_mentions_tree() {
    let fixture = direct_fixture();
    let out = run_direct(&fixture, &["tap", "1"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("phonecut tree"), "stderr: {stderr}");
}

#[test]
fn refs_list_json_empty_cache() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("refs.json");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let config = dir.path().join("config.json");
    fs::write(&config, r#"{"settle_ms":0}"#).unwrap();

    let out = bin()
        .arg("refs")
        .arg("list")
        .arg("--json")
        .env("PHONECUT_CACHE_PATH", &cache)
        .env("PHONECUT_CONFIG", &config)
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["path"], cache.display().to_string());
    assert_eq!(value["refs"].as_array().unwrap().len(), 0);
}

#[test]
fn refs_list_json_before_and_after_subcommand() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("refs.json");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let config = dir.path().join("config.json");
    fs::write(&config, r#"{"settle_ms":0}"#).unwrap();

    // Pre-populate the cache.
    let store: serde_json::Value = serde_json::json!({
        "emulator-5554": [
            {"ref_id": 1, "x1": 100, "y1": 100, "x2": 300, "y2": 200}
        ]
    });
    fs::write(&cache, serde_json::to_string(&store).unwrap()).unwrap();

    for args in [["refs", "list", "--json"], ["--json", "refs", "list"]] {
        let out = bin()
            .args(args)
            .env("PHONECUT_CACHE_PATH", &cache)
            .env("PHONECUT_CONFIG", &config)
            .env("HOME", &home)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "args: {:?} stdout: {} stderr: {}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(value["path"], cache.display().to_string());
        let refs = value["refs"].as_array().unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0]["device"], "emulator-5554");
        assert_eq!(refs[0]["ref_id"], 1);
        assert_eq!(refs[0]["x1"], 100);
        assert_eq!(refs[0]["y1"], 100);
        assert_eq!(refs[0]["x2"], 300);
        assert_eq!(refs[0]["y2"], 200);
    }
}

#[test]
fn refs_clear_json_all_devices() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("refs.json");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let config = dir.path().join("config.json");
    fs::write(&config, r#"{"settle_ms":0}"#).unwrap();

    let store: serde_json::Value = serde_json::json!({
        "emulator-5554": [
            {"ref_id": 1, "x1": 100, "y1": 100, "x2": 300, "y2": 200}
        ],
        "00000000-0000-0000-0000-000000000001": [
            {"ref_id": 1, "x1": 1, "y1": 1, "x2": 2, "y2": 3}
        ]
    });
    fs::write(&cache, serde_json::to_string(&store).unwrap()).unwrap();

    let out = bin()
        .arg("refs")
        .arg("clear")
        .arg("--json")
        .env("PHONECUT_CACHE_PATH", &cache)
        .env("PHONECUT_CONFIG", &config)
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["cleared"], 2);
    assert!(value["device"].is_null());
}

#[test]
fn refs_clear_json_single_device() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("refs.json");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let config = dir.path().join("config.json");
    fs::write(&config, r#"{"settle_ms":0}"#).unwrap();

    let store: serde_json::Value = serde_json::json!({
        "emulator-5554": [
            {"ref_id": 1, "x1": 100, "y1": 100, "x2": 300, "y2": 200},
            {"ref_id": 2, "x1": 100, "y1": 220, "x2": 300, "y2": 280}
        ],
        "00000000-0000-0000-0000-000000000001": [
            {"ref_id": 1, "x1": 1, "y1": 1, "x2": 2, "y2": 3}
        ]
    });
    fs::write(&cache, serde_json::to_string(&store).unwrap()).unwrap();

    let out = bin()
        .arg("refs")
        .arg("clear")
        .arg("--device")
        .arg("emulator-5554")
        .arg("--json")
        .env("PHONECUT_CACHE_PATH", &cache)
        .env("PHONECUT_CONFIG", &config)
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["cleared"], 2);
    assert_eq!(value["device"], "emulator-5554");
}

#[test]
fn refs_clear_json_empty_cache() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("refs.json");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let config = dir.path().join("config.json");
    fs::write(&config, r#"{"settle_ms":0}"#).unwrap();

    let out = bin()
        .arg("refs")
        .arg("clear")
        .arg("--json")
        .env("PHONECUT_CACHE_PATH", &cache)
        .env("PHONECUT_CONFIG", &config)
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["cleared"], 0);
    assert!(value["device"].is_null());
}

#[test]
fn refs_clear_json_malformed_cache() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("refs.json");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let config = dir.path().join("config.json");
    fs::write(&config, r#"{"settle_ms":0}"#).unwrap();
    fs::write(&cache, "{ not json").unwrap();

    let out = bin()
        .arg("refs")
        .arg("clear")
        .arg("--json")
        .env("PHONECUT_CACHE_PATH", &cache)
        .env("PHONECUT_CONFIG", &config)
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "expected failure, got success. stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["ok"], false);
    assert!(value["error"].is_string());
    assert!(!value["error"].as_str().unwrap().is_empty());
}

#[test]
fn refs_text_output_unchanged_without_json() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("refs.json");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let config = dir.path().join("config.json");
    fs::write(&config, r#"{"settle_ms":0}"#).unwrap();

    let store: serde_json::Value = serde_json::json!({
        "emulator-5554": [
            {"ref_id": 1, "x1": 100, "y1": 100, "x2": 300, "y2": 200}
        ]
    });
    fs::write(&cache, serde_json::to_string(&store).unwrap()).unwrap();

    let out = bin()
        .arg("refs")
        .arg("list")
        .env("PHONECUT_CACHE_PATH", &cache)
        .env("PHONECUT_CONFIG", &config)
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("DEVICE"), "stdout: {stdout}");
    assert!(stdout.contains("emulator-5554"), "stdout: {stdout}");
    assert!(stdout.contains("1"), "stdout: {stdout}");
    assert!(
        !stdout.starts_with("{"),
        "text output should not be JSON: {stdout}"
    );
}
