//! One read-only tool over stdin/stdout. No listener, robot socket, or
//! user-supplied commands. The process exits when its client disconnects.
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};

const NAME: &str = "get_device_stats";
const VERSION: &str = "2025-11-25";
const MAX_LINE: u64 = 64 * 1024;

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn reply(request: Value, initialized: &mut bool, sample: &impl Fn() -> Value) -> Option<Value> {
    let id = &request["id"];
    if request["jsonrpc"] != "2.0" || !request["method"].is_string() {
        return Some(error(&Value::Null, -32600, "Invalid request"));
    }
    // Notifications (including initialized and cancellation) need no reply.
    request.get("id")?;
    if !(id.is_string() || id.is_number()) {
        return Some(error(&Value::Null, -32600, "Invalid request ID"));
    }
    let params = &request["params"];
    let result = match request["method"].as_str()? {
        "initialize" => {
            let version = match params["protocolVersion"].as_str() {
                Some(v @ ("2025-06-18" | VERSION)) => v,
                _ => VERSION,
            };
            *initialized = true;
            json!({
                "protocolVersion":version,
                "serverInfo":{"name":"sourccey-device-stats","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"tools":{"listChanged":false}}
            })
        }
        "ping" => json!({}),
        _ if !*initialized => return Some(error(id, -32002, "Initialize first")),
        "tools/list" => json!({"tools":[{
            "name":NAME,
            "description":"Read a fresh Raspberry Pi snapshot: CPU and cores, clock, load, RAM, swap, storage, temperature and fan. Missing readings are null. No motion or control access.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
        }]}),
        "tools/call" => {
            if params["name"] != NAME
                || params
                    .get("arguments")
                    .is_some_and(|args| args != &json!({}))
            {
                return Some(error(
                    id,
                    -32602,
                    "Expected get_device_stats with no arguments",
                ));
            }
            let data = sample();
            json!({"content":[{"type":"text","text":data.to_string()}],"structuredContent":data})
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

pub fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    sample: impl Fn() -> Value,
) -> io::Result<()> {
    let mut initialized = false;
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = input.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)?;
        if size == 0 {
            return Ok(());
        }
        if size as u64 == MAX_LINE && !line.ends_with(b"\n") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Message too large",
            ));
        }
        let response = match serde_json::from_slice(&line) {
            Ok(request) => reply(request, &mut initialized, &sample),
            Err(_) => Some(error(&Value::Null, -32700, "Parse error")),
        };
        if let Some(message) = response {
            serde_json::to_writer(&mut output, &message)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn only_valid_stats_calls_read_the_device() {
        let input = br#"{"jsonrpc":"2.0","id":0,"method":"tools/call","params":{"name":"get_device_stats"}}
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"drive","arguments":{}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_device_stats","arguments":{"path":"/"}}}
{"jsonrpc":"2.0","id":"sample","method":"tools/call","params":{"name":"get_device_stats","arguments":{}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"get_device_stats"}}
"#;
        let mut out = Vec::new();
        let count = Cell::new(0);
        serve(&input[..], &mut out, || {
            count.set(count.get() + 1);
            json!({"sequence":count.get(),"thermal":null})
        })
        .unwrap();
        let replies: Vec<Value> = std::str::from_utf8(&out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 7);
        assert_eq!(replies[0]["error"]["code"], -32002);
        assert_eq!(replies[1]["result"]["protocolVersion"], "2025-06-18");
        let tools = replies[2]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], NAME);
        assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
        for i in [3, 4] {
            assert_eq!(replies[i]["error"]["code"], -32602);
        }
        assert_eq!(replies[5]["id"], "sample");
        assert_eq!(replies[5]["result"]["structuredContent"]["sequence"], 1);
        assert_eq!(replies[6]["result"]["structuredContent"]["sequence"], 2);
        assert_eq!(count.get(), 2);
    }
}
