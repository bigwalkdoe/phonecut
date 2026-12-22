use base64::Engine as _;
use image::GenericImageView;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

const IOS_UUID: &str = "AAAAAAAA-0000-0000-0000-000000000001";

fn write_executable(path: &Path, content: &str) {
    std::fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).unwrap();
    }
}

fn make_fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();

    let ui_xml = dir.path().join("ui.xml");
    std::fs::write(
        &ui_xml,
        r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy>
  <node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="com.example.app" content-desc="" clickable="false" enabled="true" focused="false" checked="false" bounds="[0,0][400,300]">
    <node index="0" text="Save" resource-id="com.example:id/save" class="android.widget.Button" package="com.example.app" content-desc="" clickable="true" enabled="true" focused="false" checked="false" bounds="[100,100][300,200]" />
    <node index="1" text="Cancel" resource-id="com.example:id/cancel" class="android.widget.Button" package="com.example.app" content-desc="" clickable="true" enabled="true" focused="false" checked="false" bounds="[100,220][300,280]" />
  </node>
</hierarchy>"#,
    )
    .unwrap();

    let shot_path = dir.path().join("shot.png");
    let img = image::RgbaImage::from_pixel(400, 300, image::Rgba([20, 30, 40, 255]));
    img.save(&shot_path).unwrap();

    let adb_log = dir.path().join("adb.log");
    std::fs::write(&adb_log, "").unwrap();

    let adb = bin_dir.join("adb");
    let adb_script = format!(
        r#"#!/bin/sh
printf '%s\n' "$*" >> "{log}"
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
    cat "{ui}"
    ;;
  *"dumpsys window windows"*)
    printf 'mCurrentFocus=Window{{u0a123/com.example.app/.MainActivity l 1 2}}\n'
    ;;
  *"exec-out screencap -p"*)
    cat "{shot}"
    ;;
  *"input tap"*|*"input swipe"*|*"input text"*|*"input keyevent"*|*"monkey -p"*)
    exit 0
    ;;
  *"am force-stop"*|*"pm clear"*|*"am start"*)
    exit 0
    ;;
  *)
    printf 'fake adb: unhandled: %s\n' "$*" >&2
    exit 1
    ;;
esac
"#,
        log = adb_log.display(),
        ui = ui_xml.display(),
        shot = shot_path.display(),
    );
    write_executable(&adb, &adb_script);

    let xcrun = bin_dir.join("xcrun");
    let xcrun_script = format!(
        r#"#!/bin/sh
printf '%s\n' "$*" >> "{log}"
case "$*" in
  *"simctl list devices booted --json"*)
    cat <<'JSON'
{{
  "devices": {{
    "com.apple.CoreSimulator.SimRuntime.iOS-17-2": [
      {{
        "udid": "{uuid}",
        "name": "iPhone 14",
        "state": "Booted",
        "isAvailable": true
      }}
    ]
  }}
}}
JSON
    ;;
  *)
    exit 0
    ;;
esac
"#,
        log = dir.path().join("xcrun.log").display(),
        uuid = IOS_UUID,
    );
    write_executable(&xcrun, &xcrun_script);

    let idb = bin_dir.join("idb");
    write_executable(&idb, "#!/bin/sh\nexit 0\n");

    let config_path = dir.path().join("config.json");
    std::fs::write(
        &config_path,
        r#"{"settle_ms": 0, "deny_packages": ["com.denied"]}"#,
    )
    .unwrap();

    (dir, bin_dir, config_path)
}

fn prepend_path(bin_dir: &Path) -> String {
    let old = std::env::var("PATH").unwrap_or_default();
    format!("{}:/usr/bin:/bin:{}", bin_dir.display(), old)
}

