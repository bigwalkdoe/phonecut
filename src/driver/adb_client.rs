use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Minimal ADB server smart-socket client (host:5037).
///
/// This avoids per-command `adb` process spawning. It intentionally implements
/// only the services phonecut needs; unsupported cases fall back to the legacy
/// adb binary path in the driver.
#[derive(Debug, Clone)]
pub struct AdbClient {
    addr: SocketAddr,
    connect_timeout: Duration,
    io_timeout: Duration,
}

impl Default for AdbClient {
    fn default() -> Self {
        Self::new()
    }
}

impl AdbClient {
    pub fn new() -> Self {
        Self {
            addr: SocketAddr::from(([127, 0, 0, 1], 5037)),
            connect_timeout: Duration::from_millis(500),
            io_timeout: Duration::from_secs(30),
        }
    }

    pub fn with_addr(addr: SocketAddr) -> Self {
        Self {
            addr,
            connect_timeout: Duration::from_millis(500),
            io_timeout: Duration::from_secs(30),
        }
    }

    pub fn from_host_port(host: &str, port: u16) -> Result<Self> {
        let host = host.trim();
        let addr: SocketAddr = format!("{host}:{port}")
            .parse()
            .with_context(|| format!("invalid adb server address {host}:{port}"))?;
        Ok(Self::with_addr(addr))
    }

    async fn connect(&self) -> Result<TcpStream> {
        let stream = tokio::time::timeout(self.connect_timeout, TcpStream::connect(self.addr))
            .await
            .map_err(|_| anyhow!("timed out connecting to adb server at {}", self.addr))?
            .with_context(|| format!("connecting to adb server at {}", self.addr))?;
        let _ = stream.set_nodelay(true);
        Ok(stream)
    }

