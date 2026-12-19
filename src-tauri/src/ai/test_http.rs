//! Local-only HTTP fixtures; no provider accounts or model downloads required.

use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

pub async fn server(
    status: u16,
    body: String,
) -> (String, tokio::task::JoinHandle<(String, Value)>) {
    server_impl(status, body, false).await
}

pub async fn hanging_server() -> (String, tokio::task::JoinHandle<(String, Value)>) {
    server_impl(200, chat_body("Partial", false), true).await
}

/// Serves one fixed body per connection, in order, and returns every
/// request's request line + headers once all have been served. For GET
/// downloads (no request body). The URL has no path suffix.
pub async fn files_server(
    bodies: Vec<(u16, Vec<u8>)>,
) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    files_server_impl(bodies.into_iter().map(|(s, b)| (s, b, None)).collect()).await
}

/// Like [`files_server`] for one body whose `Content-Length` overstates
/// the payload, so the client sees a truncated transfer.
pub async fn files_server_short(body: Vec<u8>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    files_server_impl(vec![(200, body, Some(64))]).await
}

async fn files_server_impl(
    bodies: Vec<(u16, Vec<u8>, Option<usize>)>,
) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut requests = Vec::new();
        for (status, body, short_by) in bodies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let headers = loop {
                let mut buf = [0; 4096];
                let count = socket.read(&mut buf).await.unwrap();
                assert_ne!(count, 0);
                bytes.extend_from_slice(&buf[..count]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    break String::from_utf8(bytes[..end].to_vec()).unwrap();
                }
            };
            requests.push(headers);
            let declared = body.len() + short_by.unwrap_or(0);
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 {status} Fixture\r\nContent-Type: application/octet-stream\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            // Deliberately split the payload across network reads.
            for chunk in body.chunks(7) {
                if socket.write_all(chunk).await.is_err() {
                    break;
                }
            }
        }
        requests
    });
    (url, task)
}

async fn server_impl(
    status: u16,
    body: String,
    keep_open: bool,
) -> (String, tokio::task::JoinHandle<(String, Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        let (headers, start, length) = loop {
            let mut buf = [0; 4096];
            let count = socket.read(&mut buf).await.unwrap();
            assert_ne!(count, 0);
            bytes.extend_from_slice(&buf[..count]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8(bytes[..end].to_vec()).unwrap();
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length: ")
                            .map(|n| n.parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                break (headers, end + 4, length);
            }
        };
        while bytes.len() < start + length {
            let mut buf = [0; 4096];
            let count = socket.read(&mut buf).await.unwrap();
            assert_ne!(count, 0);
            bytes.extend_from_slice(&buf[..count]);
        }
        let request = if length == 0 {
            Value::Null
        } else {
            serde_json::from_slice(&bytes[start..start + length]).unwrap()
        };
        let framing = if keep_open {
            "Transfer-Encoding: chunked".into()
        } else {
            format!("Content-Length: {}", body.len())
        };
        socket.write_all(format!(
            "HTTP/1.1 {status} Fixture\r\nContent-Type: text/event-stream\r\n{framing}\r\nConnection: close\r\n\r\n",
        ).as_bytes()).await.unwrap();
        let body = if keep_open {
            format!("{:x}\r\n{body}\r\n", body.len())
        } else {
            body
        };
        // Deliberately split UTF-8 and SSE frames across network reads.
        for chunk in body.as_bytes().chunks(7) {
            if socket.write_all(chunk).await.is_err() {
                break;
            }
        }
        if keep_open {
            let mut buf = [0; 1];
            let closed =
                tokio::time::timeout(std::time::Duration::from_secs(5), socket.read(&mut buf))
                    .await
                    .expect("cancellation must close the HTTP exchange");
            assert!(matches!(closed, Ok(0) | Err(_)));
        }
        (headers, request)
    });
    (url, task)
}

pub fn channel<T>() -> (
    tauri::ipc::Channel<T>,
    tokio::sync::mpsc::UnboundedReceiver<Value>,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let channel = tauri::ipc::Channel::new(move |body| {
        let tauri::ipc::InvokeResponseBody::Json(body) = body else {
            panic!("expected JSON event");
        };
        tx.send(serde_json::from_str(&body).unwrap()).unwrap();
        Ok(())
    });
    (channel, rx)
}

pub async fn next_event(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Value>) -> Value {
    tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

pub fn chat_body(text: &str, finish: bool) -> String {
    let delta = serde_json::json!({"choices":[{"index":0,"delta":{"content":text}}]});
    let mut body = format!("data: {delta}\n\n");
    if finish {
        body.push_str(
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        );
        body.push_str(
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":7}}\n\n",
        );
        body.push_str("data: [DONE]\n\n");
    }
    body
}
