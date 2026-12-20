pub mod tools;

use anyhow::Result;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::mcp::tools::ToolExecutor;

pub struct McpServer {
    tools: ToolExecutor,
}

impl McpServer {
    pub fn new(tools: ToolExecutor) -> Self {
        Self { tools }
    }

    pub async fn handle_message(&self, message: Value) -> Option<Value> {
        let obj = match message.as_object() {
            Some(o) => o,
            None => {
                let id = message.get("id").cloned().unwrap_or(Value::Null);
                return Some(error_response(id, -32600, "Invalid Request"));
            }
        };

        // Notifications (no id field): no response and no tool execution.
        if !obj.contains_key("id") {
            return None;
        }

        let id = obj.get("id").cloned().unwrap_or(Value::Null);

        let jsonrpc_ok = obj.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
        let method = obj.get("method").and_then(Value::as_str);
        if !jsonrpc_ok || method.is_none() {
            return Some(error_response(id, -32600, "Invalid Request"));
        }
        let method = method.unwrap();

        match method {
            "initialize" => Some(self.handle_initialize(id, obj.get("params"))),
            "ping" => Some(json!({"jsonrpc": "2.0", "id": id, "result": {}})),
            "tools/list" => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": ToolExecutor::list_tools()
            })),
            "tools/call" => Some(self.handle_tools_call(id, obj.get("params")).await),
            _ => Some(error_response(
                id,
                -32601,
                format!("Method not found: {method}"),
            )),
        }
    }

    fn handle_initialize(&self, id: Value, params: Option<&Value>) -> Value {
        let requested = params
            .and_then(|p| p.get("protocolVersion"))
            .and_then(Value::as_str);
        let version = match requested {
            Some("2024-11-05") | Some("2025-03-26") => requested.unwrap(),
            _ => "2024-11-05",
        };
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "phonecut",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        })
    }

    async fn handle_tools_call(&self, id: Value, params: Option<&Value>) -> Value {
        let Some(params) = params.and_then(Value::as_object) else {
            return error_response(id, -32602, "Invalid params: expected object");
        };
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return error_response(id, -32602, "Invalid params: name must be a string");
        };
        let arguments = match params.get("arguments") {
            None => json!({}),
            Some(v) if v.is_object() => v.clone(),
            Some(_) => {
                return error_response(id, -32602, "Invalid params: arguments must be an object");
            }
        };

        match self.tools.call(name, arguments).await {
            Some(result) => {
                let result = serde_json::to_value(result).expect("ToolResult serializes");
                json!({"jsonrpc": "2.0", "id": id, "result": result})
            }
            None => error_response(id, -32602, format!("Unknown tool: {name}")),
        }
    }

    pub async fn handle_line(&self, line: &str) -> Option<String> {
        if line.trim().is_empty() {
            return None;
        }
        let message: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                let resp = error_response(Value::Null, -32700, "Parse error");
                return Some(serde_json::to_string(&resp).expect("json"));
            }
        };
        let resp = self.handle_message(message).await?;
        Some(serde_json::to_string(&resp).expect("json"))
    }

    pub async fn serve<R, W>(tools: ToolExecutor, reader: R, writer: W) -> Result<()>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let server = Self::new(tools);
        let mut lines = BufReader::new(reader).lines();
        let mut writer = writer;
        while let Some(line) = lines.next_line().await? {
            if line.trim().is_empty() {
                continue;
            }
            if let Some(response) = server.handle_line(&line).await {
                writer.write_all(response.as_bytes()).await?;
                writer.write_all(b"\n").await?;
                writer.flush().await?;
            }
        }
        Ok(())
    }
}

pub async fn run_stdio(tools: ToolExecutor) -> Result<()> {
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    McpServer::serve(tools, stdin, stdout).await
}

