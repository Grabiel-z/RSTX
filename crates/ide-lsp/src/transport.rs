use super::*;

pub(crate) fn json_rpc_notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

pub(crate) fn cancel_request_notification(id: u64) -> Value {
    json_rpc_notification("$/cancelRequest", json!({ "id": id }))
}

pub(crate) fn encode_framed_message(message: &Value) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(message).context("could not encode LSP message")?;
    let mut framed = format!("Content-Length: {}\r\n\r\n", payload.len()).into_bytes();
    framed.extend_from_slice(&payload);
    Ok(framed)
}

/// Hard limit for a single message coming from the language server.
pub(crate) const MAX_LSP_MESSAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_LSP_HEADER_BYTES: usize = 8 * 1024;

pub(crate) async fn read_framed_message(output: &mut BufReader<ChildStdout>) -> Result<Value> {
    let mut content_length = None;
    let mut header_bytes = 0usize;
    loop {
        // Read the header line byte by byte so a server that never sends a
        // newline cannot grow the buffer past the limit.
        let mut header = Vec::new();
        loop {
            let mut byte = [0u8; 1];
            let read = output
                .read(&mut byte)
                .await
                .context("could not read LSP header")?;
            if read == 0 {
                bail!("language server closed its output")
            }
            header.push(byte[0]);
            header_bytes += 1;
            if header_bytes > MAX_LSP_HEADER_BYTES {
                bail!("LSP header exceeded {MAX_LSP_HEADER_BYTES} bytes");
            }
            if byte[0] == b'\n' {
                break;
            }
        }
        let line = String::from_utf8_lossy(&header);
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.trim().split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .context("invalid LSP content length")?,
            );
        }
    }
    let length = content_length.context("LSP message omitted Content-Length")?;
    if length > MAX_LSP_MESSAGE_BYTES {
        bail!("LSP message of {length} bytes exceeds the {MAX_LSP_MESSAGE_BYTES} byte limit");
    }
    let mut payload = vec![0; length];
    output
        .read_exact(&mut payload)
        .await
        .context("truncated LSP message body")?;
    serde_json::from_slice(&payload).context("invalid JSON-RPC message from language server")
}
