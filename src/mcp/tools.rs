use anyhow::{bail, Context, Result};
use base64::Engine as _;
use schemars::JsonSchema;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::{Config, SettleProfile};
use crate::driver::{
    discovery_onboarding, is_ready, AppAction, DeviceInfo, DeviceKey, DriverManager,
    DynDeviceDriver, LogLevel, RawUiNode, SwipeDirection,
};
use crate::pruner::{diff_trees, prune_tree_opts, PrunedTree};
use crate::state::{ref_cache::RefCache, stats::StatsStore, tree_snapshot::TreeSnapshotStore};
use crate::vision;

/// Upper bound for a per-action settle delay.
const MAX_ACTION_SETTLE_MS: u64 = 5_000;

/// Maximum number of steps accepted by `mobile_batch_actions`.
pub const MAX_BATCH_STEPS: usize = 10;
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ToolContent {
    Text {
        text: String,
    },
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
}

impl ToolContent {}

#[derive(Debug, Clone, Serialize)]
pub struct ToolResult {
    pub content: Vec<ToolContent>,
    #[serde(rename = "isError")]
    pub is_error: bool,
}

impl ToolResult {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![ToolContent::Text { text: text.into() }],
            is_error: false,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            content: vec![ToolContent::Text { text: text.into() }],
            is_error: true,
        }
    }

    pub fn image_png_base64(data: String) -> Self {
        Self {
            content: vec![ToolContent::Image {
                data,
                mime_type: "image/png".to_string(),
            }],
            is_error: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

pub struct ToolExecutor {
    config: Config,
    manager: DriverManager,
    ref_cache: RefCache,
    snapshots: TreeSnapshotStore,
    stats: StatsStore,
}

impl ToolExecutor {
    pub fn new(config: Config) -> Self {
        let android = Arc::new(crate::driver::android::AndroidDriver::from_config(&config));
        Self::with_drivers(
            config,
            android,
            Arc::new(crate::driver::ios::IosDriver::new()),
        )
    }

    pub fn with_drivers(
        config: Config,
        android: Arc<dyn DynDeviceDriver>,
        ios: Arc<dyn DynDeviceDriver>,
    ) -> Self {
        Self::with_parts(
            config,
            DriverManager::new(android, ios),
            RefCache::new(),
            TreeSnapshotStore::new(),
            StatsStore::new(),
        )
    }

    /// Create an executor whose tree snapshots are persisted to `path`, so
    /// `diff_only` works across separate CLI processes.
    pub fn with_snapshot_path(config: Config, snapshot_path: PathBuf) -> Self {
        let android = Arc::new(crate::driver::android::AndroidDriver::from_config(&config));
        Self::with_parts(
            config,
            DriverManager::new(android, Arc::new(crate::driver::ios::IosDriver::new())),
            RefCache::new(),
            TreeSnapshotStore::with_path(snapshot_path),
            StatsStore::new(),
        )
    }

    fn with_parts(
        config: Config,
        manager: DriverManager,
        ref_cache: RefCache,
        snapshots: TreeSnapshotStore,
        stats: StatsStore,
    ) -> Self {
        Self {
            config,
            manager,
            ref_cache,
            snapshots,
            stats,
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn ref_cache(&self) -> &RefCache {
        &self.ref_cache
    }

    pub fn snapshots(&self) -> &TreeSnapshotStore {
        &self.snapshots
    }

    pub fn stats(&self) -> &StatsStore {
        &self.stats
    }

    pub fn load_refs(&self, device_id: &str, refs: &[(u32, crate::driver::Rect)]) {
        self.ref_cache.insert(device_id, refs);
    }

    pub fn list_tools() -> Value {
        json!({ "tools": tool_definitions() })
    }

    /// Resolve a device, returning structured onboarding on failure.
    pub async fn resolve_device(
        &self,
        device_id: Option<&str>,
    ) -> Result<String, crate::driver::ResolutionError> {
        self.manager.resolve_detail(device_id).await
    }

    pub async fn call(&self, name: &str, args: Value) -> Option<ToolResult> {
        self.stats.record_tool(name);
        let result = match name {
            "mobile_list_devices" => Some(self.handle_list_devices(args).await),
            "mobile_app_control" => Some(self.handle_app_control(args).await),
            "mobile_get_ui_tree" => Some(self.handle_get_ui_tree(args).await),
            "mobile_screenshot" => Some(self.handle_screenshot(args).await),
            "mobile_get_logs" => Some(self.handle_get_logs(args).await),
            "mobile_tap" => Some(self.handle_tap(args).await),
            "mobile_input_text" => Some(self.handle_input_text(args).await),
            "mobile_swipe_or_key" => Some(self.handle_swipe_or_key(args).await),
            "mobile_scroll_to" => Some(self.handle_scroll_to(args).await),
            "mobile_wait_for" => Some(self.handle_wait_for(args).await),
            "mobile_batch_actions" => Some(self.handle_batch_actions(args).await),
            "mobile_stay_awake" => Some(self.handle_stay_awake(args).await),
            "mobile_install_apk" => Some(self.handle_install_apk(args).await),
            "mobile_uninstall_apk" => Some(self.handle_uninstall_apk(args).await),
            "mobile_push_file" => Some(self.handle_push_file(args).await),
            "mobile_pull_file" => Some(self.handle_pull_file(args).await),
            "mobile_capture_frames" => Some(self.handle_capture_frames(args).await),
            "mobile_onboarding" => Some(self.handle_onboarding(args).await),
            _ => None,
        };
        result.map(|r| match r {
            Ok(v) => v,
            Err(e) => ToolResult::error(format!("{e:#}")),
        })
    }

    fn driver_for(&self, device_id: &str) -> &dyn DynDeviceDriver {
        self.manager.driver_for(device_id)
    }

    async fn settle(&self) {
        if self.config.settle_ms > 0 {
            tokio::time::sleep(Duration::from_millis(self.config.settle_ms)).await;
        }
    }

    /// Resolve the effective settle delay. An explicit per-call value wins;
    /// otherwise a platform profile is detected for the device, falling back
    /// to the profile default, then `config.settle_ms`.
    async fn resolve_settle_ms(&self, device_id: &str, provided: Option<u64>) -> u64 {
        if let Some(value) = provided {
            return value.clamp(0, MAX_ACTION_SETTLE_MS);
        }
        if let Some(name) = &self.config.settle_profile {
            if name == "config" {
                return self.config.settle_ms.clamp(0, MAX_ACTION_SETTLE_MS);
            }
            let profile = match name.as_str() {
                "ios_simulator" => Some(SettleProfile::IosSimulator),
                "android_usb" => Some(SettleProfile::AndroidUsb),
                "android_emulator" => Some(SettleProfile::AndroidEmulator),
                "android_wireless" => Some(SettleProfile::AndroidWireless),
                _ => None,
            };
            if let Some(profile) = profile {
                return profile.default_ms().clamp(0, MAX_ACTION_SETTLE_MS);
            }
        }
        let platform = if crate::driver::is_ios_device(device_id) {
            crate::driver::Platform::Ios
        } else {
            crate::driver::Platform::Android
        };
        let profile = SettleProfile::for_platform(&platform, device_id);
        profile.default_ms().clamp(0, MAX_ACTION_SETTLE_MS)
    }

    /// Poll pruned-tree hashes every 100ms until two consecutive hashes match
    /// or `max_ms` elapses. Returns the elapsed polling time in milliseconds.
    async fn wait_until_idle(&self, device_id: &str, max_ms: u64) -> Result<u64> {
        // Prefer event-driven on-device idle wait (TYPE_WINDOW_* + quiet window).
        let started = Instant::now();
        let quiet_ms = self.config.android_daemon_quiet_ms;
        let driver = self.driver_for(device_id);
        if let Ok(Some(_idle)) = driver.wait_idle(device_id, quiet_ms, max_ms).await {
            return Ok(started.elapsed().as_millis() as u64);
        }

        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        fn hash(text: &str) -> u64 {
            let mut hasher = DefaultHasher::new();
            text.hash(&mut hasher);
            hasher.finish()
        }

        let (_foreground, baseline) = self.capture_tree(device_id, true).await?;
        let mut last_hash = hash(&baseline.markdown);
        loop {
            let elapsed = started.elapsed().as_millis() as u64;
            if elapsed >= max_ms {
                return Ok(elapsed);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            let (_foreground, pruned) = self.capture_tree(device_id, true).await?;
            let current_hash = hash(&pruned.markdown);
            if current_hash == last_hash {
                return Ok(started.elapsed().as_millis() as u64);
            }
            last_hash = current_hash;
        }
    }

    /// Sleep for the per-action settle delay, then optionally capture and
    /// append a fresh UI tree. A tree-capture failure never discards the
    /// action result; it is reported as a warning instead.
    async fn finish_action(
        &self,
        device_id: &str,
        text: String,
        return_tree: bool,
        settle_ms: Option<u64>,
    ) -> Result<ToolResult> {
        let ms = self.resolve_settle_ms(device_id, settle_ms).await;
        let mut idle_ms: u64 = 0;
        if settle_ms.is_some() {
            // Explicit per-call settle always wins (compat).
            if ms > 0 {
                self.stats.record_settle(ms);
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
        } else if self.config.idle_detection {
            // Prefer daemon event-driven idle wait (fast path).
            let driver = self.driver_for(device_id);
            match driver
                .wait_idle(
                    device_id,
                    self.config.android_daemon_quiet_ms,
                    self.config.max_settle_ms,
                )
                .await
            {
                Ok(Some(_)) => {
                    idle_ms = 0; // daemon already waited
                }
                _ => {
                    if ms > 0 {
                        self.stats.record_settle(ms);
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                    }
                }
            }
        } else if ms > 0 {
            self.stats.record_settle(ms);
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        if !return_tree {
            return Ok(ToolResult::text(text));
        }
        match self.capture_tree(device_id, false).await {
            Ok((_foreground, pruned)) => {
                if idle_ms == 0 && self.config.idle_detection && settle_ms.is_some() {
                    idle_ms = self
                        .wait_until_idle(device_id, self.config.max_settle_ms)
                        .await
                        .unwrap_or(0);
                }
                let mut combined = text;
                if !combined.ends_with('\n') {
                    combined.push('\n');
                }
                if idle_ms > 0 {
                    combined.push_str(&format!("[idle: +{idle_ms}ms]\n"));
                }
                combined.push_str(&pruned.markdown);
                Ok(ToolResult::text(combined))
            }
            Err(err) => {
                let mut combined = text;
                if !combined.ends_with('\n') {
                    combined.push('\n');
                }
                combined.push_str(&format!(
                    "warning: could not capture tree after action: {err:#}"
                ));
                Ok(ToolResult::text(combined))
            }
        }
    }

    async fn handle_list_devices(&self, args: Value) -> Result<ToolResult> {
        let _args: ListDevicesArgs = parse_args(args)?;
        let (android, ios) = tokio::join!(
            self.manager.android().list_devices(),
            self.manager.ios().list_devices()
        );
        match (android, ios) {
            (Ok(mut a), Ok(i)) => {
                a.extend(i);
                Ok(ToolResult::text(serde_json::to_string_pretty(&a)?))
            }
            (Ok(a), Err(e)) => {
                tracing::warn!("ios device discovery failed: {e:#}");
                Ok(ToolResult::text(serde_json::to_string_pretty(&a)?))
            }
            (Err(e), Ok(i)) => {
                tracing::warn!("android device discovery failed: {e:#}");
                Ok(ToolResult::text(serde_json::to_string_pretty(&i)?))
            }
            (Err(ae), Err(ie)) => {
                bail!("device discovery failed: adb: {ae:#}; simctl: {ie:#}")
            }
        }
    }

    async fn handle_onboarding(&self, _args: Value) -> Result<ToolResult> {
        let devices = self.manager.discover_devices().await;
        let onboarding = discovery_onboarding(&devices);
        let not_ready: Vec<&DeviceInfo> = devices.iter().filter(|d| !is_ready(d)).collect();
        let payload = json!({
            "ready": onboarding.is_none(),
            "not_ready": not_ready,
            "onboarding": onboarding,
        });
        Ok(ToolResult::text(serde_json::to_string_pretty(&payload)?))
    }

    async fn capture_tree(
        &self,
        device_id: &str,
        include_non_interactive: bool,
    ) -> Result<(String, PrunedTree)> {
        let driver = self.driver_for(device_id);
        let dump = driver.dump_ui_tree(device_id).await?;
        let (w, h) = driver.screen_size(device_id).await?;
        let pruned = prune_tree_opts(dump.root, w, h, include_non_interactive);
        self.ref_cache.insert(device_id, &pruned.refs);
        self.stats
            .record_tree(dump.raw_bytes, pruned.markdown.len());
        Ok((dump.foreground, pruned))
    }

    async fn handle_get_ui_tree(&self, args: Value) -> Result<ToolResult> {
        let args: GetUiTreeArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let (foreground, pruned) = self
            .capture_tree(&device_id, args.include_non_interactive)
            .await?;
        let diff_mode = args.diff_only.unwrap_or(false);
        let previous = self.snapshots.get(&device_id);
        let text = if diff_mode {
            diff_trees(previous.as_ref(), &pruned).markdown
        } else {
            pruned.markdown.trim_end_matches('\n').to_string()
        };
        // Keep the snapshot current even for full-tree calls so the next
        // diff has something to compare against.
        self.snapshots.insert(device_id.clone(), pruned);
        let text = if diff_mode || foreground.trim().is_empty() {
            text
        } else {
            format!("Foreground: {}\n{text}", foreground.trim())
        };
        Ok(ToolResult::text(text))
    }

    async fn handle_screenshot(&self, args: Value) -> Result<ToolResult> {
        let args: ScreenshotArgs = parse_args(args)?;
        if args.max_dimension == 0 {
            bail!("max_dimension must be greater than 0");
        }
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let driver = self.driver_for(&device_id);
        let screen_size = driver.screen_size(&device_id).await?;
        let png = driver.screenshot_png(&device_id).await?;
        let refs = self.ref_cache.refs(&device_id);
        let annotated = vision::annotate(
            &png,
            &refs,
            screen_size,
            args.max_dimension,
            args.annotate_refs,
        )?;
        let data = base64::engine::general_purpose::STANDARD.encode(annotated);
        Ok(ToolResult::image_png_base64(data))
    }

    async fn handle_get_logs(&self, args: Value) -> Result<ToolResult> {
        let args: LogsArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let driver = self.driver_for(&device_id);
        let logs = driver
            .get_logs(
                &device_id,
                args.package_filter.as_deref(),
                args.level.into(),
                args.tail_lines,
            )
            .await?;
        Ok(ToolResult::text(logs))
    }

    async fn handle_app_control(&self, args: Value) -> Result<ToolResult> {
        let args: AppControlArgs = parse_args(args)?;
        let action: AppAction = args.action.into();
        self.config.check_package(&args.target)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let driver = self.driver_for(&device_id);
        let output = driver.app_control(&device_id, action, &args.target).await?;
        self.settle().await;
        let text = output.trim();
        if text.is_empty() {
            Ok(ToolResult::text("ok"))
        } else {
            Ok(ToolResult::text(text.to_string()))
        }
    }

    async fn handle_stay_awake(&self, args: Value) -> Result<ToolResult> {
        let args: StayAwakeArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        self.driver_for(&device_id)
            .set_stay_awake(&device_id, args.enabled)
            .await?;
        let text = if args.enabled {
            "Screen will stay awake while powered"
        } else {
            "Screen sleep behavior restored"
        };
        Ok(ToolResult::text(text))
    }

    async fn handle_install_apk(&self, args: Value) -> Result<ToolResult> {
        let args: InstallApkArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        self.driver_for(&device_id)
            .install_apk(&device_id, &args.local_path, args.replace)
            .await?;
        Ok(ToolResult::text("ok"))
    }

    async fn handle_uninstall_apk(&self, args: Value) -> Result<ToolResult> {
        let args: UninstallApkArgs = parse_args(args)?;
        self.config.check_package(&args.package)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        self.driver_for(&device_id)
            .uninstall_apk(&device_id, &args.package)
            .await?;
        Ok(ToolResult::text("ok"))
    }

    async fn handle_push_file(&self, args: Value) -> Result<ToolResult> {
        let args: PushFileArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        self.driver_for(&device_id)
            .push_file(&device_id, &args.local_path, &args.device_path)
            .await?;
        Ok(ToolResult::text("ok"))
    }

    async fn handle_pull_file(&self, args: Value) -> Result<ToolResult> {
        let args: PullFileArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        self.driver_for(&device_id)
            .pull_file(&device_id, &args.device_path, &args.local_path)
            .await?;
        Ok(ToolResult::text("ok"))
    }

    async fn handle_capture_frames(&self, args: Value) -> Result<ToolResult> {
        let args: CaptureFramesArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let driver = self.driver_for(&device_id);
        let screen_size = driver.screen_size(&device_id).await?;
        let fps = args.fps.clamp(1, 10);
        let count = (args.duration_seconds.max(1) * fps).min(60) as usize;
        let interval = Duration::from_millis(u64::from(1000 / fps));

        // Frame k starts at k*interval, sleeping only the remainder after the
        // previous capture, and each frame's host-side encode runs off the
        // capture loop so it overlaps with the next screenshot instead of
        // stacking a full interval on top of capture+encode time.
        let start = tokio::time::Instant::now();
        let mut encoders: Vec<tokio::task::JoinHandle<Result<String>>> = Vec::with_capacity(count);
        for index in 0..count {
            tokio::time::sleep_until(start + interval * index as u32).await;
            let png = driver.screenshot_png(&device_id).await?;
            let max_dimension = args.max_dimension;
            encoders.push(tokio::task::spawn_blocking(move || {
                let frame = vision::annotate(&png, &[], screen_size, max_dimension, false)?;
                Ok(base64::engine::general_purpose::STANDARD.encode(frame))
            }));
        }

        let mut content = Vec::with_capacity(count);
        for handle in encoders {
            let data = handle.await.context("encoding captured frame")??;
            content.push(ToolContent::Image {
                data,
                mime_type: "image/png".to_string(),
            });
        }
        Ok(ToolResult {
            content,
            is_error: false,
        })
    }

    async fn handle_tap(&self, args: Value) -> Result<ToolResult> {
        let args: TapArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let (x, y) = if let Some(ref_id) = args.ref_id {
            let rect = self.ref_cache.get(&device_id, ref_id).ok_or_else(|| {
                anyhow::anyhow!(
                    "unknown ref_id {ref_id} for device {device_id}; call mobile_get_ui_tree first"
                )
            })?;
            rect.center()
        } else {
            match (args.x, args.y) {
                (Some(x), Some(y)) => (x, y),
                _ => bail!("provide ref_id or both x and y"),
            }
        };
        let driver = self.driver_for(&device_id);
        driver.tap(&device_id, x, y, args.long_press).await?;
        let text = if args.long_press {
            format!("Long-pressed at ({x}, {y})")
        } else {
            format!("Tapped at ({x}, {y})")
        };
        self.finish_action(
            &device_id,
            text,
            args.return_tree.unwrap_or(false),
            args.settle_ms,
        )
        .await
    }

    async fn handle_input_text(&self, args: Value) -> Result<ToolResult> {
        let args: InputTextArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        if let Some(ref_id) = args.ref_id {
            let rect = self.ref_cache.get(&device_id, ref_id).ok_or_else(|| {
                anyhow::anyhow!(
                    "unknown ref_id {ref_id} for device {device_id}; call mobile_get_ui_tree first"
                )
            })?;
            let (x, y) = rect.center();
            let driver = self.driver_for(&device_id);
            driver.tap(&device_id, x, y, false).await?;
            if self.config.focus_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.config.focus_ms)).await;
            }
        }
        let driver = self.driver_for(&device_id);
        driver
            .input_text(&device_id, &args.text, args.submit)
            .await?;
        self.finish_action(
            &device_id,
            "Text entered".to_string(),
            args.return_tree.unwrap_or(false),
            args.settle_ms,
        )
        .await
    }

    async fn handle_swipe_or_key(&self, args: Value) -> Result<ToolResult> {
        let args: SwipeOrKeyArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let driver = self.driver_for(&device_id);
        let text = match (args.direction, args.key) {
            (Some(direction), None) => {
                let name = direction.as_name();
                driver
                    .swipe(&device_id, direction.into(), self.config.swipe_ms)
                    .await?;
                format!("Swiped {name}")
            }
            (None, Some(key)) => {
                let name = key.as_name();
                driver.press_key(&device_id, key.into()).await?;
                format!("Pressed {name}")
            }
            _ => bail!("provide exactly one of direction or key"),
        };
        self.finish_action(
            &device_id,
            text,
            args.return_tree.unwrap_or(false),
            args.settle_ms,
        )
        .await
    }

    async fn handle_scroll_to(&self, args: Value) -> Result<ToolResult> {
        let args: ScrollToArgs = parse_args(args)?;
        let device_id = self.resolve_device(args.device_id.as_deref()).await?;
        let text = args.text.as_deref();
        let resource_id = args.resource_id.as_deref();
        if text.is_none() == resource_id.is_none() {
            bail!("provide exactly one of text or resource_id");
        }
        let direction = args.direction.unwrap_or(SwipeDirectionArg::Down);
        let max_swipes = args.max_swipes.unwrap_or(5).clamp(0, 15);
        let settle_ms = self.resolve_settle_ms(&device_id, args.settle_ms).await;
        let driver = self.driver_for(&device_id);
        let mut swipes = 0u32;
        loop {
            let (_foreground, pruned) = self.capture_tree(&device_id, true).await?;
            if let Some((ref_id, node)) = find_scroll_target(&pruned, text, resource_id) {
                let mut out = format!(
                    "Found {} after {swipes} swipe(s).\n",
                    scroll_query_desc(text, resource_id)
                );
                out.push_str(&format_scroll_node(&node, ref_id));
                out.push_str("\n\n");
                out.push_str(pruned.markdown.trim_end());
                return Ok(ToolResult::text(out));
            }
            if swipes >= max_swipes {
                let mut out = format!(
                    "NotFound: no match for {} after {swipes} swipe(s) in {} (max_swipes={max_swipes}).\n\n",
                    scroll_query_desc(text, resource_id),
                    direction.as_name()
                );
                out.push_str(pruned.markdown.trim_end());
                return Ok(ToolResult::text(out));
            }
            driver
                .swipe(&device_id, direction.into(), self.config.swipe_ms)
                .await?;
            swipes += 1;
            if settle_ms > 0 {
                self.stats.record_settle(settle_ms);
                tokio::time::sleep(Duration::from_millis(settle_ms)).await;
            }
        }
    }

    async fn handle_wait_for(&self, args: Value) -> Result<ToolResult> {
        wait_for_exec(self, args).await
    }

    async fn handle_batch_actions(&self, args: Value) -> Result<ToolResult> {
        batch_exec(self, args).await
    }
}

async fn batch_exec(executor: &ToolExecutor, args: Value) -> Result<ToolResult> {
    let args: BatchArgs = parse_args(args)?;
    if args.steps.is_empty() {
        bail!("batch requires at least one step");
    }
    if args.steps.len() > MAX_BATCH_STEPS {
        bail!(
            "batch supports at most {MAX_BATCH_STEPS} steps (got {})",
            args.steps.len()
        );
    }
    validate_batch_steps(&args.steps)?;
    let device_id = executor.resolve_device(args.device_id.as_deref()).await?;
    let dry_run = args.dry_run.unwrap_or(executor.config.dry_run);
    let batch_settle = executor.resolve_settle_ms(&device_id, args.settle_ms).await;
    let return_tree = args.return_tree.unwrap_or(true);
    let return_diff = args.return_diff.unwrap_or(true);

    let keywords: Vec<String> = executor
        .config
        .confirm_keywords
        .iter()
        .map(|keyword| keyword.to_lowercase())
        .filter(|keyword| !keyword.is_empty())
        .collect();
    let resource_patterns: Vec<globset::Glob> = executor
        .config
        .confirm_resource_ids
        .iter()
        .map(|pattern| {
            globset::Glob::new(pattern)
                .with_context(|| format!("invalid confirm_resource_ids pattern {pattern:?}"))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;

    let (_baseline_foreground, baseline) = executor.capture_tree(&device_id, true).await?;

    if dry_run {
        let mut report = String::new();
        let mut blocked_step: Option<usize> = None;
        for (index, step) in args.steps.iter().enumerate() {
            let step_no = index + 1;
            match step {
                    BatchStep::Tap(step) => match step.ref_id {
                        Some(ref_id) => match find_node_by_ref(&baseline.root, ref_id) {
                            Some(node) => {
                                let reason = if args.confirm {
                                    None
                                } else {
                                    guardrail_reason(node, &keywords, &resource_patterns)
                                };
                                match reason {
                                    Some(reason) => {
                                        blocked_step.get_or_insert(step_no);
                                        report.push_str(&format!(
                                            "{step_no}. tap ref {ref_id} -> {}\n   BLOCKED: {reason}\n",
                                            format_scroll_node(node, Some(ref_id))
                                        ));
                                    }
                                    None => report.push_str(&format!(
                                        "{step_no}. tap ref {ref_id} -> {}\n",
                                        format_scroll_node(node, Some(ref_id))
                                    )),
                                }
                            }
                            None => {
                                blocked_step.get_or_insert(step_no);
                                report.push_str(&format!(
                                    "{step_no}. tap ref {ref_id} -> ref not present in the current tree (would fail)\n"
                                ));
                            }
                        },
                        None => report.push_str(&format!(
                            "{step_no}. tap ({}, {}) -> coordinate tap (guardrail cannot inspect coordinates)\n",
                            step.x.unwrap_or(0),
                            step.y.unwrap_or(0)
                        )),
                    },
                    BatchStep::InputText(step) => {
                        let target = step.ref_id.map(|id| format!("ref {id}")).unwrap_or_else(|| {
                            format!("({}, {})", step.x.unwrap_or(0), step.y.unwrap_or(0))
                        });
                        report.push_str(&format!(
                            "{step_no}. input_text {target} -> {:?}\n",
                            step.text
                        ));
                    }
                    BatchStep::SwipeOrKey(step) => {
                        let action = match (&step.direction, &step.key) {
                            (Some(direction), None) => format!("swipe {}", direction.as_name()),
                            (None, Some(key)) => format!("key {}", key.as_name()),
                            _ => "unknown action".to_string(),
                        };
                        report.push_str(&format!("{step_no}. {action}\n"));
                    }
                    BatchStep::WaitFor(step) => {
                        let query = match (&step.text, &step.resource_id) {
                            (Some(text), _) => format!("text {text:?}"),
                            (_, Some(resource_id)) => format!("resource_id {resource_id:?}"),
                            (None, None) => "nothing".to_string(),
                        };
                        let state = step.state.unwrap_or(WaitStateArg::Visible);
                        report.push_str(&format!(
                            "{step_no}. wait_for {query} ({})\n",
                            state.as_name()
                        ));
                    }
                }
        }

        let mut out = format!(
            "Dry run: {} step(s) planned, nothing executed.\n\n{}",
            args.steps.len(),
            report
        );
        match blocked_step {
            Some(step_no) => out.push_str(&format!(
                "\nResult: would abort before step {step_no}; no device changes were made.\n"
            )),
            None => out.push_str("\nResult: OK; no destructive-action blocks found.\n"),
        }
        return Ok(ToolResult::text(out));
    }

    let started = std::time::Instant::now();
    let mut summaries: Vec<String> = Vec::new();
    for (index, step) in args.steps.iter().enumerate() {
        let step_no = index + 1;
        if let Some(ref_id) = step_ref_id(step) {
            let (_foreground, pruned) = executor.capture_tree(&device_id, true).await?;
            if let BatchStep::Tap(_) = step {
                if !args.confirm {
                    if let Some(node) = find_node_by_ref(&pruned.root, ref_id) {
                        if let Some(reason) = guardrail_reason(node, &keywords, &resource_patterns)
                        {
                            return Err(batch_abort(
                                step_no,
                                args.steps.len(),
                                format!("destructive tap blocked by {reason}"),
                                &pruned,
                                &baseline,
                                return_tree,
                                return_diff,
                            ));
                        }
                    } else {
                        return Err(batch_abort(
                            step_no,
                            args.steps.len(),
                            format!("ref {ref_id} is not present in the current tree"),
                            &pruned,
                            &baseline,
                            return_tree,
                            return_diff,
                        ));
                    }
                }
            }
        }

        let tool_args = step_tool_args(step, batch_settle, &device_id);
        let outcome = match step {
            BatchStep::Tap(_) => executor.handle_tap(tool_args).await,
            BatchStep::InputText(_) => executor.handle_input_text(tool_args).await,
            BatchStep::SwipeOrKey(_) => executor.handle_swipe_or_key(tool_args).await,
            BatchStep::WaitFor(_) => executor.handle_wait_for(tool_args).await,
        };
        match outcome {
            Ok(result) => {
                let summary = first_non_empty_line(&tool_result_text(&result));
                summaries.push(format!("{step_no}. {summary}"));
            }
            Err(err) => {
                let message = format!("{err:#}");
                let (_foreground, pruned) = executor.capture_tree(&device_id, true).await?;
                return Err(batch_abort(
                    step_no,
                    args.steps.len(),
                    message,
                    &pruned,
                    &baseline,
                    return_tree,
                    return_diff,
                ));
            }
        }
    }

    let (_foreground, final_tree) = executor.capture_tree(&device_id, true).await?;
    let elapsed = started.elapsed();
    let mut out = format!(
        "Batch completed: {}/{} steps in {elapsed:?}.\n\n",
        args.steps.len(),
        args.steps.len()
    );
    for summary in &summaries {
        out.push_str(summary);
        out.push('\n');
    }
    if return_tree {
        out.push_str("\nFinal tree:\n");
        out.push_str(final_tree.markdown.trim_end());
        out.push('\n');
    }
    if return_diff {
        out.push_str("\nDiff vs batch start:\n");
        out.push_str(&render_diff(&baseline, &final_tree));
    }
    Ok(ToolResult::text(out))
}

fn validate_batch_steps(steps: &[BatchStep]) -> anyhow::Result<()> {
    for (index, step) in steps.iter().enumerate() {
        let step_no = index + 1;
        match step {
            BatchStep::Tap(step) => {
                let has_ref = step.ref_id.is_some();
                let has_coords = step.x.is_some() && step.y.is_some();
                if !has_ref && !has_coords {
                    bail!("step {step_no} (tap) requires ref_id or both x and y");
                }
            }
            BatchStep::InputText(_) => {}
            BatchStep::SwipeOrKey(step) => {
                if step.direction.is_some() == step.key.is_some() {
                    bail!("step {step_no} (swipe_or_key) requires exactly one of direction or key");
                }
            }
            BatchStep::WaitFor(step) => {
                if step.text.is_none() == step.resource_id.is_none() {
                    bail!("step {step_no} (wait_for) requires exactly one of text or resource_id");
                }
            }
        }
    }
    Ok(())
}

fn step_ref_id(step: &BatchStep) -> Option<u32> {
    match step {
        BatchStep::Tap(step) => step.ref_id,
        BatchStep::InputText(step) => step.ref_id,
        BatchStep::SwipeOrKey(_) | BatchStep::WaitFor(_) => None,
    }
}

fn step_tool_args(step: &BatchStep, batch_settle: u64, device_id: &str) -> Value {
    let settle = |provided: Option<u64>| provided.unwrap_or(batch_settle);
    match step {
        BatchStep::Tap(step) => json!({
            "device_id": device_id,
            "ref_id": step.ref_id,
            "x": step.x,
            "y": step.y,
            "long_press": step.long_press,
            "return_tree": false,
            "settle_ms": settle(step.settle_ms),
        }),
        BatchStep::InputText(step) => json!({
            "device_id": device_id,
            "ref_id": step.ref_id,
            "x": step.x,
            "y": step.y,
            "text": step.text,
            "submit": step.submit,
            "return_tree": false,
            "settle_ms": settle(step.settle_ms),
        }),
        BatchStep::SwipeOrKey(step) => json!({
            "device_id": device_id,
            "direction": step.direction.map(|direction| direction.as_name()),
            "key": step.key.map(|key| key.as_name()),
            "return_tree": false,
            "settle_ms": settle(step.settle_ms),
        }),
        BatchStep::WaitFor(step) => json!({
            "device_id": device_id,
            "text": step.text,
            "resource_id": step.resource_id,
            "state": step.state.map(|state| state.as_name()),
            "timeout_ms": step.timeout_ms,
            "poll_interval_ms": step.poll_interval_ms,
            "return_tree": false,
        }),
    }
}

fn guardrail_reason(
    node: &RawUiNode,
    keywords: &[String],
    resource_patterns: &[globset::Glob],
) -> Option<String> {
    for keyword in keywords {
        let matches = node
            .text
            .as_deref()
            .is_some_and(|value| value.to_lowercase().contains(keyword))
            || node
                .content_desc
                .as_deref()
                .is_some_and(|value| value.to_lowercase().contains(keyword));
        if matches {
            return Some(format!("matches confirm keyword {keyword:?}"));
        }
    }
    if let Some(resource_id) = node.resource_id.as_deref() {
        for pattern in resource_patterns {
            if pattern.compile_matcher().is_match(resource_id) {
                return Some(format!("matches confirm resource id pattern {pattern:?}"));
            }
        }
    }
    None
}

fn find_node_by_ref(root: &RawUiNode, target: u32) -> Option<&RawUiNode> {
    // Refs are assigned in DFS pre-order to clickable nodes only (matching
    // the pruner's `assign_refs`), starting at 1.
    let mut next_ref = 1u32;
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.clickable {
            if next_ref == target {
                return Some(node);
            }
            next_ref += 1;
        }
        for child in node.children.iter().rev() {
            stack.push(child);
        }
    }
    None
}

fn render_diff(previous: &PrunedTree, current: &PrunedTree) -> String {
    let diff = diff_trees(Some(previous), current);
    if diff.added + diff.modified + diff.removed == 0 {
        "No changes.".to_string()
    } else {
        diff.markdown
    }
}

fn tool_result_text(result: &ToolResult) -> String {
    result
        .content
        .iter()
        .find_map(|content| match content {
            ToolContent::Text { text } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_else(|| "tool returned no text".to_string())
}

fn first_non_empty_line(text: &str) -> String {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn batch_abort(
    step_no: usize,
    total: usize,
    message: impl AsRef<str>,
    latest: &PrunedTree,
    baseline: &PrunedTree,
    return_tree: bool,
    return_diff: bool,
) -> anyhow::Error {
    let message = message.as_ref();
    let mut out = format!("Batch aborted at step {step_no}/{total}: {message}\n\n");
    if return_tree {
        out.push_str("Latest tree:\n");
        out.push_str(latest.markdown.trim_end());
        out.push('\n');
    }
    if return_diff {
        out.push_str("\nDiff vs batch start:\n");
        out.push_str(&render_diff(baseline, latest));
    }
    anyhow::anyhow!(out)
}

fn scroll_query_desc(text: Option<&str>, resource_id: Option<&str>) -> String {
    match (text, resource_id) {
        (Some(value), _) => format!("text {value:?}"),
        (_, Some(value)) => format!("resource_id {value:?}"),
        (None, None) => "nothing".to_string(),
    }
}

async fn wait_for_exec(executor: &ToolExecutor, args: Value) -> Result<ToolResult> {
    let args: WaitForArgs = parse_args(args)?;
    let device_id = executor.resolve_device(args.device_id.as_deref()).await?;
    let text = args.text.as_deref();
    let resource_id = args.resource_id.as_deref();
    if text.is_none() == resource_id.is_none() {
        bail!("provide exactly one of text or resource_id");
    }
    let state = args.state.unwrap_or(WaitStateArg::Visible);
    let timeout_ms = resolve_wait_timeout(args.timeout_ms);
    let poll_interval_ms = resolve_wait_poll(args.poll_interval_ms);
    let return_tree = args.return_tree.unwrap_or(true);
    let started = std::time::Instant::now();
    loop {
        let (foreground, pruned) = executor.capture_tree(&device_id, true).await?;
        let found = find_wait_target(&pruned, text, resource_id);
        let satisfied = match state {
            WaitStateArg::Visible => found.is_some(),
            WaitStateArg::Gone => found.is_none(),
        };
        if satisfied {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let verb = if state == WaitStateArg::Visible {
                "Found"
            } else {
                "Gone"
            };
            let mut out = format!(
                "{verb} {} after {elapsed_ms}ms.\n",
                scroll_query_desc(text, resource_id)
            );
            if return_tree {
                out.push('\n');
                out.push_str(pruned.markdown.trim_end());
            }
            return Ok(ToolResult::text(out));
        }
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if elapsed_ms >= timeout_ms {
            let mut out = format!(
                    "Timeout: waiting for {} {} after {elapsed_ms}ms (timeout_ms={timeout_ms}).\nForeground: {}\n\n",
                    if state == WaitStateArg::Visible {
                        "for"
                    } else {
                        "for disappearance of"
                    },
                    scroll_query_desc(text, resource_id),
                    foreground.trim(),
                );
            out.push_str(pruned.markdown.trim_end());
            return Ok(ToolResult::error(out));
        }
        let remaining = timeout_ms - elapsed_ms;
        let sleep_ms = poll_interval_ms.min(remaining);
        if sleep_ms > 0 {
            tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
        }
    }
}

fn find_wait_target(
    tree: &PrunedTree,
    text: Option<&str>,
    resource_id: Option<&str>,
) -> Option<crate::driver::RawUiNode> {
    let text = text.map(|value| value.trim().to_lowercase());
    let resource_id = resource_id.map(|value| value.trim());
    fn walk(
        node: &crate::driver::RawUiNode,
        text: Option<&str>,
        resource_id: Option<&str>,
    ) -> Option<crate::driver::RawUiNode> {
        let resource_matches =
            resource_id.is_some_and(|wanted| node.resource_id.as_deref() == Some(wanted));
        let text_matches = text.is_some_and(|wanted| {
            node.text
                .as_deref()
                .is_some_and(|value| value.to_lowercase().contains(wanted))
                || node
                    .content_desc
                    .as_deref()
                    .is_some_and(|value| value.to_lowercase().contains(wanted))
        });
        if resource_matches || text_matches {
            return Some(node.clone());
        }
        node.children
            .iter()
            .find_map(|child| walk(child, text, resource_id))
    }
    walk(&tree.root, text.as_deref(), resource_id)
}

fn find_scroll_target(
    tree: &PrunedTree,
    text: Option<&str>,
    resource_id: Option<&str>,
) -> Option<(Option<u32>, crate::driver::RawUiNode)> {
    let text = text.map(|value| value.trim().to_lowercase());
    let resource_id = resource_id.map(|value| value.trim());
    fn walk(
        node: &crate::driver::RawUiNode,
        next_ref: &mut u32,
        text: Option<&str>,
        resource_id: Option<&str>,
    ) -> Option<(Option<u32>, crate::driver::RawUiNode)> {
        let ref_id = if node.clickable {
            let id = *next_ref;
            *next_ref += 1;
            Some(id)
        } else {
            None
        };
        let resource_matches =
            resource_id.is_some_and(|wanted| node.resource_id.as_deref() == Some(wanted));
        let text_matches = text.is_some_and(|wanted| {
            node.text
                .as_deref()
                .is_some_and(|value| value.trim().to_lowercase() == wanted)
                || node
                    .content_desc
                    .as_deref()
                    .is_some_and(|value| value.trim().to_lowercase() == wanted)
        });
        if resource_matches || text_matches {
            return Some((ref_id, node.clone()));
        }
        node.children
            .iter()
            .find_map(|child| walk(child, next_ref, text, resource_id))
    }
    let mut next_ref = 1u32;
    walk(&tree.root, &mut next_ref, text.as_deref(), resource_id)
}

fn format_scroll_node(node: &crate::driver::RawUiNode, ref_id: Option<u32>) -> String {
    let mut out = String::new();
    if let Some(id) = ref_id {
        out.push_str(&format!("[{id}] "));
    }
    out.push_str(&node.class_name);
    if let Some(text) = &node.text {
        out.push_str(&format!(" text={text:?}"));
    }
    if let Some(desc) = &node.content_desc {
        out.push_str(&format!(" content-desc={desc:?}"));
    }
    if let Some(resource_id) = &node.resource_id {
        out.push_str(&format!(" res={resource_id:?}"));
    }
    out.push_str(&format!(
        " bounds={},{},{},{}",
        node.bounds.x1, node.bounds.y1, node.bounds.x2, node.bounds.y2
    ));
    if node.clickable {
        out.push_str(" clickable");
    }
    if node.enabled {
        out.push_str(" enabled");
    }
    out
}

fn schema_for<T: JsonSchema>() -> Value {
    serde_json::to_value(schemars::schema_for!(T)).expect("schema serialization")
}

fn tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "mobile_list_devices",
            description: "List connected Android devices/emulators and booted iOS simulators.",
            input_schema: schema_for::<ListDevicesArgs>(),
        },
        ToolDefinition {
            name: "mobile_app_control",
            description: "Launch, stop, clear data, or open a deeplink on a device.",
            input_schema: schema_for::<AppControlArgs>(),
        },
        ToolDefinition {
            name: "mobile_get_ui_tree",
            description: "Dump the current UI tree for a device and refresh ref IDs.",
            input_schema: schema_for::<GetUiTreeArgs>(),
        },
        ToolDefinition {
            name: "mobile_screenshot",
            description:
                "Capture a device screenshot as PNG, optionally annotated with ref labels.",
            input_schema: schema_for::<ScreenshotArgs>(),
        },
        ToolDefinition {
            name: "mobile_get_logs",
            description: "Read recent device logs, optionally filtered by package and level.",
            input_schema: schema_for::<LogsArgs>(),
        },
        ToolDefinition {
            name: "mobile_tap",
            description: "Tap a UI element by ref_id or screen coordinates.",
            input_schema: schema_for::<TapArgs>(),
        },
        ToolDefinition {
            name: "mobile_input_text",
            description: "Type text into a device, optionally focusing a ref first.",
            input_schema: schema_for::<InputTextArgs>(),
        },
        ToolDefinition {
            name: "mobile_swipe_or_key",
            description: "Swipe in a direction or press a device key.",
            input_schema: schema_for::<SwipeOrKeyArgs>(),
        },
        ToolDefinition {
            name: "mobile_scroll_to",
            description:
                "Scroll until a text label or resource id appears, bounded by max_swipes.",
            input_schema: schema_for::<ScrollToArgs>(),
        },
        ToolDefinition {
            name: "mobile_wait_for",
            description:
                "Wait until a text label or resource id appears (or disappears), bounded by timeout_ms.",
            input_schema: schema_for::<WaitForArgs>(),
        },
        ToolDefinition {
            name: "mobile_batch_actions",
            description:
                "Run up to 10 ordered actions, aborting on failure, with optional dry-run and destructive-action guardrails.",
            input_schema: schema_for::<BatchArgs>(),
        },
        ToolDefinition {
            name: "mobile_stay_awake",
            description:
                "Keep the device screen awake while it is powered, or restore normal sleep.",
            input_schema: schema_for::<StayAwakeArgs>(),
        },
        ToolDefinition {
            name: "mobile_install_apk",
            description: "Install an APK on a device (pass --replace/-r when re-installing).",
            input_schema: schema_for::<InstallApkArgs>(),
        },
        ToolDefinition {
            name: "mobile_uninstall_apk",
            description: "Uninstall a package from a device.",
            input_schema: schema_for::<UninstallApkArgs>(),
        },
        ToolDefinition {
            name: "mobile_push_file",
            description: "Push a local host file to a path on the device.",
            input_schema: schema_for::<PushFileArgs>(),
        },
        ToolDefinition {
            name: "mobile_pull_file",
            description: "Pull a file from the device to a local host path.",
            input_schema: schema_for::<PullFileArgs>(),
        },
        ToolDefinition {
            name: "mobile_capture_frames",
            description:
                "Capture a short burst of screenshots as a frame sequence (poor man's video for display-only content).",
            input_schema: schema_for::<CaptureFramesArgs>(),
        },
        ToolDefinition {
            name: "mobile_onboarding",
            description: "Report whether a device is ready and, when not, onboarding steps for wireless or USB debugging.",
            input_schema: schema_for::<OnboardingArgs>(),
        },
    ]
}

fn parse_args<T: DeserializeOwned>(args: Value) -> Result<T> {
    serde_json::from_value(args).with_context(|| "invalid arguments")
}

fn default_max_dimension() -> u32 {
    1024
}

fn default_true() -> bool {
    true
}

fn default_level() -> LogLevelArg {
    LogLevelArg::Error
}

fn default_tail_lines() -> usize {
    50
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogLevelArg {
    #[default]
    Error,
    Warn,
    Info,
}

impl From<LogLevelArg> for LogLevel {
    fn from(value: LogLevelArg) -> Self {
        match value {
            LogLevelArg::Error => LogLevel::Error,
            LogLevelArg::Warn => LogLevel::Warn,
            LogLevelArg::Info => LogLevel::Info,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListDevicesArgs {}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct OnboardingArgs {}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetUiTreeArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub include_non_interactive: bool,
    #[serde(default)]
    pub diff_only: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScreenshotArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default = "default_max_dimension")]
    pub max_dimension: u32,
    #[serde(default = "default_true")]
    pub annotate_refs: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LogsArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub package_filter: Option<String>,
    #[serde(default = "default_level")]
    pub level: LogLevelArg,
    #[serde(default = "default_tail_lines")]
    pub tail_lines: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppActionArg {
    Launch,
    Stop,
    ClearData,
    OpenDeeplink,
}

impl From<AppActionArg> for AppAction {
    fn from(value: AppActionArg) -> Self {
        match value {
            AppActionArg::Launch => AppAction::Launch,
            AppActionArg::Stop => AppAction::Stop,
            AppActionArg::ClearData => AppAction::ClearData,
            AppActionArg::OpenDeeplink => AppAction::OpenDeeplink,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AppControlArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    pub action: AppActionArg,
    pub target: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct StayAwakeArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InstallApkArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    pub local_path: String,
    #[serde(default)]
    pub replace: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UninstallApkArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    pub package: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PushFileArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    pub local_path: String,
    pub device_path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PullFileArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    pub device_path: String,
    pub local_path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CaptureFramesArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    /// How many seconds to capture for.
    #[serde(default = "default_frame_seconds")]
    pub duration_seconds: u32,
    /// Frames per second, clamped to 1..=10.
    #[serde(default = "default_frame_fps")]
    pub fps: u32,
    #[serde(default = "default_max_dimension")]
    pub max_dimension: u32,
}

fn default_frame_seconds() -> u32 {
    3
}

fn default_frame_fps() -> u32 {
    2
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TapArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    #[schemars(default)]
    pub ref_id: Option<u32>,
    #[serde(default)]
    #[schemars(default)]
    pub x: Option<i32>,
    #[serde(default)]
    #[schemars(default)]
    pub y: Option<i32>,
    #[serde(default)]
    #[schemars(default)]
    pub long_press: bool,
    /// When true, capture and append the fresh UI tree after the tap.
    #[serde(default)]
    pub return_tree: Option<bool>,
    /// Per-action settle delay in milliseconds (default 350, clamped 0..=5000).
    #[serde(default)]
    pub settle_ms: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InputTextArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    #[schemars(default)]
    pub ref_id: Option<u32>,
    pub text: String,
    #[serde(default)]
    #[schemars(default)]
    pub submit: bool,
    /// When true, capture and append the fresh UI tree after typing.
    #[serde(default)]
    pub return_tree: Option<bool>,
    /// Per-action settle delay in milliseconds (default 350, clamped 0..=5000).
    #[serde(default)]
    pub settle_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SwipeDirectionArg {
    Up,
    Down,
    Left,
    Right,
}

impl From<SwipeDirectionArg> for SwipeDirection {
    fn from(value: SwipeDirectionArg) -> Self {
        match value {
            SwipeDirectionArg::Up => SwipeDirection::Up,
            SwipeDirectionArg::Down => SwipeDirection::Down,
            SwipeDirectionArg::Left => SwipeDirection::Left,
            SwipeDirectionArg::Right => SwipeDirection::Right,
        }
    }
}

impl SwipeDirectionArg {
    fn as_name(self) -> &'static str {
        match self {
            SwipeDirectionArg::Up => "up",
            SwipeDirectionArg::Down => "down",
            SwipeDirectionArg::Left => "left",
            SwipeDirectionArg::Right => "right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKeyArg {
    Back,
    Home,
    Enter,
}

impl From<DeviceKeyArg> for DeviceKey {
    fn from(value: DeviceKeyArg) -> Self {
        match value {
            DeviceKeyArg::Back => DeviceKey::Back,
            DeviceKeyArg::Home => DeviceKey::Home,
            DeviceKeyArg::Enter => DeviceKey::Enter,
        }
    }
}

impl DeviceKeyArg {
    fn as_name(self) -> &'static str {
        match self {
            DeviceKeyArg::Back => "back",
            DeviceKeyArg::Home => "home",
            DeviceKeyArg::Enter => "enter",
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SwipeOrKeyArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    #[schemars(default)]
    pub direction: Option<SwipeDirectionArg>,
    #[serde(default)]
    #[schemars(default)]
    pub key: Option<DeviceKeyArg>,
    /// When true, capture and append the fresh UI tree after the action.
    #[serde(default)]
    pub return_tree: Option<bool>,
    /// Per-action settle delay in milliseconds (default 350, clamped 0..=5000).
    #[serde(default)]
    pub settle_ms: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScrollToArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    /// Text to find (case-insensitive exact match against text/content-desc).
    #[serde(default)]
    pub text: Option<String>,
    /// Resource id to find (exact match).
    #[serde(default)]
    pub resource_id: Option<String>,
    /// Direction to swipe when the target is not visible (default "down").
    #[serde(default)]
    #[schemars(default)]
    pub direction: Option<SwipeDirectionArg>,
    /// Maximum swipes before giving up (default 5, clamped 0..=15).
    #[serde(default)]
    pub max_swipes: Option<u32>,
    /// Settle delay after each swipe in milliseconds (default 350, clamped 0..=5000).
    #[serde(default)]
    pub settle_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum WaitStateArg {
    Visible,
    Gone,
}

impl WaitStateArg {
    fn as_name(self) -> &'static str {
        match self {
            WaitStateArg::Visible => "visible",
            WaitStateArg::Gone => "gone",
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WaitForArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    /// Text to wait for (case-insensitive substring).
    #[serde(default)]
    pub text: Option<String>,
    /// Resource id to wait for (exact match).
    #[serde(default)]
    pub resource_id: Option<String>,
    /// Wait until the target is visible (default) or gone.
    #[serde(default)]
    pub state: Option<WaitStateArg>,
    /// Maximum wait in milliseconds (default 5000, clamped 0..=30000).
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// Poll interval in milliseconds (default 250, clamped 0..=60000).
    #[serde(default)]
    pub poll_interval_ms: Option<u64>,
    /// When true, include the final pruned tree (default true).
    #[serde(default)]
    pub return_tree: Option<bool>,
}

fn resolve_wait_timeout(provided: Option<u64>) -> u64 {
    provided.unwrap_or(5_000).clamp(0, 30_000)
}

fn resolve_wait_poll(provided: Option<u64>) -> u64 {
    provided.unwrap_or(250).clamp(0, 60_000)
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BatchArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    /// Ordered actions (1..=10).
    pub steps: Vec<BatchStep>,
    /// Default settle delay for non-wait steps (default 350, clamped 0..=5000).
    #[serde(default)]
    pub settle_ms: Option<u64>,
    /// Preview without executing; falls back to `dry_run` in config when omitted.
    #[serde(default)]
    pub dry_run: Option<bool>,
    /// Execute even when a step would be blocked by a destructive-action rule.
    #[serde(default)]
    pub confirm: bool,
    /// Include the final pruned tree (default true).
    #[serde(default)]
    pub return_tree: Option<bool>,
    /// Include a diff against the pre-batch tree (default true).
    #[serde(default)]
    pub return_diff: Option<bool>,
}

/// One ordered batch action. The `action` tag selects the variant and the
/// variant carries that action's full argument set.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BatchStep {
    Tap(TapStep),
    InputText(InputStep),
    SwipeOrKey(SwipeStep),
    WaitFor(WaitStep),
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TapStep {
    #[serde(default)]
    #[schemars(default)]
    pub ref_id: Option<u32>,
    #[serde(default)]
    #[schemars(default)]
    pub x: Option<i32>,
    #[serde(default)]
    #[schemars(default)]
    pub y: Option<i32>,
    #[serde(default)]
    #[schemars(default)]
    pub long_press: bool,
    /// Per-step settle delay; overrides the batch default.
    #[serde(default)]
    pub settle_ms: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InputStep {
    #[serde(default)]
    #[schemars(default)]
    pub ref_id: Option<u32>,
    #[serde(default)]
    #[schemars(default)]
    pub x: Option<i32>,
    #[serde(default)]
    #[schemars(default)]
    pub y: Option<i32>,
    pub text: String,
    #[serde(default)]
    #[schemars(default)]
    pub submit: bool,
    /// Per-step settle delay; overrides the batch default.
    #[serde(default)]
    pub settle_ms: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SwipeStep {
    #[serde(default)]
    #[schemars(default)]
    pub direction: Option<SwipeDirectionArg>,
    #[serde(default)]
    #[schemars(default)]
    pub key: Option<DeviceKeyArg>,
    /// Per-step settle delay; overrides the batch default.
    #[serde(default)]
    pub settle_ms: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WaitStep {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub resource_id: Option<String>,
    #[serde(default)]
    pub state: Option<WaitStateArg>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub poll_interval_ms: Option<u64>,
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::driver::{
        AppAction, DeviceInfo, DeviceKey, Platform, Rect, SwipeDirection, UiTreeDump,
    };
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;

    pub fn device(platform: Platform, id: &str) -> DeviceInfo {
        DeviceInfo {
            device_id: id.to_string(),
            platform,
            name: id.to_string(),
            state: "booted".to_string(),
            os_version: "1.0".to_string(),
        }
    }

    pub fn sample_tree() -> crate::driver::RawUiNode {
        crate::driver::RawUiNode {
            class_name: "android.widget.FrameLayout".to_string(),
            resource_id: None,
            text: None,
            content_desc: None,
            clickable: false,
            enabled: true,
            focused: false,
            checked: None,
            password: false,
            visible: true,
            bounds: Rect {
                x1: 0,
                y1: 0,
                x2: 400,
                y2: 300,
            },
            children: vec![crate::driver::RawUiNode {
                class_name: "android.widget.Button".to_string(),
                resource_id: None,
                text: Some("Save".to_string()),
                content_desc: None,
                clickable: true,
                enabled: true,
                focused: false,
                checked: None,
                password: false,
                visible: true,
                bounds: Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
                children: vec![],
            }],
        }
    }

    pub fn sample_button(text: &str) -> crate::driver::RawUiNode {
        crate::driver::RawUiNode {
            class_name: "android.widget.Button".to_string(),
            resource_id: None,
            text: Some(text.to_string()),
            content_desc: None,
            clickable: true,
            enabled: true,
            focused: false,
            checked: None,
            password: false,
            visible: true,
            bounds: Rect {
                x1: 100,
                y1: 200,
                x2: 300,
                y2: 300,
            },
            children: Vec::new(),
        }
    }

    pub fn sample_tree_with(label: &str, resource_id: Option<&str>) -> crate::driver::RawUiNode {
        let mut button = sample_button(label);
        button.resource_id = resource_id.map(str::to_string);
        crate::driver::RawUiNode {
            class_name: "android.widget.FrameLayout".to_string(),
            resource_id: None,
            text: None,
            content_desc: None,
            clickable: false,
            enabled: true,
            focused: false,
            checked: None,
            password: false,
            visible: true,
            bounds: Rect {
                x1: 0,
                y1: 0,
                x2: 400,
                y2: 300,
            },
            children: vec![button],
        }
    }

    pub fn sample_png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 0, 255]));
        let mut cursor = std::io::Cursor::new(Vec::new());
        img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
        cursor.into_inner()
    }

    /// A 4x4 solid PNG whose red channel encodes `value`, for ordering checks.
    pub fn sample_png_with_pixel(value: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([value, 0, 0, 255]));
        let mut cursor = std::io::Cursor::new(Vec::new());
        img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
        cursor.into_inner()
    }

    pub struct MockDriver {
        pub calls: Mutex<Vec<String>>,
        pub devices: Vec<DeviceInfo>,
        pub list_error: Option<String>,
        pub screen_size: Option<(i32, i32)>,
        pub foreground: String,
        pub tree: Option<crate::driver::RawUiNode>,
        pub tree_override: Mutex<Option<crate::driver::RawUiNode>>,
        pub tree_sequence: Mutex<Vec<crate::driver::RawUiNode>>,
        pub png: Vec<u8>,
        pub png_delay_ms: u64,
        pub vary_png: bool,
        pub png_counter: AtomicU32,
        pub logs: String,
        pub app_output: String,
    }

    impl Default for MockDriver {
        fn default() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                devices: Vec::new(),
                list_error: None,
                screen_size: Some((400, 300)),
                foreground: String::new(),
                tree: None,
                tree_override: Mutex::new(None),
                tree_sequence: Mutex::new(Vec::new()),
                png: Vec::new(),
                png_delay_ms: 0,
                vary_png: false,
                png_counter: AtomicU32::new(0),
                logs: String::new(),
                app_output: "Ok".to_string(),
            }
        }
    }

    impl MockDriver {
        pub fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        pub fn set_tree(&self, tree: crate::driver::RawUiNode) {
            *self.tree_override.lock().unwrap() = Some(tree);
        }

        fn record(&self, entry: String) {
            self.calls.lock().unwrap().push(entry);
        }
    }

    #[async_trait::async_trait]
    impl DynDeviceDriver for MockDriver {
        async fn list_devices(&self) -> anyhow::Result<Vec<DeviceInfo>> {
            self.record("list_devices".to_string());
            if let Some(msg) = &self.list_error {
                return Err(anyhow::anyhow!(msg.clone()));
            }
            Ok(self.devices.clone())
        }

        async fn screen_size(&self, device_id: &str) -> anyhow::Result<(i32, i32)> {
            self.record(format!("screen_size:{device_id}"));
            self.screen_size
                .ok_or_else(|| anyhow::anyhow!("no screen size"))
        }

        async fn dump_ui_tree(&self, device_id: &str) -> anyhow::Result<UiTreeDump> {
            self.record(format!("dump_ui_tree:{device_id}"));
            let tree = {
                let mut sequence = self.tree_sequence.lock().unwrap();
                if sequence.is_empty() {
                    self.tree_override
                        .lock()
                        .unwrap()
                        .clone()
                        .or_else(|| self.tree.clone())
                        .ok_or_else(|| anyhow::anyhow!("no tree"))?
                } else {
                    sequence.remove(0).clone()
                }
            };
            let raw_bytes = serde_json::to_string(&tree)
                .map(|value| value.len())
                .unwrap_or(0);
            Ok(UiTreeDump {
                foreground: self.foreground.clone(),
                raw_bytes,
                root: tree,
            })
        }

        async fn tap(
            &self,
            device_id: &str,
            x: i32,
            y: i32,
            long_press: bool,
        ) -> anyhow::Result<()> {
            self.record(format!("tap:{device_id}:{x}:{y}:{long_press}"));
            Ok(())
        }

        async fn input_text(
            &self,
            device_id: &str,
            text: &str,
            submit: bool,
        ) -> anyhow::Result<()> {
            self.record(format!("input_text:{device_id}:{text}:{submit}"));
            Ok(())
        }

        async fn swipe(
            &self,
            device_id: &str,
            direction: SwipeDirection,
            duration_ms: u64,
        ) -> anyhow::Result<()> {
            self.record(format!("swipe:{device_id}:{direction:?}:{duration_ms}"));
            Ok(())
        }

        async fn press_key(&self, device_id: &str, key: DeviceKey) -> anyhow::Result<()> {
            self.record(format!("press_key:{device_id}:{key:?}"));
            Ok(())
        }

        async fn app_control(
            &self,
            device_id: &str,
            action: AppAction,
            target: &str,
        ) -> anyhow::Result<String> {
            self.record(format!("app_control:{device_id}:{action:?}:{target}"));
            Ok(self.app_output.clone())
        }

        async fn set_stay_awake(&self, device_id: &str, enabled: bool) -> anyhow::Result<()> {
            self.record(format!("set_stay_awake:{device_id}:{enabled}"));
            Ok(())
        }

        async fn screenshot_png(&self, device_id: &str) -> anyhow::Result<Vec<u8>> {
            if self.png_delay_ms > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(self.png_delay_ms)).await;
            }
            self.record(format!("screenshot_png:{device_id}"));
            if self.vary_png {
                let value = self.png_counter.fetch_add(1, Ordering::Relaxed) as u8;
                Ok(sample_png_with_pixel(value))
            } else {
                Ok(self.png.clone())
            }
        }

        async fn foreground_package(&self, device_id: &str) -> anyhow::Result<String> {
            self.record(format!("foreground_package:{device_id}"));
            Ok(self.foreground.clone())
        }

        async fn get_logs(
            &self,
            device_id: &str,
            filter: Option<&str>,
            level: LogLevel,
            tail: usize,
        ) -> anyhow::Result<String> {
            self.record(format!("get_logs:{device_id}:{filter:?}:{level:?}:{tail}"));
            Ok(self.logs.clone())
        }

        async fn install_apk(
            &self,
            device_id: &str,
            local_path: &str,
            replace: bool,
        ) -> anyhow::Result<()> {
            self.record(format!("install_apk:{device_id}:{local_path}:{replace}"));
            Ok(())
        }

        async fn uninstall_apk(&self, device_id: &str, package: &str) -> anyhow::Result<()> {
            self.record(format!("uninstall_apk:{device_id}:{package}"));
            Ok(())
        }

        async fn push_file(
            &self,
            device_id: &str,
            local_path: &str,
            device_path: &str,
        ) -> anyhow::Result<()> {
            self.record(format!("push_file:{device_id}:{local_path}:{device_path}"));
            Ok(())
        }

        async fn pull_file(
            &self,
            device_id: &str,
            device_path: &str,
            local_path: &str,
        ) -> anyhow::Result<()> {
            self.record(format!("pull_file:{device_id}:{device_path}:{local_path}"));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{
        device, sample_button, sample_png, sample_tree, sample_tree_with, MockDriver,
    };
    use super::*;
    use crate::config::Config;
    use crate::driver::{is_ios_device, DeviceInfo, Platform, Rect};
    use serde_json::json;
    use std::sync::Mutex;

    impl ToolContent {
        pub fn text(&self) -> &str {
            match self {
                ToolContent::Text { text } => text,
                ToolContent::Image { .. } => panic!("expected text content"),
            }
        }
    }

    fn tools_with(
        android: Arc<MockDriver>,
        ios: Arc<MockDriver>,
    ) -> (ToolExecutor, Arc<MockDriver>, Arc<MockDriver>) {
        let tools = ToolExecutor::with_drivers(
            Config::default(),
            android.clone() as Arc<dyn DynDeviceDriver>,
            ios.clone() as Arc<dyn DynDeviceDriver>,
        );
        (tools, android, ios)
    }

    fn tools_with_devices(
        android_devices: Vec<DeviceInfo>,
        ios_devices: Vec<DeviceInfo>,
    ) -> (ToolExecutor, Arc<MockDriver>, Arc<MockDriver>) {
        let android = Arc::new(MockDriver {
            devices: android_devices,
            ..Default::default()
        });
        let ios = Arc::new(MockDriver {
            devices: ios_devices,
            ..Default::default()
        });
        let tools = ToolExecutor::with_drivers(
            Config::default(),
            android.clone() as Arc<dyn DynDeviceDriver>,
            ios.clone() as Arc<dyn DynDeviceDriver>,
        );
        (tools, android, ios)
    }

    #[tokio::test]
    async fn omitted_device_id_resolves_single_android_device() {
        let (tools, android, _) =
            tools_with_devices(vec![device(Platform::Android, "emulator-5554")], vec![]);
        let result = tools
            .call("mobile_tap", json!({"x": 5, "y": 6}))
            .await
            .expect("result");
        assert!(!result.is_error);
        assert_eq!(
            android.calls(),
            vec![
                "list_devices".to_string(),
                "tap:emulator-5554:5:6:false".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn omitted_device_id_resolves_single_ios_simulator() {
        let udid = "00000000-0000-0000-0000-000000000001";
        let (tools, _, ios) = tools_with_devices(vec![], vec![device(Platform::Ios, udid)]);
        let result = tools
            .call("mobile_swipe_or_key", json!({"key": "home"}))
            .await
            .expect("result");
        assert!(!result.is_error);
        assert_eq!(
            ios.calls(),
            vec!["list_devices".to_string(), format!("press_key:{udid}:Home")]
        );
    }

    #[tokio::test]
    async fn omitted_device_id_errors_when_no_devices() {
        let (tools, _, _) = tools_with_devices(vec![], vec![]);
        let result = tools
            .call("mobile_tap", json!({"x": 1, "y": 2}))
            .await
            .expect("result");
        assert!(result.is_error);
        let text = result.content[0].text();
        assert!(text.contains("No Android devices or booted iOS simulators found"));
        assert!(text.contains("Wireless debugging"));
        assert!(text.contains("phonecut doctor"));
        assert!(
            text.contains("USB debugging"),
            "should hint at USB debugging: {text}"
        );
    }

    #[tokio::test]
    async fn onboarding_reports_no_ready_device_with_steps() {
        let (tools, _, _) = tools_with_devices(vec![], vec![]);
        let result = tools
            .call("mobile_onboarding", json!({}))
            .await
            .expect("result");
        assert!(!result.is_error);
        let parsed: serde_json::Value = serde_json::from_str(result.content[0].text()).unwrap();
        assert_eq!(parsed["ready"], false);
        assert_eq!(parsed["not_ready"].as_array().unwrap().len(), 0);
        let steps = parsed["onboarding"]["steps"].as_array().unwrap();
        assert!(steps
            .iter()
            .any(|s| s.as_str().unwrap().contains("Wireless debugging")));
        assert!(steps
            .iter()
            .any(|s| s.as_str().unwrap().contains("USB debugging")));
    }

    #[tokio::test]
    async fn onboarding_is_null_when_a_ready_device_exists() {
        let (tools, _, _) = tools_with_devices(
            vec![device(Platform::Android, "192.168.18.15:5555")],
            vec![],
        );
        let result = tools
            .call("mobile_onboarding", json!({}))
            .await
            .expect("result");
        assert!(!result.is_error);
        let parsed: serde_json::Value = serde_json::from_str(result.content[0].text()).unwrap();
        assert_eq!(parsed["ready"], true);
        assert!(parsed["onboarding"].is_null());
    }

    #[tokio::test]
    async fn omitted_device_id_errors_when_android_device_is_unauthorized() {
        let mut unauthorized = device(Platform::Android, "5H75BEQCNRTKLV5L");
        unauthorized.state = "unauthorized".to_string();
        let (tools, _, _) = tools_with_devices(vec![unauthorized], vec![]);
        let result = tools
            .call("mobile_tap", json!({"x": 1, "y": 2}))
            .await
            .expect("result");
        assert!(result.is_error);
        let text = result.content[0].text();
        assert!(text.contains("unauthorized"), "got: {text}");
        assert!(text.contains("5H75BEQCNRTKLV5L"), "got: {text}");
        assert!(text.contains("USB debugging"), "got: {text}");
    }

    #[tokio::test]
    async fn omitted_device_id_errors_when_multiple_devices() {
        let (tools, _, _) = tools_with_devices(
            vec![device(Platform::Android, "emulator-5554")],
            vec![device(
                Platform::Ios,
                "00000000-0000-0000-0000-000000000001",
            )],
        );
        let result = tools
            .call("mobile_tap", json!({"x": 1, "y": 2}))
            .await
            .expect("result");
        assert!(result.is_error);
        let text = result.content[0].text();
        assert!(text.contains("Multiple devices/simulators are connected"));
        assert!(text.contains("emulator-5554"));
        assert!(text.contains("00000000-0000-0000-0000-000000000001"));
    }

    #[tokio::test]
    async fn capture_frames_returns_multiple_images() {
        let android = Arc::new(MockDriver {
            devices: vec![device(Platform::Android, "emulator-5554")],
            png: sample_png(4, 4),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_capture_frames",
                json!({"duration_seconds": 1, "fps": 3}),
            )
            .await
            .expect("result");

        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(result.content.len(), 3);
        assert!(result
            .content
            .iter()
            .all(|c| matches!(c, ToolContent::Image { .. })));
        let calls = android.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|c| *c == "screenshot_png:emulator-5554")
                .count(),
            3
        );
    }

    #[tokio::test]
    async fn capture_frames_pace_against_the_schedule_not_capture_time() {
        let android = Arc::new(MockDriver {
            devices: vec![device(Platform::Android, "emulator-5554")],
            png: sample_png(4, 4),
            png_delay_ms: 150,
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let start = std::time::Instant::now();
        let result = tools
            .call(
                "mobile_capture_frames",
                json!({"device_id": "emulator-5554", "duration_seconds": 1, "fps": 2}),
            )
            .await
            .expect("result");
        let elapsed = start.elapsed();

        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(result.content.len(), 2);
        // Two frames at 2fps sit on a 500ms schedule; each capture costs
        // 150ms, so the burst should finish near 650ms. The old
        // capture-then-sleep(full interval) loop took 150+500+150 = 800ms.
        assert!(
            elapsed >= std::time::Duration::from_millis(645),
            "frames must not run faster than the schedule: {elapsed:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_millis(790),
            "inter-frame sleep must be deadline-based, not on top of capture time: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn capture_frames_encode_off_thread_and_preserve_order() {
        let android = Arc::new(MockDriver {
            devices: vec![device(Platform::Android, "emulator-5554")],
            vary_png: true,
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_capture_frames",
                json!({"device_id": "emulator-5554", "duration_seconds": 1, "fps": 5}),
            )
            .await
            .expect("result");

        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(result.content.len(), 5);
        for (index, content) in result.content.iter().enumerate() {
            let ToolContent::Image { data, .. } = content else {
                panic!("expected image content at index {index}, got {content:?}");
            };
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .expect("valid base64");
            let frame = image::load_from_memory(&bytes)
                .expect("valid png")
                .to_rgba8();
            assert_eq!(
                frame.get_pixel(0, 0).0[0],
                index as u8,
                "frame {index} arrived out of order"
            );
        }
    }

    #[tokio::test]
    async fn stay_awake_tool_calls_driver() {
        let (tools, android, _) =
            tools_with_devices(vec![device(Platform::Android, "emulator-5554")], vec![]);
        let result = tools
            .call("mobile_stay_awake", json!({"enabled": true}))
            .await
            .expect("result");
        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(
            android.calls(),
            vec![
                "list_devices".to_string(),
                "set_stay_awake:emulator-5554:true".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn install_apk_tool_calls_driver_with_replace() {
        let (tools, android, _) =
            tools_with_devices(vec![device(Platform::Android, "emulator-5554")], vec![]);
        let result = tools
            .call(
                "mobile_install_apk",
                json!({"local_path": "/tmp/app.apk", "replace": true}),
            )
            .await
            .expect("result");
        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(
            android.calls(),
            vec![
                "list_devices".to_string(),
                "install_apk:emulator-5554:/tmp/app.apk:true".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn uninstall_apk_tool_calls_driver() {
        let (tools, android, _) =
            tools_with_devices(vec![device(Platform::Android, "emulator-5554")], vec![]);
        let result = tools
            .call(
                "mobile_uninstall_apk",
                json!({"package": "com.example.app"}),
            )
            .await
            .expect("result");
        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(
            android.calls(),
            vec![
                "list_devices".to_string(),
                "uninstall_apk:emulator-5554:com.example.app".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn push_file_tool_calls_driver() {
        let (tools, android, _) =
            tools_with_devices(vec![device(Platform::Android, "emulator-5554")], vec![]);
        let result = tools
            .call(
                "mobile_push_file",
                json!({"local_path": "/tmp/local.cfg", "device_path": "/data/local/tmp/cfg"}),
            )
            .await
            .expect("result");
        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(
            android.calls(),
            vec![
                "list_devices".to_string(),
                "push_file:emulator-5554:/tmp/local.cfg:/data/local/tmp/cfg".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn pull_file_tool_calls_driver() {
        let (tools, android, _) =
            tools_with_devices(vec![device(Platform::Android, "emulator-5554")], vec![]);
        let result = tools
            .call(
                "mobile_pull_file",
                json!({"device_path": "/data/local/tmp/log.txt", "local_path": "/tmp/log.txt"}),
            )
            .await
            .expect("result");
        assert!(!result.is_error, "unexpected error: {result:?}");
        assert_eq!(
            android.calls(),
            vec![
                "list_devices".to_string(),
                "pull_file:emulator-5554:/data/local/tmp/log.txt:/tmp/log.txt".to_string()
            ]
        );
    }

    #[test]
    fn tools_list_contains_read_tools_with_object_schemas() {
        let value = ToolExecutor::list_tools();
        let tools = value["tools"].as_array().expect("tools array");
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            vec![
                "mobile_list_devices",
                "mobile_app_control",
                "mobile_get_ui_tree",
                "mobile_screenshot",
                "mobile_get_logs",
                "mobile_tap",
                "mobile_input_text",
                "mobile_swipe_or_key",
                "mobile_scroll_to",
                "mobile_wait_for",
                "mobile_batch_actions",
                "mobile_stay_awake",
                "mobile_install_apk",
                "mobile_uninstall_apk",
                "mobile_push_file",
                "mobile_pull_file",
                "mobile_capture_frames",
                "mobile_onboarding",
            ]
        );
        let batch = tools
            .iter()
            .find(|t| t["name"] == "mobile_batch_actions")
            .unwrap();
        assert!(batch["inputSchema"]["properties"]["steps"].is_object());
        for t in tools {
            let desc = t["description"].as_str().unwrap();
            assert!(!desc.is_empty(), "description must be non-empty");
            assert_eq!(t["inputSchema"]["type"].as_str().unwrap(), "object");
        }
        let screenshot = tools
            .iter()
            .find(|t| t["name"] == "mobile_screenshot")
            .unwrap();
        assert!(screenshot["inputSchema"]["properties"]["max_dimension"].is_object());
        assert!(screenshot["inputSchema"]["properties"]["annotate_refs"].is_object());
        let tree = tools
            .iter()
            .find(|t| t["name"] == "mobile_get_ui_tree")
            .unwrap();
        let required = tree["inputSchema"]["required"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        assert!(
            !required.iter().any(|v| v == "device_id"),
            "device_id must be optional so it can be auto-resolved"
        );
        assert!(tree["inputSchema"]["properties"]["device_id"].is_object());
        assert!(tree["inputSchema"]["properties"]["diff_only"].is_object());
        for name in ["mobile_tap", "mobile_input_text", "mobile_swipe_or_key"] {
            let tool = tools.iter().find(|t| t["name"] == name).unwrap();
            assert!(
                tool["inputSchema"]["properties"]["return_tree"].is_object(),
                "{name} missing return_tree"
            );
            assert!(
                tool["inputSchema"]["properties"]["settle_ms"].is_object(),
                "{name} missing settle_ms"
            );
        }
        let tap = tools.iter().find(|t| t["name"] == "mobile_tap").unwrap();
        assert!(tap["inputSchema"]["properties"]["ref_id"].is_object());
        assert!(tap["inputSchema"]["properties"]["x"].is_object());
        assert!(tap["inputSchema"]["properties"]["y"].is_object());
        assert!(tap["inputSchema"]["properties"]["long_press"].is_object());
    }

    #[tokio::test]
    async fn list_devices_combines_platforms_and_tolerates_one_failure() {
        let android = Arc::new(MockDriver {
            devices: vec![device(Platform::Android, "emulator-5554")],
            ..Default::default()
        });
        let ios = Arc::new(MockDriver {
            list_error: Some("simctl missing".to_string()),
            ..Default::default()
        });
        let (tools, _, _) = tools_with(android, ios);
        let result = tools.call("mobile_list_devices", json!({})).await.unwrap();
        assert!(!result.is_error);
        let parsed: serde_json::Value = serde_json::from_str(result.content[0].text()).unwrap();
        let arr = parsed.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["device_id"].as_str().unwrap(), "emulator-5554");

        let android_err = Arc::new(MockDriver {
            list_error: Some("adb missing".to_string()),
            ..Default::default()
        });
        let ios_err = Arc::new(MockDriver {
            list_error: Some("simctl missing".to_string()),
            ..Default::default()
        });
        let (tools, _, _) = tools_with(android_err, ios_err);
        let result = tools.call("mobile_list_devices", json!({})).await.unwrap();
        assert!(result.is_error);
        let text = result.content[0].text();
        assert!(text.contains("adb missing"), "{text}");
        assert!(text.contains("simctl missing"), "{text}");
    }

    #[tokio::test]
    async fn get_ui_tree_prunes_populates_cache_and_prepends_foreground() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree()),
            foreground: "com.example.app/.MainActivity".to_string(),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);
        let result = tools
            .call("mobile_get_ui_tree", json!({"device_id": "emulator-5554"}))
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(
            text.starts_with("Foreground: com.example.app/.MainActivity\n"),
            "{text}"
        );
        assert!(text.contains("- [1] android.widget.Button"), "{text}");
        assert_eq!(
            tools.ref_cache().refs("emulator-5554"),
            vec![(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200
                }
            )]
        );
        let calls = android.calls();
        assert!(
            calls.iter().any(|c| c == "dump_ui_tree:emulator-5554"),
            "{calls:?}"
        );
        assert!(
            calls.iter().any(|c| c == "screen_size:emulator-5554"),
            "{calls:?}"
        );

        let result_default = tools
            .call("mobile_get_ui_tree", json!({"device_id": "emulator-5554"}))
            .await
            .unwrap();
        assert!(!result_default.content[0].text().contains("FrameLayout"));

        let result_non_interactive = tools
            .call(
                "mobile_get_ui_tree",
                json!({"device_id": "emulator-5554", "include_non_interactive": true}),
            )
            .await
            .unwrap();
        let text_ni = result_non_interactive.content[0].text();
        assert!(text_ni.contains("FrameLayout"), "{text_ni}");
        assert_eq!(tools.ref_cache().refs("emulator-5554").len(), 1);
    }

    #[tokio::test]
    async fn get_ui_tree_diff_only_falls_back_then_diffs_identical_tree() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree()),
            foreground: "com.example.app/.MainActivity".to_string(),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android.clone(), ios);

        let first = tools
            .call(
                "mobile_get_ui_tree",
                json!({"device_id": "emulator-5554", "diff_only": true}),
            )
            .await
            .unwrap();
        assert!(!first.is_error);
        let first_text = first.content[0].text();
        assert!(
            first_text.contains("[Diff: full tree (no prior snapshot)]"),
            "{first_text}"
        );
        assert!(
            first_text.contains("[1] android.widget.Button"),
            "{first_text}"
        );
        assert!(
            !first_text.contains("Foreground:"),
            "diff output should not prepend foreground: {first_text}"
        );

        let second = tools
            .call(
                "mobile_get_ui_tree",
                json!({"device_id": "emulator-5554", "diff_only": true}),
            )
            .await
            .unwrap();
        let second_text = second.content[0].text();
        assert!(second_text.contains("+0 added"), "{second_text}");
        assert!(second_text.contains("~0 changed"), "{second_text}");
        assert!(second_text.contains("-0 removed"), "{second_text}");
        assert!(second_text.contains("unchanged omitted"), "{second_text}");
        assert!(
            !second_text.contains("android.widget.Button"),
            "unchanged nodes should be omitted: {second_text}"
        );
    }

    #[tokio::test]
    async fn get_ui_tree_full_call_updates_snapshot_for_next_diff() {
        let android = Arc::new(MockDriver {
            foreground: "com.example.app/.MainActivity".to_string(),
            tree: Some(sample_tree()),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let full = tools
            .call("mobile_get_ui_tree", json!({"device_id": "emulator-5554"}))
            .await
            .unwrap();
        assert!(full.content[0].text().contains("Foreground:"));

        let diff = tools
            .call(
                "mobile_get_ui_tree",
                json!({"device_id": "emulator-5554", "diff_only": true}),
            )
            .await
            .unwrap();
        let text = diff.content[0].text();
        assert!(text.contains("+0 added"), "{text}");
        assert!(!text.contains("no prior snapshot"), "{text}");
    }

    #[tokio::test]
    async fn get_ui_tree_diff_only_reports_changes_with_fresh_refs() {
        let mut base = sample_tree();
        base.children[0].resource_id = Some("com.example:save".to_string());
        base.children.push(sample_button("Cancel"));
        let android = Arc::new(MockDriver {
            tree: Some(base.clone()),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        tools
            .call("mobile_get_ui_tree", json!({"device_id": "emulator-5554"}))
            .await
            .unwrap();

        let mut changed = base;
        changed.children[0].text = Some("Save!".to_string());
        changed.children.push(sample_button("Continue"));
        android.set_tree(changed);

        let diff = tools
            .call(
                "mobile_get_ui_tree",
                json!({"device_id": "emulator-5554", "diff_only": true}),
            )
            .await
            .unwrap();
        let text = diff.content[0].text();
        assert!(
            text.contains("~ [1] android.widget.Button text=\"Save!\""),
            "{text}"
        );
        assert!(
            text.contains("+ [3] android.widget.Button text=\"Continue\""),
            "{text}"
        );
        assert!(
            !text.contains("Cancel"),
            "unchanged node should be omitted: {text}"
        );
        assert!(text.contains("+1 added"), "{text}");
        assert!(text.contains("~1 changed"), "{text}");
        assert!(text.contains("-0 removed"), "{text}");
        assert!(text.contains("unchanged omitted"), "{text}");
    }

    #[tokio::test]
    async fn get_ui_tree_diff_only_falls_back_to_full_tree_on_large_change() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree()),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        tools
            .call("mobile_get_ui_tree", json!({"device_id": "emulator-5554"}))
            .await
            .unwrap();

        let mut replaced = sample_tree();
        replaced.children[0].text = Some("Other".to_string());
        replaced.children[0].resource_id = None;
        android.set_tree(replaced);

        let diff = tools
            .call(
                "mobile_get_ui_tree",
                json!({"device_id": "emulator-5554", "diff_only": true}),
            )
            .await
            .unwrap();
        let text = diff.content[0].text();
        assert!(text.contains("[Diff: full tree fallback"), "{text}");
        assert!(text.contains("Other"), "{text}");
        assert!(text.contains("[1] android.widget.Button"), "{text}");
    }

    #[tokio::test]
    async fn tap_with_return_tree_appends_fresh_tree_and_refreshes_refs() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree()),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);
        tools.ref_cache().insert(
            "emulator-5554",
            &[(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
            )],
        );

        let result = tools
            .call(
                "mobile_tap",
                json!({
                    "device_id": "emulator-5554",
                    "ref_id": 1,
                    "return_tree": true,
                    "settle_ms": 0
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("Tapped at (200, 150)"), "{text}");
        assert!(text.contains("android.widget.Button"), "{text}");
        assert!(text.contains("Save"), "{text}");
        assert_eq!(tools.ref_cache().refs("emulator-5554").len(), 1);
        let calls = android.calls();
        assert!(
            calls.iter().any(|c| c == "tap:emulator-5554:200:150:false"),
            "{calls:?}"
        );
        assert!(
            calls.iter().any(|c| c == "dump_ui_tree:emulator-5554"),
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn tap_without_return_tree_does_not_capture_a_tree() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree()),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);
        tools.ref_cache().insert(
            "emulator-5554",
            &[(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
            )],
        );

        let result = tools
            .call(
                "mobile_tap",
                json!({"device_id": "emulator-5554", "ref_id": 1, "settle_ms": 0}),
            )
            .await
            .unwrap();
        assert!(!result.is_error);
        let calls = android.calls();
        assert!(
            calls.iter().any(|c| c == "tap:emulator-5554:200:150:false"),
            "{calls:?}"
        );
        assert!(
            !calls.iter().any(|c| c == "dump_ui_tree:emulator-5554"),
            "should not capture a tree: {calls:?}"
        );
    }

    #[tokio::test]
    async fn tap_return_tree_still_reports_action_when_tree_capture_fails() {
        let android = Arc::new(MockDriver {
            tree: None,
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);
        tools.ref_cache().insert(
            "emulator-5554",
            &[(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
            )],
        );

        let result = tools
            .call(
                "mobile_tap",
                json!({
                    "device_id": "emulator-5554",
                    "ref_id": 1,
                    "return_tree": true,
                    "settle_ms": 0
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "action should still succeed: {result:?}");
        let text = result.content[0].text();
        assert!(text.contains("Tapped at (200, 150)"), "{text}");
        assert!(text.contains("warning: could not capture tree"), "{text}");
        assert!(android
            .calls()
            .iter()
            .any(|c| c == "tap:emulator-5554:200:150:false"));
    }

    #[tokio::test]
    async fn input_text_with_return_tree_appends_fresh_tree() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree()),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);
        tools.ref_cache().insert(
            "emulator-5554",
            &[(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
            )],
        );

        let result = tools
            .call(
                "mobile_input_text",
                json!({
                    "device_id": "emulator-5554",
                    "ref_id": 1,
                    "text": "hello",
                    "return_tree": true,
                    "settle_ms": 0
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("Text entered"), "{text}");
        assert!(text.contains("android.widget.Button"), "{text}");
        let calls = android.calls();
        assert!(
            calls
                .iter()
                .any(|c| c == "input_text:emulator-5554:hello:false"),
            "{calls:?}"
        );
        assert!(
            calls.iter().any(|c| c == "dump_ui_tree:emulator-5554"),
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn swipe_with_return_tree_appends_fresh_tree() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree()),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_swipe_or_key",
                json!({
                    "device_id": "emulator-5554",
                    "direction": "down",
                    "return_tree": true,
                    "settle_ms": 0
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("Swiped down"), "{text}");
        assert!(text.contains("android.widget.Button"), "{text}");
        assert!(android
            .calls()
            .iter()
            .any(|c| c == "dump_ui_tree:emulator-5554"));
    }

    #[tokio::test]
    async fn key_with_return_tree_appends_fresh_tree() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree()),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_swipe_or_key",
                json!({
                    "device_id": "emulator-5554",
                    "key": "back",
                    "return_tree": true,
                    "settle_ms": 0
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("Pressed back"), "{text}");
        assert!(text.contains("android.widget.Button"), "{text}");
    }

    #[tokio::test]
    async fn scroll_to_finds_target_after_one_swipe() {
        let android = Arc::new(MockDriver {
            tree_sequence: Mutex::new(vec![
                sample_tree_with("Cancel", None),
                sample_tree_with("Save", None),
            ]),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_scroll_to",
                json!({
                    "device_id": "emulator-5554",
                    "text": "Save",
                    "max_swipes": 3,
                    "settle_ms": 0
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(
            text.contains("Found text \"Save\" after 1 swipe(s)"),
            "{text}"
        );
        assert!(text.contains("android.widget.Button"), "{text}");
        let calls = android.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|c| c.starts_with("swipe:emulator-5554"))
                .count(),
            1,
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn scroll_to_finds_by_resource_id() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree_with("Save", Some("com.example:save"))),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_scroll_to",
                json!({
                    "device_id": "emulator-5554",
                    "resource_id": "com.example:save",
                    "max_swipes": 2,
                    "settle_ms": 0
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(
            text.contains("Found resource_id \"com.example:save\" after 0 swipe(s)"),
            "{text}"
        );
        assert!(text.contains("res=\"com.example:save\""), "{text}");
    }

    #[tokio::test]
    async fn scroll_to_reports_not_found_with_bounded_swipes() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree_with("Cancel", None)),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_scroll_to",
                json!({
                    "device_id": "emulator-5554",
                    "text": "Missing",
                    "max_swipes": 2,
                    "settle_ms": 0
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("NotFound"), "{text}");
        assert!(text.contains("after 2 swipe(s)"), "{text}");
        assert!(text.contains("max_swipes=2"), "{text}");
        let calls = android.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|c| c.starts_with("swipe:emulator-5554"))
                .count(),
            2,
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn scroll_to_clamps_max_swipes_to_fifteen() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree_with("Cancel", None)),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_scroll_to",
                json!({
                    "device_id": "emulator-5554",
                    "text": "Missing",
                    "max_swipes": 100,
                    "settle_ms": 0
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("after 15 swipe(s)"), "{text}");
        assert!(text.contains("max_swipes=15"), "{text}");
        let calls = android.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|c| c.starts_with("swipe:emulator-5554"))
                .count(),
            15,
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn wait_for_returns_when_target_appears() {
        let android = Arc::new(MockDriver {
            foreground: "com.example.app/.MainActivity".to_string(),
            tree_sequence: Mutex::new(vec![
                sample_tree_with("Loading", None),
                sample_tree_with("Save", None),
            ]),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_wait_for",
                json!({
                    "device_id": "emulator-5554",
                    "text": "Save",
                    "poll_interval_ms": 0,
                    "timeout_ms": 2000,
                    "return_tree": true
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("Found text \"Save\" after"), "{text}");
        assert!(text.contains("android.widget.Button"), "{text}");
    }

    #[tokio::test]
    async fn wait_for_gone_returns_when_target_disappears() {
        let android = Arc::new(MockDriver {
            foreground: "com.example.app/.MainActivity".to_string(),
            tree_sequence: Mutex::new(vec![
                sample_tree_with("Save", None),
                sample_tree_with("Loading", None),
            ]),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_wait_for",
                json!({
                    "device_id": "emulator-5554",
                    "text": "Save",
                    "state": "gone",
                    "poll_interval_ms": 0,
                    "timeout_ms": 2000
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        assert!(
            result.content[0]
                .text()
                .contains("Gone text \"Save\" after"),
            "{}",
            result.content[0].text()
        );
    }

    #[tokio::test]
    async fn wait_for_times_out_with_foreground_and_final_tree() {
        let android = Arc::new(MockDriver {
            foreground: "com.example.app/.WaitActivity".to_string(),
            tree: Some(sample_tree_with("Cancel", None)),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_wait_for",
                json!({
                    "device_id": "emulator-5554",
                    "text": "Missing",
                    "timeout_ms": 0,
                    "poll_interval_ms": 0,
                    "return_tree": true
                }),
            )
            .await
            .unwrap();
        assert!(result.is_error);
        let text = result.content[0].text();
        assert!(text.contains("Timeout"), "{text}");
        assert!(
            text.contains("Foreground: com.example.app/.WaitActivity"),
            "{text}"
        );
        assert!(text.contains("Cancel"), "{text}");
    }

    #[tokio::test]
    async fn wait_for_matches_resource_id() {
        let android = Arc::new(MockDriver {
            tree: Some(sample_tree_with("Save", Some("com.example:save"))),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_wait_for",
                json!({
                    "device_id": "emulator-5554",
                    "resource_id": "com.example:save",
                    "timeout_ms": 0
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("Found resource_id"), "{text}");
    }

    #[tokio::test]
    async fn wait_for_without_return_tree_omits_final_tree() {
        let android = Arc::new(MockDriver {
            tree_sequence: Mutex::new(vec![
                sample_tree_with("Loading", None),
                sample_tree_with("Save", None),
            ]),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_wait_for",
                json!({
                    "device_id": "emulator-5554",
                    "text": "Save",
                    "poll_interval_ms": 0,
                    "timeout_ms": 2000,
                    "return_tree": false
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("Found text \"Save\" after"), "{text}");
        assert!(
            !text.contains("android.widget.Button"),
            "without return_tree the output should not include the tree: {text}"
        );
    }

    #[test]
    fn wait_for_timeouts_and_polls_clamp() {
        assert_eq!(resolve_wait_timeout(None), 5_000);
        assert_eq!(resolve_wait_timeout(Some(0)), 0);
        assert_eq!(resolve_wait_timeout(Some(30_001)), 30_000);
        assert_eq!(resolve_wait_poll(None), 250);
        assert_eq!(resolve_wait_poll(Some(0)), 0);
        assert_eq!(resolve_wait_poll(Some(60_001)), 60_000);
    }

    #[tokio::test]
    async fn action_settle_ms_explicit_wins_and_clamps() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);
        assert_eq!(tools.resolve_settle_ms("emulator-5554", Some(0)).await, 0);
        assert_eq!(
            tools.resolve_settle_ms("emulator-5554", Some(5001)).await,
            5000
        );
        assert_eq!(
            tools.resolve_settle_ms("emulator-5554", Some(1000)).await,
            1000
        );
        // No explicit value: profile detection applies (emulator -> 300ms).
        assert_eq!(tools.resolve_settle_ms("emulator-5554", None).await, 300);
        assert_eq!(tools.resolve_settle_ms("192.168.1.5:5555", None).await, 450);
    }

    fn batch_driver(tree: crate::driver::RawUiNode) -> Arc<MockDriver> {
        Arc::new(MockDriver {
            tree: Some(tree),
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn batch_executes_steps_and_returns_final_tree_and_diff() {
        let android = batch_driver(sample_tree_with("Save", None));
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_batch_actions",
                json!({
                    "device_id": "emulator-5554",
                    "settle_ms": 0,
                    "steps": [
                        {"action": "tap", "ref_id": 1},
                        {"action": "input_text", "ref_id": 1, "text": "hello"},
                        {
                            "action": "wait_for",
                            "text": "Save",
                            "timeout_ms": 1000,
                            "poll_interval_ms": 0
                        }
                    ]
                }),
            )
            .await
            .unwrap();

        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("Batch completed: 3/3"), "{text}");
        assert!(text.contains("Final tree:"), "{text}");
        assert!(text.contains("Diff vs batch start:\nNo changes."), "{text}");
        let calls = android.calls();
        assert!(
            calls
                .iter()
                .any(|call| call == "tap:emulator-5554:200:250:false"),
            "{calls:?}"
        );
        assert!(
            calls
                .iter()
                .any(|call| call == "input_text:emulator-5554:hello:false"),
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn batch_blocks_destructive_tap_and_aborts_with_latest_tree() {
        let android = batch_driver(sample_tree_with("Delete account", None));
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_batch_actions",
                json!({
                    "device_id": "emulator-5554",
                    "settle_ms": 0,
                    "steps": [
                        {"action": "tap", "ref_id": 1},
                        {"action": "tap", "x": 1, "y": 2}
                    ]
                }),
            )
            .await
            .unwrap();

        assert!(result.is_error);
        let text = result.content[0].text();
        assert!(text.contains("Batch aborted at step 1/2"), "{text}");
        assert!(
            text.contains("matches confirm keyword \"delete\""),
            "{text}"
        );
        assert!(text.contains("Delete account"), "{text}");
        assert!(text.contains("Latest tree:"), "{text}");
        assert!(text.contains("Diff vs batch start:"), "{text}");
        assert!(
            !android.calls().iter().any(|call| call.starts_with("tap:")),
            "{:?}",
            android.calls()
        );
    }

    #[tokio::test]
    async fn batch_confirm_allows_destructive_tap() {
        let android = batch_driver(sample_tree_with("Delete account", None));
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_batch_actions",
                json!({
                    "device_id": "emulator-5554",
                    "settle_ms": 0,
                    "confirm": true,
                    "steps": [{"action": "tap", "ref_id": 1}]
                }),
            )
            .await
            .unwrap();

        assert!(!result.is_error, "{}", result.content[0].text());
        assert!(result.content[0].text().contains("Batch completed: 1/1"));
        assert!(
            android
                .calls()
                .iter()
                .any(|call| call == "tap:emulator-5554:200:250:false"),
            "{:?}",
            android.calls()
        );
    }

    #[tokio::test]
    async fn batch_dry_run_blocks_without_execution() {
        let android = batch_driver(sample_tree_with("Delete account", None));
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_batch_actions",
                json!({
                    "device_id": "emulator-5554",
                    "settle_ms": 0,
                    "dry_run": true,
                    "steps": [{"action": "tap", "ref_id": 1}]
                }),
            )
            .await
            .unwrap();

        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("Dry run: 1 step(s) planned"), "{text}");
        assert!(text.contains("BLOCKED"), "{text}");
        assert!(text.contains("would abort before step 1"), "{text}");
        assert!(
            !android.calls().iter().any(|call| call.starts_with("tap:")),
            "{:?}",
            android.calls()
        );
    }

    #[tokio::test]
    async fn batch_dry_run_reports_plan() {
        let android = batch_driver(sample_tree_with("Save", None));
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_batch_actions",
                json!({
                    "device_id": "emulator-5554",
                    "settle_ms": 0,
                    "dry_run": true,
                    "steps": [
                        {"action": "tap", "ref_id": 1},
                        {
                            "action": "wait_for",
                            "text": "Save",
                            "timeout_ms": 1000,
                            "poll_interval_ms": 0
                        }
                    ]
                }),
            )
            .await
            .unwrap();

        assert!(!result.is_error, "{}", result.content[0].text());
        let text = result.content[0].text();
        assert!(text.contains("Dry run: 2 step(s) planned"), "{text}");
        assert!(text.contains("tap ref 1"), "{text}");
        assert!(text.contains("wait_for text \"Save\""), "{text}");
        assert!(text.contains("Result: OK"), "{text}");
        assert!(
            !android.calls().iter().any(|call| call.starts_with("tap:")),
            "{:?}",
            android.calls()
        );
    }

    #[tokio::test]
    async fn batch_rejects_invalid_step_shapes() {
        let android = batch_driver(sample_tree_with("Save", None));
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let cases: Vec<(Value, &str)> = vec![
            (
                json!({"steps": [{"action": "tap"}]}),
                "requires ref_id or both x and y",
            ),
            (
                json!({"steps": [{"action": "swipe_or_key"}]}),
                "requires exactly one of direction or key",
            ),
            (
                json!({"steps": [{"action": "wait_for", "text": "Save", "resource_id": "x"}]}),
                "requires exactly one of text or resource_id",
            ),
        ];
        for (args, expected) in cases {
            let result = tools
                .call("mobile_batch_actions", args.clone())
                .await
                .unwrap();
            assert!(result.is_error, "{args}");
            assert!(
                result.content[0].text().contains(expected),
                "{args} -> {}",
                result.content[0].text()
            );
        }
    }

    #[tokio::test]
    async fn batch_enforces_step_limits() {
        let android = batch_driver(sample_tree_with("Save", None));
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let empty = tools
            .call(
                "mobile_batch_actions",
                json!({"device_id": "emulator-5554", "steps": []}),
            )
            .await
            .unwrap();
        assert!(empty.is_error);
        assert!(empty.content[0].text().contains("at least one step"));

        let steps: Vec<Value> = (0..11)
            .map(|_| json!({"action": "tap", "ref_id": 1}))
            .collect();
        let too_many = tools
            .call(
                "mobile_batch_actions",
                json!({"device_id": "emulator-5554", "steps": steps}),
            )
            .await
            .unwrap();
        assert!(too_many.is_error);
        assert!(too_many.content[0].text().contains("at most 10"));
    }

    #[tokio::test]
    async fn batch_aborts_with_latest_tree_when_ref_is_missing() {
        let android = batch_driver(sample_tree_with("Save", None));
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);

        let result = tools
            .call(
                "mobile_batch_actions",
                json!({
                    "device_id": "emulator-5554",
                    "settle_ms": 0,
                    "steps": [
                        {"action": "tap", "ref_id": 1},
                        {"action": "tap", "ref_id": 999}
                    ]
                }),
            )
            .await
            .unwrap();

        assert!(result.is_error);
        let text = result.content[0].text();
        assert!(text.contains("Batch aborted at step 2/2"), "{text}");
        assert!(text.contains("ref 999 is not present"), "{text}");
        assert!(text.contains("Latest tree:"), "{text}");
        assert!(text.contains("Diff vs batch start:"), "{text}");
        assert_eq!(
            android
                .calls()
                .iter()
                .filter(|call| call.starts_with("tap:"))
                .count(),
            1,
            "{:?}",
            android.calls()
        );
    }

    #[tokio::test]
    async fn batch_honours_configured_dry_run() {
        let android = batch_driver(sample_tree_with("Save", None));
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            dry_run: true,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(
            config,
            android.clone() as Arc<dyn DynDeviceDriver>,
            ios.clone() as Arc<dyn DynDeviceDriver>,
        );

        let result = tools
            .call(
                "mobile_batch_actions",
                json!({
                    "device_id": "emulator-5554",
                    "steps": [{"action": "tap", "ref_id": 1}]
                }),
            )
            .await
            .unwrap();

        assert!(!result.is_error, "{}", result.content[0].text());
        assert!(result.content[0].text().contains("Dry run"));
        assert!(
            !android.calls().iter().any(|call| call.starts_with("tap:")),
            "{:?}",
            android.calls()
        );
    }

    #[tokio::test]
    async fn batch_blocks_configured_resource_id_pattern() {
        let android = batch_driver(sample_tree_with("Okay", Some("com.example:id/erase")));
        let config = Config {
            confirm_resource_ids: vec!["com.example:id/erase".to_string()],
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(
            config,
            android.clone() as Arc<dyn DynDeviceDriver>,
            Arc::new(MockDriver::default()) as Arc<dyn DynDeviceDriver>,
        );

        let result = tools
            .call(
                "mobile_batch_actions",
                json!({
                    "device_id": "emulator-5554",
                    "settle_ms": 0,
                    "steps": [{"action": "tap", "ref_id": 1}]
                }),
            )
            .await
            .unwrap();

        assert!(result.is_error);
        assert!(
            result.content[0]
                .text()
                .contains("matches confirm resource id pattern"),
            "{}",
            result.content[0].text()
        );
        assert!(
            !android.calls().iter().any(|call| call.starts_with("tap:")),
            "{:?}",
            android.calls()
        );
    }

    #[tokio::test]
    async fn screenshot_returns_base64_image_and_rejects_zero_max_dimension() {
        let android = Arc::new(MockDriver {
            png: sample_png(400, 300),
            screen_size: Some((400, 300)),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);
        tools.ref_cache().insert(
            "emulator-5554",
            &[(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
            )],
        );
        let result = tools
            .call(
                "mobile_screenshot",
                json!({"device_id": "emulator-5554", "max_dimension": 200}),
            )
            .await
            .unwrap();
        assert!(!result.is_error, "{:?}", result.content[0]);
        match &result.content[0] {
            ToolContent::Image { data, mime_type } => {
                assert_eq!(mime_type, "image/png");
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .unwrap();
                let img = image::load_from_memory(&bytes).unwrap();
                assert_eq!(img.width(), 200);
                assert_eq!(img.height(), 150);
            }
            other => panic!("expected image content, got {other:?}"),
        }

        let bad = tools
            .call(
                "mobile_screenshot",
                json!({"device_id": "emulator-5554", "max_dimension": 0}),
            )
            .await
            .unwrap();
        assert!(bad.is_error);
        assert!(
            bad.content[0].text().contains("max_dimension"),
            "{}",
            bad.content[0].text()
        );
    }

    #[tokio::test]
    async fn get_logs_forwards_filter_level_and_tail() {
        let android = Arc::new(MockDriver {
            logs: "W/foo: warn".to_string(),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let (tools, android, _) = tools_with(android, ios);
        let result = tools
            .call(
                "mobile_get_logs",
                json!({
                    "device_id": "emulator-5554",
                    "package_filter": "com.example.app",
                    "level": "warn",
                    "tail_lines": 7
                }),
            )
            .await
            .unwrap();
        assert!(!result.is_error);
        assert_eq!(result.content[0].text(), "W/foo: warn");
        let calls = android.calls();
        assert!(
            calls
                .iter()
                .any(|c| c == "get_logs:emulator-5554:Some(\"com.example.app\"):Warn:7"),
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn ios_uuid_routes_to_ios_driver_and_android_serial_to_android() {
        let android = Arc::new(MockDriver {
            logs: "android logs".to_string(),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver {
            logs: "ios logs".to_string(),
            ..Default::default()
        });
        let (tools, android, ios) = tools_with(android, ios);

        let r1 = tools
            .call(
                "mobile_get_logs",
                json!({"device_id": "AAAAAAA0-0000-0000-0000-000000000001"}),
            )
            .await
            .unwrap();
        assert_eq!(r1.content[0].text(), "ios logs");
        assert!(ios
            .calls()
            .iter()
            .any(|c| c.starts_with("get_logs:AAAAAAA0")));
        assert!(android.calls().is_empty());

        let r2 = tools
            .call("mobile_get_logs", json!({"device_id": "emulator-5554"}))
            .await
            .unwrap();
        assert_eq!(r2.content[0].text(), "android logs");
        assert!(android
            .calls()
            .iter()
            .any(|c| c.starts_with("get_logs:emulator-5554")));
    }

    #[test]
    fn is_ios_device_matches_only_uuid_shapes() {
        assert!(is_ios_device("AAAAAAA0-0000-0000-0000-000000000001"));
        assert!(is_ios_device("aaaaaaaa-0000-0000-0000-000000000001"));
        assert!(!is_ios_device("emulator-5554"));
        assert!(!is_ios_device("192.168.1.5:5555"));
        assert!(!is_ios_device("AAAAAAA0-0000-0000-0000-00000000000")); // too short
        assert!(!is_ios_device("ZZZZZZZZ-0000-0000-0000-000000000001")); // non-hex
    }

    #[tokio::test]
    async fn app_control_enforces_guardrails_before_calling_driver() {
        let android = Arc::new(MockDriver {
            app_output: "Events: 1".to_string(),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 0,
            allow_packages: vec!["com.example.*".to_string()],
            deny_packages: vec!["com.evil.*".to_string()],
            confirm_keywords: Vec::new(),
            confirm_resource_ids: Vec::new(),
            dry_run: false,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);

        let denied = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"launch","target":"com.evil.app"}),
            )
            .await
            .unwrap();
        assert!(denied.is_error);
        assert!(
            denied.content[0]
                .text()
                .contains("blocked by deny_packages"),
            "{}",
            denied.content[0].text()
        );
        assert!(android.calls().is_empty(), "{:?}", android.calls());

        let not_allowed = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"launch","target":"com.other.app"}),
            )
            .await
            .unwrap();
        assert!(not_allowed.is_error);
        assert!(
            not_allowed.content[0]
                .text()
                .contains("not in allow_packages"),
            "{}",
            not_allowed.content[0].text()
        );
        assert!(android.calls().is_empty(), "{:?}", android.calls());

        let ok = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"launch","target":"com.example.app"}),
            )
            .await
            .unwrap();
        assert!(!ok.is_error, "{}", ok.content[0].text());
        assert_eq!(ok.content[0].text(), "Events: 1");
        assert_eq!(
            android.calls(),
            vec!["app_control:emulator-5554:Launch:com.example.app".to_string()]
        );

        let deeplink = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"open_deeplink","target":"https://good.example/page"}),
            )
            .await
            .unwrap();
        assert!(deeplink.is_error, "{}", deeplink.content[0].text());
        assert!(
            deeplink.content[0].text().contains("not in allow_packages"),
            "{}",
            deeplink.content[0].text()
        );
        assert!(
            !android.calls().iter().any(|c| c.contains("OpenDeeplink")),
            "{:?}",
            android.calls()
        );
    }

    #[tokio::test]
    async fn app_control_open_deeplink_works_when_allow_is_empty() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let tools = ToolExecutor::with_drivers(Config::default(), android.clone(), ios);

        let deeplink = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"open_deeplink","target":"https://good.example/page"}),
            )
            .await
            .unwrap();
        assert!(!deeplink.is_error, "{}", deeplink.content[0].text());
        assert!(android.calls().iter().any(|c| c.contains("OpenDeeplink")));
    }

    #[tokio::test]
    async fn tap_resolves_cached_ref_center_and_explicit_coords() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 0,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);
        tools.ref_cache().insert(
            "emulator-5554",
            &[(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
            )],
        );

        let by_ref = tools
            .call(
                "mobile_tap",
                json!({"device_id":"emulator-5554","ref_id":1}),
            )
            .await
            .unwrap();
        assert!(!by_ref.is_error, "{}", by_ref.content[0].text());
        assert!(
            by_ref.content[0].text().contains("Tapped at (200, 150)"),
            "{}",
            by_ref.content[0].text()
        );
        assert_eq!(
            android.calls(),
            vec!["tap:emulator-5554:200:150:false".to_string()]
        );

        let explicit = tools
            .call(
                "mobile_tap",
                json!({"device_id":"emulator-5554","x":5,"y":6,"long_press":true}),
            )
            .await
            .unwrap();
        assert!(!explicit.is_error, "{}", explicit.content[0].text());
        assert_eq!(explicit.content[0].text(), "Long-pressed at (5, 6)");
        let calls = android.calls();
        assert_eq!(calls.last().unwrap(), "tap:emulator-5554:5:6:true");
    }

    #[tokio::test]
    async fn tap_unknown_ref_and_missing_coordinates_error() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 0,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);

        let unknown = tools
            .call(
                "mobile_tap",
                json!({"device_id":"emulator-5554","ref_id":99}),
            )
            .await
            .unwrap();
        assert!(unknown.is_error);
        assert!(
            unknown.content[0].text().contains("unknown ref_id 99"),
            "{}",
            unknown.content[0].text()
        );
        assert!(android.calls().is_empty(), "{:?}", android.calls());

        let x_only = tools
            .call("mobile_tap", json!({"device_id":"emulator-5554","x":1}))
            .await
            .unwrap();
        assert!(x_only.is_error);
        assert!(
            x_only.content[0]
                .text()
                .contains("provide ref_id or both x and y"),
            "{}",
            x_only.content[0].text()
        );
        assert!(android.calls().is_empty(), "{:?}", android.calls());

        let neither = tools
            .call("mobile_tap", json!({"device_id":"emulator-5554"}))
            .await
            .unwrap();
        assert!(neither.is_error);
        assert!(
            neither.content[0]
                .text()
                .contains("provide ref_id or both x and y"),
            "{}",
            neither.content[0].text()
        );
        assert!(android.calls().is_empty(), "{:?}", android.calls());
    }

    #[tokio::test]
    async fn input_text_taps_ref_then_types_with_focus_delay() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 0,
            focus_ms: 25,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);
        tools.ref_cache().insert(
            "emulator-5554",
            &[(
                1,
                Rect {
                    x1: 100,
                    y1: 100,
                    x2: 300,
                    y2: 200,
                },
            )],
        );

        let start = std::time::Instant::now();
        let result = tools
            .call(
                "mobile_input_text",
                json!({"device_id":"emulator-5554","ref_id":1,"text":"hi","submit":true}),
            )
            .await
            .unwrap();
        let elapsed = start.elapsed();
        assert!(!result.is_error, "{}", result.content[0].text());
        assert!(
            elapsed >= std::time::Duration::from_millis(25),
            "expected >=25ms configured focus delay, got {elapsed:?}"
        );
        assert_eq!(
            android.calls(),
            vec![
                "tap:emulator-5554:200:150:false".to_string(),
                "input_text:emulator-5554:hi:true".to_string(),
            ]
        );

        let no_ref = tools
            .call(
                "mobile_input_text",
                json!({"device_id":"emulator-5554","text":"hi","submit":true}),
            )
            .await
            .unwrap();
        assert!(!no_ref.is_error, "{}", no_ref.content[0].text());
        let calls = android.calls();
        assert_eq!(calls.last().unwrap(), "input_text:emulator-5554:hi:true");
        // no extra tap for the no-ref call
        assert_eq!(calls.len(), 3);

        let unknown = tools
            .call(
                "mobile_input_text",
                json!({"device_id":"emulator-5554","ref_id":99,"text":"hi"}),
            )
            .await
            .unwrap();
        assert!(unknown.is_error);
        assert!(
            unknown.content[0].text().contains("unknown ref_id 99"),
            "{}",
            unknown.content[0].text()
        );
        assert_eq!(android.calls().len(), 3, "no calls on unknown ref");
    }

    #[tokio::test]
    async fn swipe_or_key_dispatches_exclusively() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 0,
            swipe_ms: 350,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);

        let up = tools
            .call(
                "mobile_swipe_or_key",
                json!({"device_id":"emulator-5554","direction":"up"}),
            )
            .await
            .unwrap();
        assert!(!up.is_error, "{}", up.content[0].text());
        assert_eq!(up.content[0].text(), "Swiped up");
        assert_eq!(
            android.calls(),
            vec!["swipe:emulator-5554:Up:350".to_string()]
        );

        let back = tools
            .call(
                "mobile_swipe_or_key",
                json!({"device_id":"emulator-5554","key":"back"}),
            )
            .await
            .unwrap();
        assert!(!back.is_error, "{}", back.content[0].text());
        assert_eq!(back.content[0].text(), "Pressed back");
        let calls = android.calls();
        assert_eq!(calls.last().unwrap(), "press_key:emulator-5554:Back");

        // mapping coverage
        for (dir, expected) in [("down", "Down"), ("left", "Left"), ("right", "Right")] {
            let r = tools
                .call(
                    "mobile_swipe_or_key",
                    json!({"device_id":"emulator-5554","direction":dir}),
                )
                .await
                .unwrap();
            assert_eq!(r.content[0].text(), format!("Swiped {dir}"));
            assert!(android
                .calls()
                .last()
                .unwrap()
                .ends_with(&format!("{expected}:350")));
        }
        for (key, expected) in [("home", "Home"), ("enter", "Enter")] {
            let r = tools
                .call(
                    "mobile_swipe_or_key",
                    json!({"device_id":"emulator-5554","key":key}),
                )
                .await
                .unwrap();
            assert_eq!(r.content[0].text(), format!("Pressed {key}"));
            assert!(android.calls().last().unwrap().ends_with(expected));
        }

        let calls_before = android.calls().len();
        let both = tools
            .call(
                "mobile_swipe_or_key",
                json!({"device_id":"emulator-5554","direction":"up","key":"back"}),
            )
            .await
            .unwrap();
        assert!(both.is_error);
        assert!(
            both.content[0].text().contains("exactly one"),
            "{}",
            both.content[0].text()
        );
        assert_eq!(android.calls().len(), calls_before);

        let neither = tools
            .call("mobile_swipe_or_key", json!({"device_id":"emulator-5554"}))
            .await
            .unwrap();
        assert!(neither.is_error);
        assert!(
            neither.content[0].text().contains("exactly one"),
            "{}",
            neither.content[0].text()
        );
        assert_eq!(android.calls().len(), calls_before);
    }

    #[tokio::test]
    async fn action_tools_wait_configured_settle_ms() {
        let android = Arc::new(MockDriver {
            app_output: "ok".to_string(),
            ..Default::default()
        });
        let ios = Arc::new(MockDriver::default());
        let config = Config {
            settle_ms: 20,
            ..Config::default()
        };
        let tools = ToolExecutor::with_drivers(config, android.clone(), ios);

        let start = std::time::Instant::now();
        let r = tools
            .call(
                "mobile_app_control",
                json!({"device_id":"emulator-5554","action":"launch","target":"com.example.app"}),
            )
            .await
            .unwrap();
        assert!(!r.is_error, "{}", r.content[0].text());
        assert!(start.elapsed() >= std::time::Duration::from_millis(20));

        let start = std::time::Instant::now();
        let r = tools
            .call(
                "mobile_tap",
                json!({"device_id":"emulator-5554","x":1,"y":2}),
            )
            .await
            .unwrap();
        assert!(!r.is_error, "{}", r.content[0].text());
        assert!(start.elapsed() >= std::time::Duration::from_millis(20));

        let start = std::time::Instant::now();
        let r = tools
            .call(
                "mobile_input_text",
                json!({"device_id":"emulator-5554","text":"hi"}),
            )
            .await
            .unwrap();
        assert!(!r.is_error, "{}", r.content[0].text());
        assert!(start.elapsed() >= std::time::Duration::from_millis(20));

        let start = std::time::Instant::now();
        let r = tools
            .call(
                "mobile_swipe_or_key",
                json!({"device_id":"emulator-5554","direction":"up"}),
            )
            .await
            .unwrap();
        assert!(!r.is_error, "{}", r.content[0].text());
        assert!(start.elapsed() >= std::time::Duration::from_millis(20));
    }

    #[tokio::test]
    async fn unknown_tool_returns_none_and_bad_args_return_tool_error() {
        let android = Arc::new(MockDriver::default());
        let ios = Arc::new(MockDriver::default());
        let (tools, _, _) = tools_with(android, ios);

        let none = tools.call("nope", json!({})).await;
        assert!(none.is_none());

        let bad = tools
            .call("mobile_get_ui_tree", json!({"device_id": 5}))
            .await
            .unwrap();
        assert!(bad.is_error);
        assert!(
            bad.content[0].text().contains("invalid arguments"),
            "{}",
            bad.content[0].text()
        );
    }
}