#[tokio::test]
async fn serve_stdio_end_to_end_with_fake_adb_and_simctl() {
    let (_dir, bin_dir, config_path) = make_fixture();
    let adb_log = _dir.path().join("adb.log");

    let mut child = Command::new(env!("CARGO_BIN_EXE_phonecut"))
        .arg("serve")
        .env("PHONECUT_CONFIG", &config_path)
        .env("HOME", _dir.path())
        .env("PATH", prepend_path(&bin_dir))
        .env_remove("RUST_LOG")
        .env("PHONECUT_ANDROID_FAST_PATH", "0")
        .env("PHONECUT_ANDROID_DAEMON", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn phonecut serve");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");

    let messages = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"mobile_list_devices","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"mobile_get_ui_tree","arguments":{"device_id":"emulator-5554"}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"mobile_screenshot","arguments":{"device_id":"emulator-5554","max_dimension":200}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"mobile_tap","arguments":{"device_id":"emulator-5554","ref_id":1}}}),
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"mobile_app_control","arguments":{"device_id":"emulator-5554","action":"launch","target":"com.denied"}}}),
    ];

    let mut input = String::new();
    for msg in &messages {
        input.push_str(&serde_json::to_string(msg).unwrap());
        input.push('\n');
    }
    stdin.write_all(input.as_bytes()).await.unwrap();
    drop(stdin); // close stdin so server exits

    let mut out_lines = Vec::new();
    let mut lines = BufReader::new(stdout).lines();
    while let Some(line) = lines.next_line().await.unwrap() {
        if !line.trim().is_empty() {
            out_lines.push(line);
        }
    }

    let mut err_bytes = Vec::new();
    let mut err_reader = BufReader::new(stderr);
    tokio::io::AsyncReadExt::read_to_end(&mut err_reader, &mut err_bytes)
        .await
        .unwrap();
    let _stderr_text = String::from_utf8_lossy(&err_bytes);

    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("phonecut serve timed out")
        .expect("wait child");
    assert!(
        status.success(),
        "serve should exit success, stderr: {_stderr_text}"
    );

    // All stdout lines must parse as JSON and be single-line JSON objects.
    let mut responses: Vec<Value> = Vec::new();
    for line in &out_lines {
        let v: Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("stdout line is not JSON: {e}; line={line:?}"));
        assert!(v.is_object(), "each stdout line must be a JSON object");
        responses.push(v);
    }

    // Exactly 7 responses (notification has no response).
    assert_eq!(
        responses.len(),
        7,
        "expected 7 responses, got: {responses:?}"
    );

    // Map by id, no error keys.
    let mut by_id: std::collections::BTreeMap<i64, Value> = std::collections::BTreeMap::new();
    for r in &responses {
        assert!(r.get("error").is_none(), "unexpected JSON-RPC error: {r}");
        let id = r["id"].as_i64().expect("id i64");
        by_id.insert(id, r.clone());
    }
    for id in 1..=7 {
        assert!(by_id.contains_key(&id), "missing response for id {id}");
    }

    // id 2: tools/list has 8 exact names.
    let tools = by_id[&2]["result"]["tools"]
        .as_array()
        .expect("tools array");
    let mut names: Vec<String> = tools
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    let mut expected = vec![
        "mobile_app_control",
        "mobile_batch_actions",
        "mobile_capture_frames",
        "mobile_get_logs",
        "mobile_get_ui_tree",
        "mobile_input_text",
        "mobile_install_apk",
        "mobile_list_devices",
        "mobile_onboarding",
        "mobile_pull_file",
        "mobile_push_file",
        "mobile_screenshot",
        "mobile_scroll_to",
        "mobile_stay_awake",
        "mobile_swipe_or_key",
        "mobile_tap",
        "mobile_uninstall_apk",
        "mobile_wait_for",
    ];
    expected.sort();
    assert_eq!(names, expected, "tool names mismatch");

    // id 3: list_devices contains Android emulator-5554 and iOS UUID.
    let devices_text = by_id[&3]["result"]["content"][0]["text"]
        .as_str()
        .expect("devices text");
    let devices: Vec<Value> = serde_json::from_str(devices_text).expect("devices json array");
    assert!(
        devices
            .iter()
            .any(|d| d["device_id"] == "emulator-5554" && d["platform"] == "android"),
        "missing android device: {devices_text}"
    );
    assert!(
        devices
            .iter()
            .any(|d| d["device_id"] == IOS_UUID && d["platform"] == "ios"),
        "missing ios device: {devices_text}"
    );

    // id 4: ui tree contains refs, labels, foreground.
    let tree_text = by_id[&4]["result"]["content"][0]["text"]
        .as_str()
        .expect("tree text");
    assert!(tree_text.contains("[1]"), "missing [1]: {tree_text}");
    assert!(tree_text.contains("Save"), "missing Save: {tree_text}");
    assert!(tree_text.contains("Cancel"), "missing Cancel: {tree_text}");
    assert!(
        tree_text.contains("Foreground: com.example.app/.MainActivity"),
        "missing foreground: {tree_text}"
    );

    // id 5: screenshot is image/png, base64 decodes to 200x150.
    let content0 = &by_id[&5]["result"]["content"][0];
    assert_eq!(content0["type"], "image");
    assert_eq!(content0["mimeType"], "image/png");
    let b64 = content0["data"].as_str().expect("base64 data");
    let png_bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .expect("valid base64");
    let img = image::load_from_memory(&png_bytes).expect("valid png");
    assert_eq!(
        img.dimensions(),
        (200, 150),
        "screenshot should be resized to 200x150"
    );

    // id 6: success and adb.log contains tap 200 150 (center of [100,100][300,200]).
    assert_ne!(
        by_id[&6]["result"]["isError"],
        json!(true),
        "tap should succeed: {}",
        by_id[&6]
    );
    let adb_log_text = std::fs::read_to_string(&adb_log).expect("adb.log readable");
    assert!(
        adb_log_text.contains("input tap 200 150"),
        "adb.log missing tap: {adb_log_text}"
    );

    // id 7: isError true and adb.log does NOT contain monkey -p com.denied.
    assert_eq!(
        by_id[&7]["result"]["isError"],
        json!(true),
        "denied launch should be isError"
    );
    assert!(
        !adb_log_text.contains("monkey -p com.denied"),
        "denied target must not be launched: {adb_log_text}"
    );
}

