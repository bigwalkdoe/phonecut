use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use phonecut::driver::android::AndroidDriver;
use phonecut::driver::{DeviceDriver, Rect};
use phonecut::pruner::prune_tree;
use phonecut::state::ref_cache::RefCache;
use phonecut::vision::annotate;

const XML: &str = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy><node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="com.example.app" content-desc="" clickable="false" enabled="true" focused="false" checked="false" bounds="[0,0][400,300]"><node index="1" text="Save" resource-id="com.example:id/save" class="android.widget.Button" package="com.example.app" content-desc="" clickable="true" enabled="true" focused="false" checked="false" bounds="[100,100][300,200]" /><node index="2" text="Cancel" resource-id="com.example:id/cancel" class="android.widget.Button" package="com.example.app" content-desc="" clickable="true" enabled="true" focused="false" checked="false" bounds="[100,220][300,280]" /></node></hierarchy>"#;

struct FakeAdb {
    dir: PathBuf,
    script: PathBuf,
    log: PathBuf,
}

impl Drop for FakeAdb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

impl FakeAdb {
    fn new(xml: &str, screenshot: &[u8]) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "phonecut-phase3-integration-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let xml_path = dir.join("ui.xml");
        let screenshot_path = dir.join("screenshot.png");
        let log = dir.join("adb.log");
        std::fs::write(&xml_path, xml).unwrap();
        std::fs::write(&screenshot_path, screenshot).unwrap();

        let script = dir.join("adb");
        let template = r#"#!/bin/sh
printf '%s\n' "$*" >> __LOG__
case "$*" in
  "devices -l")
    printf 'List of devices attached\nemulator-5554\tdevice\tmodel:MockDevice\n'
    ;;
  *"getprop ro.build.version.release"*)
    printf '14\n'
    ;;
  *"wm size"*)
    printf 'Physical size: 400x300\n'
    ;;
  *"uiautomator dump /dev/tty"*)
    cat __XML__
    ;;
  *"dumpsys window windows"*)
    printf 'mCurrentFocus=Window{u0a123/com.example.app/.MainActivity l 1 2}\n'
    ;;
  *"exec-out screencap -p"*)
    cat __SCREENSHOT__
    ;;
  *"input tap"*|*"input swipe"*|*"input text"*|*"input keyevent"*)
    exit 0
    ;;
  *)
    printf 'fake adb: unimplemented: %s\n' "$*" >&2
    exit 1
    ;;
esac
"#;
        let content = template
            .replace("__LOG__", &log.to_string_lossy())
            .replace("__XML__", &xml_path.to_string_lossy())
            .replace("__SCREENSHOT__", &screenshot_path.to_string_lossy());
        std::fs::write(&script, content).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self { dir, script, log }
    }

    fn logged(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

fn solid_png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    let buffer = image::RgbaImage::from_pixel(width, height, image::Rgba(color));
    let mut cursor = std::io::Cursor::new(Vec::new());
    buffer
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
    cursor.into_inner()
}

#[tokio::test]
async fn driver_prune_refcache_annotate_and_tap_pipeline_works() {
    let screenshot = solid_png(400, 300, [10, 20, 30, 255]);
    let fake = FakeAdb::new(XML, &screenshot);
    let driver = AndroidDriver::with_adb(fake.script.clone());

    let dump = driver.dump_ui_tree("emulator-5554").await.unwrap();
    assert_eq!(dump.foreground, "com.example.app/.MainActivity");
    let root = dump.root;
    assert_eq!(
        driver.screen_size("emulator-5554").await.unwrap(),
        (400, 300)
    );

    let pruned = prune_tree(root, 400, 300);
    assert_eq!(pruned.root.class_name, "ViewGroup");
    assert_eq!(pruned.root.children.len(), 2);
    assert_eq!(pruned.root.children[0].text.as_deref(), Some("Save"));
    assert_eq!(pruned.root.children[1].text.as_deref(), Some("Cancel"));
    assert_eq!(
        pruned.refs,
        vec![
            (
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                }
            ),
            (
                2,
                Rect {
                    x1: 100,
                    y1: 220,
                    x2: 300,
                    y2: 280,
                }
            ),
        ]
    );
    assert!(pruned.markdown.contains("[1]"));
    assert!(pruned.markdown.contains("[2]"));
    assert!(pruned.markdown.contains("Save"));
    assert!(pruned.markdown.contains("Cancel"));

    let cache = RefCache::new();
    cache.insert("emulator-5554", &pruned.refs);
    let rect = cache
        .get("emulator-5554", 2)
        .expect("ref 2 should be cached");
    assert_eq!(
        rect,
        Rect {
            x1: 100,
            y1: 220,
            x2: 300,
            y2: 280,
        }
    );
    assert_eq!(rect.center(), (200, 250));

    let png = driver.screenshot_png("emulator-5554").await.unwrap();
    assert_eq!(png, screenshot);

    let annotated = annotate(&png, &pruned.refs, (400, 300), 200, true).unwrap();
    let image = image::load_from_memory(&annotated).unwrap().to_rgba8();
    assert_eq!(image.dimensions(), (200, 150));
    let bg = image::Rgba([10, 20, 30, 255]);
    assert!(image.get_pixel(50, 75) != &bg, "ref 1 box should be drawn");
    assert!(image.get_pixel(50, 125) != &bg, "ref 2 box should be drawn");
    assert_eq!(
        image.get_pixel(180, 60),
        &bg,
        "a far pixel must remain unchanged"
    );

    let (x, y) = rect.center();
    driver.tap("emulator-5554", x, y, false).await.unwrap();
    let log = fake.logged();
    assert!(log.contains("uiautomator dump /dev/tty"));
    assert!(log.contains("wm size"));
    assert!(log.contains("exec-out screencap -p"));
    assert!(log.contains("input tap 200 250"));
}