    async fn read_exactly(stream: &mut TcpStream, n: usize, what: &str) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; n];
        tokio::time::timeout(Duration::from_secs(30), stream.read_exact(&mut buf))
            .await
            .map_err(|_| anyhow!("timed out reading {what} from adb server"))?
            .with_context(|| format!("reading {what} from adb server"))?;
        Ok(buf)
    }

    async fn read_status(stream: &mut TcpStream) -> Result<()> {
        let status = Self::read_exactly(stream, 4, "status").await?;
        match status.as_slice() {
            b"OKAY" => Ok(()),
            b"FAIL" => {
                let len = Self::read_hex_len(stream).await?;
                let msg = Self::read_exactly(stream, len, "failure message").await?;
                let msg = String::from_utf8_lossy(&msg).trim().to_string();
                bail!("adb server error: {msg}");
            }
            _ => bail!(
                "unexpected adb server status: {:?}",
                String::from_utf8_lossy(&status)
            ),
        }
    }

    async fn read_hex_len(stream: &mut TcpStream) -> Result<usize> {
        let hex = Self::read_exactly(stream, 4, "length").await?;
        let hex = std::str::from_utf8(&hex).context("adb length was not hex utf-8")?;
        usize::from_str_radix(hex, 16).with_context(|| format!("invalid adb hex length {hex:?}"))
    }

    async fn send_service(stream: &mut TcpStream, service: &str) -> Result<()> {
        let payload = format!("{:04x}{}", service.len(), service);
        tokio::time::timeout(
            Duration::from_secs(30),
            stream.write_all(payload.as_bytes()),
        )
        .await
        .map_err(|_| anyhow!("timed out writing adb service request"))?
        .context("writing adb service request")?;
        Self::read_status(stream).await
    }

    async fn read_length_prefixed(&self, stream: &mut TcpStream) -> Result<Vec<u8>> {
        // Some host services return no payload; treat EOF on length as empty.
        let mut len_buf = [0u8; 4];
        match tokio::time::timeout(self.io_timeout, stream.read_exact(&mut len_buf)).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(Vec::new()),
            Ok(Err(e)) => return Err(e).context("reading adb payload length"),
            Err(_) => bail!("timed out reading adb payload length"),
        }
        let hex = std::str::from_utf8(&len_buf).context("adb length was not hex utf-8")?;
        let len = usize::from_str_radix(hex, 16)
            .with_context(|| format!("invalid adb hex length {hex:?}"))?;
        Self::read_exactly(stream, len, "payload").await
    }

    async fn read_to_end(&self, mut stream: TcpStream) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        tokio::time::timeout(self.io_timeout, stream.read_to_end(&mut out))
            .await
            .map_err(|_| anyhow!("timed out reading adb stream response"))?
            .context("reading adb stream response")?;
        Ok(out)
    }

    pub async fn host_service_string(&self, service: &str) -> Result<String> {
        let mut stream = self.connect().await?;
        Self::send_service(&mut stream, service).await?;
        let bytes = self.read_length_prefixed(&mut stream).await?;
        String::from_utf8(bytes).context("adb host service response was not UTF-8")
    }

    pub async fn host_service_ok(&self, service: &str) -> Result<()> {
        let mut stream = self.connect().await?;
        Self::send_service(&mut stream, service).await?;
        Ok(())
    }

    pub async fn devices_l(&self) -> Result<String> {
        self.host_service_string("host:devices-l").await
    }

    /// Run `exec:<cmd>` against a serial and return raw stdout bytes.
    /// `exec:` does not include the shell pty framing, so output is clean.
    pub async fn exec_bytes(&self, serial: &str, cmd: &str) -> Result<Vec<u8>> {
        let mut stream = self.connect().await?;
        Self::send_service(&mut stream, &format!("host:transport:{serial}")).await?;
        Self::send_service(&mut stream, &format!("exec:{cmd}")).await?;
        self.read_to_end(stream).await
    }

    /// Run `shell:<cmd>` against a serial and return raw output bytes.
    pub async fn shell_bytes(&self, serial: &str, cmd: &str) -> Result<Vec<u8>> {
        let mut stream = self.connect().await?;
        Self::send_service(&mut stream, &format!("host:transport:{serial}")).await?;
        Self::send_service(&mut stream, &format!("shell:{cmd}")).await?;
        self.read_to_end(stream).await
    }

    pub async fn shell_string(&self, serial: &str, cmd: &str) -> Result<String> {
        let bytes = self.shell_bytes(serial, cmd).await?;
        String::from_utf8(bytes).context("adb shell output was not UTF-8")
    }

    pub async fn exec_string(&self, serial: &str, cmd: &str) -> Result<String> {
        let bytes = self.exec_bytes(serial, cmd).await?;
        String::from_utf8(bytes).context("adb exec output was not UTF-8")
    }

    /// Request a forward. `local`/`remote` are adb forward specs like `tcp:12345`.
    pub async fn forward(&self, serial: &str, local: &str, remote: &str) -> Result<()> {
        let service = format!("host-serial:{serial}:forward:{local};{remote}");
        let mut stream = self.connect().await?;
        Self::send_service(&mut stream, &service).await?;
        // forward returns OKAY with no payload on success
        Ok(())
    }

    pub async fn forward_remove(&self, serial: &str, local: &str) -> Result<()> {
        let service = format!("host-serial:{serial}:killforward:{local}");
        self.host_service_ok(&service).await
    }

    /// Convenience: check server is reachable.
    pub async fn ping(&self) -> Result<()> {
        let mut stream = self.connect().await?;
        Self::send_service(&mut stream, "host:version").await?;
        let _ = self.read_length_prefixed(&mut stream).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn read_service(stream: &mut TcpStream) -> String {
        let mut len = [0u8; 4];
        stream.read_exact(&mut len).await.unwrap();
        let n = usize::from_str_radix(std::str::from_utf8(&len).unwrap(), 16).unwrap();
        let mut buf = vec![0u8; n];
        stream.read_exact(&mut buf).await.unwrap();
        String::from_utf8(buf).unwrap()
    }

    async fn write_okay(stream: &mut TcpStream) {
        stream.write_all(b"OKAY").await.unwrap();
    }

    async fn write_len_payload(stream: &mut TcpStream, payload: &str) {
        let msg = format!("{:04x}{}", payload.len(), payload);
        stream.write_all(msg.as_bytes()).await.unwrap();
    }

    #[tokio::test]
    async fn host_devices_l_reads_length_prefixed_payload() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let svc = read_service(&mut s).await;
            assert_eq!(svc, "host:devices-l");
            write_okay(&mut s).await;
            write_len_payload(
                &mut s,
                "List of devices attached\nabc\tdevice model:Pixel\n\n",
            )
            .await;
        });
        let client = AdbClient::with_addr(addr);
        let out = client.devices_l().await.unwrap();
        assert!(out.contains("abc\tdevice"));
    }

    #[tokio::test]
    async fn exec_bytes_transports_and_reads_stream() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            assert_eq!(read_service(&mut s).await, "host:transport:serial1");
            write_okay(&mut s).await;
            assert_eq!(read_service(&mut s).await, "exec:echo hi");
            write_okay(&mut s).await;
            s.write_all(b"hi\n").await.unwrap();
        });
        let client = AdbClient::with_addr(addr);
        let out = client.exec_string("serial1", "echo hi").await.unwrap();
        assert_eq!(out, "hi\n");
    }

    #[tokio::test]
    async fn fail_status_returns_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = read_service(&mut s).await;
            s.write_all(b"FAIL").await.unwrap();
            write_len_payload(&mut s, "device not found").await;
        });
        let client = AdbClient::with_addr(addr);
        let err = client.devices_l().await.unwrap_err().to_string();
        assert!(err.contains("device not found"));
    }
}