#[test]
fn cli_tree_then_tap_with_tree_flags() {
    let (_dir, bin_dir, config_path) = make_fixture();
    let cache_path = _dir.path().join("refs.json");
    let run_output = |args: &[&str]| {
        let envs = [
            ("PHONECUT_CONFIG", config_path.display().to_string()),
            ("PHONECUT_CACHE_PATH", cache_path.display().to_string()),
            ("HOME", _dir.path().display().to_string()),
            ("PATH", prepend_path(&bin_dir)),
            ("PHONECUT_ANDROID_FAST_PATH", "0".to_string()),
            ("PHONECUT_ANDROID_DAEMON", "0".to_string()),
        ];
        std::process::Command::new(env!("CARGO_BIN_EXE_phonecut"))
            .args(args)
            .envs(envs)
            .output()
            .expect("run phonecut")
    };
    let run = |args: &[&str]| {
        let output = run_output(args);
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).to_string()
    };

    let tree = run(&["tree", "--device", "emulator-5554", "--json"]);
    let tree_json: Value = serde_json::from_str(&tree).expect("tree json");
    let tree_markdown = tree_json["markdown"].as_str().expect("tree markdown");
    assert!(tree_markdown.contains("Save"), "{tree_markdown}");
    assert!(tree_markdown.contains("Cancel"), "{tree_markdown}");

    let tapped = run(&[
        "tap",
        "1",
        "--device",
        "emulator-5554",
        "--tree",
        "--settle-ms",
        "0",
    ]);
    assert!(tapped.contains("Tapped at"), "{tapped}");
    assert!(tapped.contains("android.widget.Button"), "{tapped}");
    assert!(tapped.contains("Save"), "{tapped}");

    let plain = run(&["tap", "1", "--device", "emulator-5554", "--settle-ms", "0"]);
    assert!(plain.contains("Tapped at"), "{plain}");
    assert!(
        !plain.contains("android.widget.Button"),
        "without --tree the action should not append a tree: {plain}"
    );

    let waited = run(&[
        "wait-for",
        "--device",
        "emulator-5554",
        "--text",
        "Save",
        "--timeout-ms",
        "0",
        "--poll-interval-ms",
        "0",
    ]);
    assert!(waited.contains("Found"), "{waited}");
    assert!(waited.contains("Save"), "{waited}");

    let missing = run_output(&[
        "wait-for",
        "--device",
        "emulator-5554",
        "--text",
        "Missing",
        "--timeout-ms",
        "0",
        "--poll-interval-ms",
        "0",
    ]);
    assert!(!missing.status.success(), "expected timeout failure");
    let missing = format!(
        "{}{}",
        String::from_utf8_lossy(&missing.stdout),
        String::from_utf8_lossy(&missing.stderr)
    );
    assert!(missing.contains("Timeout"), "{missing}");
    assert!(missing.contains("Foreground:"), "{missing}");

    let found = run(&[
        "scroll-to",
        "--device",
        "emulator-5554",
        "--text",
        "Save",
        "--max-swipes",
        "0",
        "--settle-ms",
        "0",
    ]);
    assert!(found.contains("Found"), "{found}");
    assert!(found.contains("Save"), "{found}");

    let missing = run(&[
        "scroll-to",
        "--device",
        "emulator-5554",
        "--text",
        "Missing",
        "--max-swipes",
        "1",
        "--settle-ms",
        "0",
    ]);
    assert!(missing.contains("NotFound"), "{missing}");
    assert!(missing.contains("Missing"), "{missing}");

    let log = std::fs::read_to_string(_dir.path().join("adb.log")).expect("adb.log");
    assert!(log.contains("input tap 200 150"), "{log}");
}

