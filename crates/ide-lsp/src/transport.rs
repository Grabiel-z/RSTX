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

pub(crate) async fn read_framed_message(output: &mut BufReader<ChildStdout>) -> Result<Value> {
    let mut content_length = None;
    loop {
        let mut line = String::new();
        let read = output
            .read_line(&mut line)
            .await
            .context("could not read LSP header")?;
        if read == 0 {
            bail!("language server closed its output")
        }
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
    let mut payload = vec![0; length];
    output
        .read_exact(&mut payload)
        .await
        .context("truncated LSP message body")?;
    serde_json::from_slice(&payload).context("invalid JSON-RPC message from language server")
}
