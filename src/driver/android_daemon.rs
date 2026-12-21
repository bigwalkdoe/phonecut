use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::Mutex;

use crate::driver::adb_client::AdbClient;

/// JSON line protocol used over a local forwarded TCP socket to the on-device daemon.
/// The daemon is optional; callers must fall back to legacy adb behavior on any error.
#[derive(Debug, Clone, Serialize)]
struct DaemonRequest<'a> {
    cmd: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    x: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    y: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    x2: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    y2: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    submit: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keycode: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    long_press: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quiet_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout_ms: Option<u64>,
}

impl<'a> DaemonRequest<'a> {
    fn simple(cmd: &'a str) -> Self {
        Self {
            cmd,
            x: None,
            y: None,
            x2: None,
            y2: None,
            duration_ms: None,
            text: None,
            submit: None,
            keycode: None,
            long_press: None,
            quiet_ms: None,
            timeout_ms: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DaemonResponse {
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
    /// XML hierarchy dump (uiautomator-compatible) or plain text payload.
    #[serde(default)]
    pub xml: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub idle: Option<bool>,
    #[serde(default)]
    pub elapsed_ms: Option<u64>,
    #[serde(default)]
    pub has_ui_automation: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub enabled: bool,
    pub device_port: u16,
    pub quiet_ms: u64,
    pub startup_timeout_ms: u64,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            device_port: 9008,
            quiet_ms: 50,
            startup_timeout_ms: 1500,
        }
    }
}

#[derive(Debug)]
struct DaemonConn {
    reader: BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: tokio::net::tcp::OwnedWriteHalf,
}

impl DaemonConn {
    pub(crate) async fn connect_addr(addr: &str) -> Result<DaemonConn> {
        let stream = tokio::time::timeout(Duration::from_millis(400), TcpStream::connect(addr))
            .await
            .map_err(|_| anyhow!("timed out connecting to phonecut daemon on {addr}"))?
            .with_context(|| format!("connecting to phonecut daemon on {addr}"))?;
        let _ = stream.set_nodelay(true);
        let (read, write) = stream.into_split();
        Ok(DaemonConn {
            reader: BufReader::new(read),
            writer: write,
        })
    }

    pub(crate) async fn call(
        &mut self,
        method: &str,
        req: &DaemonRequest<'_>,
    ) -> Result<DaemonResponse> {
        let mut line = serde_json::to_string(req)?;
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .await
            .with_context(|| format!("writing daemon request {method}"))?;
        self.writer
            .flush()
            .await
            .with_context(|| format!("flushing daemon request {method}"))?;
        let mut resp_line = String::new();
        let n = tokio::time::timeout(
            Duration::from_secs(15),
            self.reader.read_line(&mut resp_line),
        )
        .await
        .map_err(|_| anyhow!("timed out waiting for daemon response to {method}"))?
        .with_context(|| format!("reading daemon response for {method}"))?;
        if n == 0 {
            bail!("daemon closed connection during {method}");
        }
        let resp: DaemonResponse = serde_json::from_str(resp_line.trim_end())
            .with_context(|| format!("parsing daemon response for {method}"))?;
        if resp.ok {
            Ok(resp)
        } else {
            bail!(
                "daemon {} failed: {}",
                method,
                resp.error.unwrap_or_else(|| "unknown error".into())
            )
        }
    }
}

#[derive(Debug, Default)]
struct DaemonState {
    conn: Option<DaemonConn>,
    local_port: Option<u16>,
    unavailable: bool,
}

#[derive(Debug)]
pub struct DaemonManager {
    adb: Arc<AdbClient>,
    cfg: DaemonConfig,
    states: Mutex<HashMap<String, DaemonState>>,
}

impl DaemonManager {
    pub fn new(adb: Arc<AdbClient>, cfg: DaemonConfig) -> Self {
        Self {
            adb,
            cfg,
            states: Mutex::new(HashMap::new()),
        }
    }

    pub fn config(&self) -> &DaemonConfig {
        &self.cfg
    }

    fn local_port_for_serial(serial: &str) -> u16 {
        // Stable per-serial local port in a high range to avoid collisions.
        let mut hash: u32 = 2166136261;
        for b in serial.as_bytes() {
            hash ^= u32::from(*b);
            hash = hash.wrapping_mul(16777619);
        }
        18000 + (hash % 2000) as u16
    }