#[test]
fn cli_batch_executes_and_dry_runs() {
    let (_dir, bin_dir, config_path) = make_fixture();
    let cache_path = _dir.path().join("refs.json");
    let run_output = |args: &[&str]| {
        let envs = [
            ("PHONECUT_CONFIG", config_path.display().to_string()),
            ("PHONECUT_CACHE_PATH", cache_path.display().to_string()),
            ("HOME", _dir.path().display().to_string()),
            ("PATH", prepend_path(&bin_dir)),
            ("PHONECUT_ANDROID_FAST_PATH", "0".to_string()),
            ("PHONECUT_ANDROID_DAEMON", "0".to_string()),
        ];
        std::process::Command::new(env!("CARGO_BIN_EXE_phonecut"))
            .args(args)
            .envs(envs)
            .output()
            .expect("run phonecut")
    };

    let steps_path = _dir.path().join("steps.json");
    std::fs::write(
        &steps_path,
        r#"{"steps":[
            {"action":"tap","ref_id":1},
            {"action":"wait_for","text":"Save","timeout_ms":1000,"poll_interval_ms":0}
        ]}"#,
    )
    .unwrap();
    let steps_arg = steps_path.display().to_string();

    let completed = run_output(&[
        "batch",
        "--device",
        "emulator-5554",
        "--steps-json",
        &steps_arg,
        "--settle-ms",
        "0",
    ]);
    assert!(
        completed.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&completed.stderr)
    );
    let completed = String::from_utf8_lossy(&completed.stdout).to_string();
    assert!(completed.contains("Batch completed: 2/2"), "{completed}");
    assert!(completed.contains("Final tree:"), "{completed}");
    assert!(completed.contains("Save"), "{completed}");

    let dry = run_output(&[
        "batch",
        "--device",
        "emulator-5554",
        "--steps-json",
        &steps_arg,
        "--dry-run",
        "--settle-ms",
        "0",
    ]);
    assert!(
        dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry = String::from_utf8_lossy(&dry.stdout).to_string();
    assert!(dry.contains("Dry run: 2 step(s) planned"), "{dry}");
    assert!(dry.contains("wait_for text \"Save\""), "{dry}");
}