fn error_response(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::driver::Platform;
    use crate::mcp::tools::test_support::{device, MockDriver};
    use crate::mcp::tools::ToolExecutor;
    use serde_json::{json, Value};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn test_tools() -> ToolExecutor {
        ToolExecutor::with_drivers(
            Config::default(),
            Arc::new(MockDriver::default()),
            Arc::new(MockDriver::default()),
        )
    }

    fn test_tools_with_android_device() -> ToolExecutor {
        let android = Arc::new(MockDriver {
            devices: vec![device(Platform::Android, "emulator-5554")],
            ..Default::default()
        });
        ToolExecutor::with_drivers(Config::default(), android, Arc::new(MockDriver::default()))
    }

    #[tokio::test]
    async fn initialize_returns_server_info_and_tool_capability() {
        let server = McpServer::new(test_tools());

        let supported = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}
            }))
            .await
            .expect("response");
        assert_eq!(supported["jsonrpc"], "2.0");
        assert_eq!(supported["id"], 1);
        assert_eq!(supported["result"]["protocolVersion"], "2025-03-26");
        assert!(supported["result"]["capabilities"]["tools"].is_object());
        assert_eq!(supported["result"]["serverInfo"]["name"], "phonecut");
        assert_eq!(
            supported["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );

        let unsupported = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "initialize",
                "params": {"protocolVersion": "2099-01-01"}
            }))
            .await
            .expect("response");
        assert_eq!(unsupported["result"]["protocolVersion"], "2024-11-05");
    }

    #[tokio::test]
    async fn notifications_initialized_produces_no_response() {
        let server = McpServer::new(test_tools());
        let notif = server
            .handle_message(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        assert!(notif.is_none());

        let notif_call = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "method": "tools/call",
                "params": {"name": "mobile_list_devices", "arguments": {}}
            }))
            .await;
        assert!(notif_call.is_none());
    }

    #[tokio::test]
    async fn tools_list_returns_all_thirteen_tools() {
        let server = McpServer::new(test_tools());
        let resp = server
            .handle_message(json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}))
            .await
            .expect("response");
        let tools = resp["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 13);
    }

    #[tokio::test]
    async fn ping_returns_empty_object() {
        let server = McpServer::new(test_tools());
        let resp = server
            .handle_message(json!({"jsonrpc":"2.0","id":4,"method":"ping"}))
            .await
            .expect("response");
        assert_eq!(resp["result"], json!({}));
    }

    #[tokio::test]
    async fn unknown_method_returns_minus_32601() {
        let server = McpServer::new(test_tools());
        let resp = server
            .handle_message(json!({"jsonrpc":"2.0","id":5,"method":"nope/method"}))
            .await
            .expect("response");
        assert_eq!(resp["error"]["code"], -32601);
        assert_eq!(resp["id"], 5);
    }

    #[tokio::test]
    async fn unknown_tool_returns_minus_32602() {
        let server = McpServer::new(test_tools());
        let resp = server
            .handle_message(json!({
                "jsonrpc":"2.0",
                "id":6,
                "method":"tools/call",
                "params":{"name":"nope","arguments":{}}
            }))
            .await
            .expect("response");
        assert_eq!(resp["error"]["code"], -32602);
        assert_eq!(resp["id"], 6);
    }

    #[tokio::test]
    async fn malformed_json_returns_minus_32700_with_null_id() {
        let server = McpServer::new(test_tools());
        let line = server.handle_line("{bad").await.expect("response");
        let resp: Value = serde_json::from_str(&line).expect("json");
        assert_eq!(resp["error"]["code"], -32700);
        assert!(resp["id"].is_null());
    }

    #[tokio::test]
    async fn invalid_request_forms_return_minus_32600() {
        let server = McpServer::new(test_tools());

        let batch = server
            .handle_message(json!([1, 2]))
            .await
            .expect("response");
        assert_eq!(batch["error"]["code"], -32600);
        assert!(batch["id"].is_null());

        let missing_method = server
            .handle_message(json!({"jsonrpc":"2.0","id":7}))
            .await
            .expect("response");
        assert_eq!(missing_method["error"]["code"], -32600);
        assert_eq!(missing_method["id"], 7);

        let wrong_version = server
            .handle_message(json!({"jsonrpc":"1.0","id":8,"method":"ping"}))
            .await
            .expect("response");
        assert_eq!(wrong_version["error"]["code"], -32600);
        assert_eq!(wrong_version["id"], 8);
    }

    #[tokio::test]
    async fn tool_execution_error_returns_iserror_result() {
        let server = McpServer::new(test_tools());
        let resp = server
            .handle_message(json!({
                "jsonrpc":"2.0",
                "id":9,
                "method":"tools/call",
                "params":{"name":"mobile_tap","arguments":{"device_id":"emulator-5554"}}
            }))
            .await
            .expect("response");
        assert!(
            resp.get("error").is_none(),
            "should be tool result, not jsonrpc error: {resp}"
        );
        assert_eq!(resp["result"]["isError"], true);
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("provide ref_id or both x and y"), "{text}");
    }

    #[tokio::test]
    async fn tools_call_list_devices_returns_text_content() {
        let server = McpServer::new(test_tools_with_android_device());
        let resp = server
            .handle_message(json!({
                "jsonrpc":"2.0",
                "id":10,
                "method":"tools/call",
                "params":{"name":"mobile_list_devices","arguments":{}}
            }))
            .await
            .expect("response");
        assert_eq!(resp["result"]["isError"], false);
        assert_eq!(resp["result"]["content"][0]["type"], "text");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(text).expect("json array");
        let arr = parsed.as_array().expect("array");
        assert!(
            arr.iter().any(|d| d["device_id"] == "emulator-5554"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn serve_processes_newline_delimited_messages_and_continues_after_bad_line() {
        let (mut client, server_reader) = tokio::io::duplex(4096);
        // Generous output buffer: the tools/list response carries every tool
        // schema (>4 KB), and the test reads it only after serve() returns.
        let (server_writer, mut server_output) = tokio::io::duplex(64 * 1024);

        let tools = test_tools();
        let serve =
            tokio::spawn(
                async move { McpServer::serve(tools, server_reader, server_writer).await },
            );

        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-03-26\"}}\n",
            "{bad\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n"
        );
        client.write_all(input.as_bytes()).await.unwrap();
        drop(client); // close input => EOF

        let result = serve.await.unwrap();
        assert!(result.is_ok(), "serve should return Ok on EOF: {result:?}");

        let mut out = String::new();
        server_output.read_to_string(&mut out).await.unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3, "expected 3 response lines, got: {out:?}");

        let msgs: Vec<Value> = lines
            .iter()
            .map(|l| serde_json::from_str(l).expect("each line should be json"))
            .collect();
        let ids: Vec<Value> = msgs.iter().map(|m| m["id"].clone()).collect();
        assert_eq!(ids, vec![json!(1), Value::Null, json!(2)]);
        assert_eq!(msgs[0]["result"]["serverInfo"]["name"], "phonecut");
        assert_eq!(msgs[1]["error"]["code"], -32700);
        assert!(msgs[2]["result"]["tools"].is_array());
    }
}