    async fn connect_local(port: u16) -> Result<DaemonConn> {
        DaemonConn::connect_addr(&format!("127.0.0.1:{port}")).await
    }

    async fn ensure_forward(&self, serial: &str, local_port: u16) -> Result<()> {
        let local = format!("tcp:{local_port}");
        let remote = format!("tcp:{}", self.cfg.device_port);
        // Recreate forward. Callers should try a direct connect first for warm daemons.
        let _ = self.adb.forward_remove(serial, &local).await;
        self.adb.forward(serial, &local, &remote).await
    }

    async fn try_start_remote(&self, serial: &str) -> Result<()> {
        // Prefer installed instrumentation APK (UiAutomation-capable on Android 14/15).
        const AGENT_APK: &[u8] = include_bytes!("../../android-daemon/phonecut-agent.apk");
        const AGENT_VERSION_CODE: u32 = 10;

        let pkg = self
            .adb
            .shell_string(serial, "pm path com.phonecut.agent 2>/dev/null || true")
            .await
            .unwrap_or_default();
        let mut need_install = !pkg.contains("package:");
        if !need_install {
            // Auto-update when an older agent is installed.
            let dumpsys = self
                .adb
                .shell_string(
                    serial,
                    "dumpsys package com.phonecut.agent 2>/dev/null | grep versionCode= | head -1",
                )
                .await
                .unwrap_or_default();
            let installed_vc = dumpsys
                .split('=')
                .nth(1)
                .and_then(|v| v.split_whitespace().next())
                .and_then(|v| v.trim().parse::<u32>().ok())
                .unwrap_or(0);
            if installed_vc < AGENT_VERSION_CODE {
                need_install = true;
            }
        }
        if need_install {
            // Bootstrap/update: push+install APK. Uses adb binary for push (sync not implemented); hot path stays socket-based.
            let tmp = std::env::temp_dir().join("phonecut-agent.apk");
            std::fs::write(&tmp, AGENT_APK).context("writing phonecut-agent.apk")?;
            let _ = tokio::process::Command::new("adb")
                .args([
                    "-s",
                    serial,
                    "push",
                    &tmp.to_string_lossy(),
                    "/data/local/tmp/phonecut-agent.apk",
                ])
                .output()
                .await;
            let _ = self
                .adb
                .shell_string(
                    serial,
                    "pm install -r -t /data/local/tmp/phonecut-agent.apk 2>&1 || true",
                )
                .await;
        }
        // Start instrumentation persistently (requested mode).
        let cmd = "nohup am instrument -w -e port 9008 com.phonecut.agent/.AgentInstrumentation >/data/local/tmp/phonecut-agent.log 2>&1 & echo started";
        let _ = self.adb.shell_string(serial, cmd).await?;

        // Give instrument time to come up; poll direct local port for a healthy daemon.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let local = Self::local_port_for_serial(serial);
        let addr = format!("127.0.0.1:{local}");
        let mut instrument_healthy = false;
        for _ in 0..6 {
            if let Ok(mut c) = DaemonConn::connect_addr(&addr).await {
                if let Ok(resp) = c.call("ping", &DaemonRequest::simple("ping")).await {
                    if resp.ok && resp.has_ui_automation == Some(true) {
                        instrument_healthy = true;
                        break;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if instrument_healthy {
            return Ok(());
        }
        let log_tail = self
            .adb
            .shell_string(
                serial,
                "tail -10 /data/local/tmp/phonecut-agent.log 2>/dev/null || true",
            )
            .await
            .unwrap_or_default();
        tracing::warn!(serial, log = %log_tail.trim(), "phonecut agent instrumentation not healthy; falling back to dex daemon");

        // Fallback: legacy dex daemon via app_process (shell uid).
        let _ = self.adb.shell_string(serial, "CLASSPATH=/data/local/tmp/phonecutd.dex app_process /data/local/tmp com.phonecut.daemon.PhonecutDaemon >/data/local/tmp/phonecutd.log 2>&1 & echo started").await;
        Ok(())
    }

    async fn roundtrip(
        conn: &mut DaemonConn,
        req: &DaemonRequest<'_>,
        timeout: Duration,
    ) -> Result<DaemonResponse> {
        let mut line = serde_json::to_string(req).context("encoding daemon request")?;
        line.push('\n');
        tokio::time::timeout(timeout, conn.writer.write_all(line.as_bytes()))
            .await
            .map_err(|_| anyhow!("timed out writing daemon request"))?
            .context("writing daemon request")?;
        tokio::time::timeout(timeout, conn.writer.flush())
            .await
            .map_err(|_| anyhow!("timed out flushing daemon request"))?
            .context("flushing daemon request")?;
        let mut resp_line = String::new();
        let n = tokio::time::timeout(timeout, conn.reader.read_line(&mut resp_line))
            .await
            .map_err(|_| anyhow!("timed out reading daemon response"))?
            .context("reading daemon response")?;
        if n == 0 {
            bail!("daemon closed connection");
        }
        let resp: DaemonResponse =
            serde_json::from_str(resp_line.trim()).context("decoding daemon response")?;
        if !resp.ok {
            bail!(resp
                .error
                .unwrap_or_else(|| "daemon returned error".to_string()));
        }
        Ok(resp)
    }

    async fn call(&self, serial: &str, req: &DaemonRequest<'_>) -> Result<DaemonResponse> {
        if !self.cfg.enabled {
            bail!("android daemon disabled");
        }
        let local_port = {
            let mut states = self.states.lock().await;
            let state = states.entry(serial.to_string()).or_default();
            if state.unavailable {
                bail!("android daemon unavailable for {serial}");
            }
            let local_port = state
                .local_port
                .unwrap_or_else(|| Self::local_port_for_serial(serial));
            state.local_port = Some(local_port);
            if let Some(conn) = state.conn.as_mut() {
                match Self::roundtrip(conn, req, Duration::from_secs(10)).await {
                    Ok(resp) => return Ok(resp),
                    Err(_) => {
                        state.conn = None;
                    }
                }
            }
            local_port
        };

        // Fast path for warm daemons (common for standalone CLI calls): try the stable
        // local port directly before any adb forward/pm-path/start work.
        if let Ok(mut conn) = Self::connect_local(local_port).await {
            if let Ok(resp) = Self::roundtrip(&mut conn, req, Duration::from_secs(10)).await {
                let mut states = self.states.lock().await;
                let state = states.entry(serial.to_string()).or_default();
                state.conn = Some(conn);
                state.local_port = Some(local_port);
                return Ok(resp);
            }
        }

        // (Re)connect path. If no daemon is reachable, mark unavailable so hot path
        // falls back immediately without repeated connect penalties.
        if let Err(e) = self.ensure_forward(serial, local_port).await {
            let mut states = self.states.lock().await;
            states.entry(serial.to_string()).or_default().unavailable = true;
            return Err(e);
        }
        let mut conn = match Self::connect_local(local_port).await {
            Ok(conn) => conn,
            Err(first_err) => {
                // Best-effort one-time bootstrap (only if a dex is already on device).
                let _ = self.try_start_remote(serial).await;
                tokio::time::sleep(Duration::from_millis(150)).await;
                let _ = self.ensure_forward(serial, local_port).await;
                match Self::connect_local(local_port).await {
                    Ok(conn) => conn,
                    Err(_) => {
                        let mut states = self.states.lock().await;
                        states.entry(serial.to_string()).or_default().unavailable = true;
                        return Err(first_err);
                    }
                }
            }
        };
        let resp = Self::roundtrip(&mut conn, req, Duration::from_secs(10)).await?;
        let mut states = self.states.lock().await;
        let state = states.entry(serial.to_string()).or_default();
        state.conn = Some(conn);
        state.unavailable = false;
        state.local_port = Some(local_port);
        Ok(resp)
    }

    pub async fn mark_unavailable(&self, serial: &str) {
        let mut states = self.states.lock().await;
        let state = states.entry(serial.to_string()).or_default();
        state.unavailable = true;
        state.conn = None;
    }

    pub async fn ping(&self, serial: &str) -> Result<()> {
        let _ = self.call(serial, &DaemonRequest::simple("ping")).await?;
        Ok(())
    }

    pub async fn ping_info(&self, serial: &str) -> Result<DaemonResponse> {
        self.call(serial, &DaemonRequest::simple("ping")).await
    }

    pub async fn dump_xml(&self, serial: &str) -> Result<String> {
        let resp = self.call(serial, &DaemonRequest::simple("dump")).await?;
        resp.xml
            .ok_or_else(|| anyhow!("daemon dump response missing xml"))
    }

    pub async fn tap(&self, serial: &str, x: i32, y: i32, long_press: bool) -> Result<()> {
        let mut req = DaemonRequest::simple(if long_press { "long_press" } else { "tap" });
        req.x = Some(x);
        req.y = Some(y);
        req.long_press = Some(long_press);
        self.call(serial, &req).await.map(|_| ())
    }

    pub async fn input_text(&self, serial: &str, text: &str, submit: bool) -> Result<()> {
        let mut req = DaemonRequest::simple("input_text");
        req.text = Some(text);
        req.submit = Some(submit);
        self.call(serial, &req).await.map(|_| ())
    }

    pub async fn swipe(
        &self,
        serial: &str,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        duration_ms: u64,
    ) -> Result<()> {
        let mut req = DaemonRequest::simple("swipe");
        req.x = Some(x1);
        req.y = Some(y1);
        req.x2 = Some(x2);
        req.y2 = Some(y2);
        req.duration_ms = Some(duration_ms);
        self.call(serial, &req).await.map(|_| ())
    }

    pub async fn key(&self, serial: &str, keycode: i32) -> Result<()> {
        let mut req = DaemonRequest::simple("key");
        req.keycode = Some(keycode);
        self.call(serial, &req).await.map(|_| ())
    }

    pub async fn wait_idle(&self, serial: &str, quiet_ms: u64, timeout_ms: u64) -> Result<bool> {
        let mut req = DaemonRequest::simple("wait_idle");
        req.quiet_ms = Some(quiet_ms);
        req.timeout_ms = Some(timeout_ms);
        let resp = self.call(serial, &req).await?;
        Ok(resp.idle.unwrap_or(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    async fn fake_daemon(script: Vec<&'static str>) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let handle = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (r, mut w) = stream.into_split();
            let mut lines = BufReader::new(r).lines();
            let mut i = 0usize;
            while let Ok(Some(_line)) = lines.next_line().await {
                let resp = script
                    .get(i)
                    .copied()
                    .unwrap_or("{\"ok\":false,\"error\":\"no script\"}");
                i += 1;
                w.write_all(resp.as_bytes()).await.unwrap();
                w.write_all(b"\n").await.unwrap();
                w.flush().await.unwrap();
            }
        });
        (addr, handle)
    }

    #[test]
    fn local_port_is_stable_and_in_range() {
        let a = DaemonManager::local_port_for_serial("emulator-5554");
        let b = DaemonManager::local_port_for_serial("emulator-5554");
        let c = DaemonManager::local_port_for_serial("192.168.1.2:5555");
        assert_eq!(a, b);
        assert!((18000..20000).contains(&a));
        assert!((18000..20000).contains(&c));
        assert_ne!(a, c);
    }

    #[tokio::test]
    async fn daemon_client_ping_dump_and_fallback_shape() {
        let (addr, _h) = fake_daemon(vec![
            "{\"ok\":true,\"message\":\"pong\",\"has_ui_automation\":false}",
            "{\"ok\":true,\"xml\":\"<?xml version='1.0'?><hierarchy><node text=\\\"Hi\\\" bounds=\\\"[0,0][1,1]\\\"/></hierarchy>\"}",
        ])
        .await;
        let mut client = DaemonConn::connect_addr(&addr).await.unwrap();
        let ping = client
            .call("ping", &DaemonRequest::simple("ping"))
            .await
            .unwrap();
        assert!(ping.ok);
        assert_eq!(ping.has_ui_automation, Some(false));

        let dump = client
            .call("dump", &DaemonRequest::simple("dump"))
            .await
            .unwrap();
        assert!(dump.ok);
        assert!(dump.xml.unwrap().contains("<hierarchy"));
    }

    #[tokio::test]
    async fn daemon_client_returns_error_response() {
        let (addr, _h) = fake_daemon(vec![
            "{\"ok\":false,\"error\":\"uiautomation unavailable\"}",
        ])
        .await;
        let mut client = DaemonConn::connect_addr(&addr).await.unwrap();
        let err = client
            .call("dump", &DaemonRequest::simple("dump"))
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("uiautomation unavailable"));
    }
}
