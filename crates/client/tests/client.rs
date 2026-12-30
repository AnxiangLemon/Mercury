//! Exercise the public IPC shapes against throwaway loopback endpoints only.
use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use flate2::{Compression, write::GzEncoder};
use mercury_client::dispatch;
use mercury_core::Context;
use serde_json::{Value, json};
use std::{
    io::Write,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

fn context() -> (tempfile::TempDir, Context) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::new(dir.path().to_owned());
    (dir, ctx)
}

async fn call(ctx: &Context, method: &str, args: &[Value]) -> Value {
    tokio::time::timeout(Duration::from_secs(10), dispatch(method, args, ctx))
        .await
        .expect("client call timed out")
        .unwrap()
}

async fn http_call(ctx: &Context, payload: Value) -> Value {
    let v = call(ctx, "SendHTTPRequest", &[json!(payload.to_string())]).await;
    serde_json::from_str(v.as_str().unwrap()).unwrap()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut w = GzEncoder::new(vec![], Compression::fast());
    w.write_all(bytes).unwrap();
    w.finish().unwrap()
}

async fn endpoint() -> (String, TcpListener) {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    (format!("http://{}", server.local_addr().unwrap()), server)
}

async fn accept(listener: &TcpListener) -> (TcpStream, String, Vec<u8>) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut reader = BufReader::new(stream);
    let mut headers = String::new();
    let mut length: usize = 0;
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).await.unwrap() > 0);
        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        if line == "\r\n" {
            break;
        }
        headers.push_str(&line);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.unwrap();
    (reader.into_inner(), headers, body)
}

async fn reply(mut socket: TcpStream, extra: &str, data: &[u8]) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n{extra}\r\n",
        data.len()
    );
    socket.write_all(head.as_bytes()).await.unwrap();
    socket.write_all(data).await.unwrap();
}

#[tokio::test]
async fn http_binary_request_gzip_text_history_and_redaction() {
    let (_dir, ctx) = context();
    let changes = Arc::new(Mutex::new(vec![]));
    let events = changes.clone();
    let ctx = ctx
        .with_emitter(move |name, payload| events.lock().unwrap().push((name.to_owned(), payload)));
    let (url, server) = endpoint().await;
    let task = tokio::spawn(async move {
        let (socket, headers, body) = accept(&server).await;
        assert!(headers.starts_with("POST /p?k=1&access_token=dummy HTTP/1.1"));
        assert_eq!(body, [0, 255, 1]);
        let gbk = encoding_rs::GBK.encode("中文").0;
        reply(socket,"Content-Encoding: gzip\r\nContent-Type: text/html; charset=gbk\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\n",&gzip(&gbk)).await;
    });
    let result=http_call(&ctx,json!({
        "method":"post","url":format!("{url}/p?k=1&access_token=dummy"),
        "headers":{"Authorization":"dummy","Cookie":"test=1","X-Name":"keep","Content-Length":"123"},
        "bodyBase64":STANDARD.encode([0,255,1]),"requestId":"binary"
    })).await;
    assert_eq!(result["statusCode"], 200, "{result}");
    task.await.unwrap();
    assert_eq!(result["charset"], "gbk");
    assert_eq!(result["body"], "中文");
    assert_eq!(
        result["bodyBase64"],
        STANDARD.encode(encoding_rs::GBK.encode("中文").0)
    );
    assert_eq!(result["setCookies"], json!(["a=1", "b=2"]));
    assert!(result["headers"]["Set-Cookie"].is_null());
    assert_eq!(result["headers"]["Content-Type"], "text/html; charset=gbk");
    assert!(result["timings"]["total"].is_f64());
    assert_eq!(call(&ctx, "ListRequestCookies", &[]).await, json!([]));

    let list = call(&ctx, "ListRequestHistory", &[]).await;
    let id = list[0]["id"].clone();
    assert!(list[0]["request"].is_null());
    assert_eq!(list[0]["bytes"], result["size"]);
    assert_eq!(list[0]["contentType"], "text/html");
    assert_eq!(list[0]["protocol"], "HTTP/1.1");
    assert!(list[0]["phases"]["receive"].is_f64());
    assert_eq!(list[0]["url"], format!("{url}/p?k=1"));
    let detail = call(&ctx, "GetRequestHistory", std::slice::from_ref(&id)).await;
    assert_eq!(detail["request"]["headers"], json!({"X-Name":"keep"}));
    assert_eq!(detail["redacted"], true);
    assert!(detail["request"]["requestId"].is_null());
    call(&ctx, "ClearRequestHistory", &[]).await;
    assert!(dispatch("GetRequestHistory", &[id], &ctx).await.is_err());
    assert_eq!(
        *changes.lock().unwrap(),
        vec![
            ("mercury:history-changed".into(), Value::Null),
            ("mercury:history-changed".into(), Value::Null)
        ]
    );
}

#[tokio::test]
async fn redirect_jar_opt_in_manual_override_and_delete() {
    let (_dir, ctx) = context();
    let (url, server) = endpoint().await;
    let task = tokio::spawn(async move {
        for i in 0..6 {
            let (mut stream, headers, _) = accept(&server).await;
            if i == 0 || i == 5 {
                stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: /api/end\r\nSet-Cookie: item=a; Path=/\r\nSet-Cookie: bad=a; Domain=example.org\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            } else {
                let cookie = headers
                    .lines()
                    .find(|s| s.to_lowercase().starts_with("cookie:"))
                    .unwrap_or_default();
                reply(stream, "", cookie.as_bytes()).await;
            }
        }
    });
    let res = http_call(&ctx, json!({"url":url,"useCookieJar":true})).await;
    assert_eq!(res["statusCode"], 200, "{res}");
    assert_eq!(res["redirects"][0]["statusCode"], 302);
    assert_eq!(res["finalUrl"], format!("{url}/api/end"));
    assert_eq!(res["body"], "cookie: item=a");
    let jar = call(&ctx, "ListRequestCookies", &[]).await;
    assert_eq!(jar.as_array().unwrap().len(), 1);
    let optout = http_call(&ctx, json!({"url":url})).await;
    assert_eq!(optout["body"], "");
    let manual = http_call(
        &ctx,
        json!({"url":url,"headers":{"Cookie":"item=b"},"useCookieJar":true}),
    )
    .await;
    assert_eq!(manual["body"], "cookie: item=b");
    call(
        &ctx,
        "DeleteRequestCookie",
        &[json!("127.0.0.1"), json!("/"), json!("item")],
    )
    .await;
    let empty = http_call(&ctx, json!({"url":url,"useCookieJar":true})).await;
    assert_eq!(empty["body"], "");
    let stopped = http_call(&ctx, json!({"url":url,"noRedirect":true})).await;
    assert_eq!(stopped["statusCode"], 302);
    assert_eq!(stopped["redirects"], json!([]));
    task.await.unwrap();
}

#[tokio::test]
async fn cross_origin_redirect_does_not_forward_custom_headers() {
    let (_dir, ctx) = context();
    let (source, first) = endpoint().await;
    let (dest, second) = endpoint().await;
    let task = tokio::spawn(async move {
        let (mut socket, _, _) = accept(&first).await;
        socket.write_all(format!("HTTP/1.1 302 Found\r\nLocation: {dest}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let (socket, headers, _) = accept(&second).await;
        reply(socket, "", headers.as_bytes()).await;
    });
    let res = http_call(
        &ctx,
        json!({"url":source,"headers":{"X-Custom":"private","Cookie":"temp=private"}}),
    )
    .await;
    assert_eq!(res["statusCode"], 200, "{res}");
    assert!(!res["body"].as_str().unwrap().contains("private"));
    task.await.unwrap();
}

#[tokio::test]
async fn sse_event_boundaries_and_open_stream_cancellation() {
    let (_dir, ctx) = context();
    let (sender, mut events) = mpsc::unbounded_channel();
    let ctx = ctx.with_emitter(move |name, event| {
        if name == "request-stream" {
            sender.send(event).unwrap()
        }
    });
    let (url, listener) = endpoint().await;
    let endpoint = tokio::spawn(async move {
        let (mut socket, _, _) = accept(&listener).await;
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n").await.unwrap();
        for part in [
            "\u{feff}event: hello\r\nid: 7\r\ndata: a\r\ndata: b\r",
            "\n\r\n: ping\rdata:c\r\r",
        ] {
            socket.write_all(part.as_bytes()).await.unwrap();
            tokio::task::yield_now().await;
        }
        let mut buf = [0; 1];
        let _ = socket.read(&mut buf).await;
    });
    let pending = ctx.clone();
    let request = tokio::spawn(async move {
        http_call(&pending, json!({"url":url,"requestId":"sse","timeout":1})).await
    });
    let mut received = vec![];
    for _ in 0..3 {
        received.push(
            tokio::time::timeout(Duration::from_secs(5), events.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    assert_eq!(received[0]["type"], "open");
    assert_eq!(received[1]["event"], "hello");
    assert_eq!(received[1]["bytes"], 3);
    assert_eq!(received[1]["data"], "a\nb");
    assert_eq!(received[2]["id"], "7");
    assert_eq!(received[2]["data"], "c");
    assert_eq!(call(&ctx, "CancelHTTPRequest", &[json!("sse")]).await, true);
    let result = request.await.unwrap();
    assert_eq!(result["stream"], true);
    assert_eq!(result["receivedCount"], 2);
    assert_eq!(result["receivedBytes"], 4);
    assert_eq!(result["streamCancelled"], true);
    assert!(result["body"].as_str().unwrap().contains("data:c"));
    assert!(result["error"].is_null());
    assert_eq!(
        call(&ctx, "CancelHTTPRequest", &[json!("sse")]).await,
        false
    );
    endpoint.await.unwrap();
}

#[tokio::test]
async fn compressed_sse_and_non_utf8_body() {
    let (_dir, ctx) = context();
    let (url, listener) = endpoint().await;
    let task = tokio::spawn(async move {
        let (socket, _, _) = accept(&listener).await;
        reply(
            socket,
            "Content-Type: text/event-stream\r\nContent-Encoding: gzip\r\n",
            &gzip(b"data: sample\n\n"),
        )
        .await;
        let (socket, _, _) = accept(&listener).await;
        reply(
            socket,
            "Content-Type: application/octet-stream\r\n",
            &[0, 255, 254, 1],
        )
        .await;
    });
    let stream = http_call(&ctx, json!({"url":url})).await;
    assert_eq!(stream["body"], "data: sample\n\n", "{stream}");
    let binary = http_call(&ctx, json!({"url":url})).await;
    assert_eq!(binary["body"], "");
    assert_eq!(binary["bodyBase64"], STANDARD.encode([0, 255, 254, 1]));
    task.await.unwrap();
}

#[tokio::test]
async fn timeout_cancel_and_duplicate_id_are_scoped() {
    let (_dir, ctx) = context();
    let (_other, ctx2) = context();
    let (url, listener) = endpoint().await;
    let payload = json!({"url":url,"timeout":1,"requestId":"slow"});
    let owner = ctx.clone();
    let start = payload.clone();
    let req = tokio::spawn(async move { http_call(&owner, start).await });
    let _client = tokio::time::timeout(Duration::from_secs(3), accept(&listener))
        .await
        .unwrap();
    assert_eq!(
        http_call(&ctx, payload.clone()).await["error"],
        "请求已在进行中"
    );
    assert_eq!(
        call(&ctx2, "CancelHTTPRequest", &[json!("slow")]).await,
        false
    );
    assert_eq!(
        call(&ctx, "CancelHTTPRequest", &[json!("slow")]).await,
        true
    );
    assert_eq!(req.await.unwrap()["error"], "请求已取消");
    assert_eq!(http_call(&ctx, payload).await["error"], "请求超时");
}

#[tokio::test]
async fn invalid_parameters_and_bad_history_are_safe() {
    let (dir, ctx) = context();
    for payload in [
        json!({"url":"file:///invalid"}),
        json!({"url":"http://127.0.0.1/", "bodyBase64":"[invalid]"}),
        json!({"url":"http://127.0.0.1/", "headers":{"x-test":"x\r\ninvalid"}}),
        json!({"url":"http://127.0.0.1/", "proxyMode":"custom"}),
    ] {
        assert!(http_call(&ctx, payload).await["error"].is_string());
    }
    let history = dir.path().join("request_history.json");
    std::fs::write(&history, "bad data").unwrap();
    assert!(dispatch("ListRequestHistory", &[], &ctx).await.is_err());
    let result = http_call(&ctx, json!({"url":"bad"})).await;
    assert!(result["historyError"].is_string());
    assert_eq!(std::fs::read_to_string(history).unwrap(), "bad data");
}

#[tokio::test]
async fn h2c_hex_echo_and_grpc_status_trailers() {
    let (_dir, ctx) = context();
    let (url, listener) = endpoint().await;
    let task = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut connection = h2::server::handshake(socket).await.unwrap();
        let (req, mut handle) = connection.accept().await.unwrap().unwrap();
        assert_eq!(req.uri().path(), "/demo.S/Echo");
        assert_eq!(req.headers()["content-type"], "application/grpc+proto");
        let mut request = req.into_body();
        let mut bytes = vec![];
        while let Some(data) = request.data().await {
            bytes.extend_from_slice(&data.unwrap());
        }
        assert_eq!(bytes, [0, 0, 0, 0, 3, 8, 150, 1]);
        let response = http::Response::builder()
            .header("content-type", "application/grpc")
            .body(())
            .unwrap();
        let mut send = handle.send_response(response, false).unwrap();
        for part in bytes.chunks(3) {
            send.send_data(Bytes::copy_from_slice(part), false).unwrap();
        }
        let mut trailers = http::HeaderMap::new();
        trailers.insert("grpc-status", "0".parse().unwrap());
        send.send_trailers(trailers).unwrap();
        connection.graceful_shutdown();
        let _ = connection.accept().await;
    });
    let result = call(
        &ctx,
        "SendGRPCRequest",
        &[json!({
            "target":url, "method":"demo.S/Echo", "message":"08 96 01", "messageKind":"hex",
        })],
    )
    .await;
    assert_eq!(result["grpcStatus"], 0, "{result}");
    assert_eq!(result["sentCount"], 1);
    assert_eq!(result["sentBytes"], 3);
    assert_eq!(result["receivedCount"], 1);
    assert_eq!(result["receivedBytes"], 3);
    assert_eq!(result["protocol"], "HTTP/2.0");
    assert_eq!(result["statusName"], "OK");
    assert_eq!(result["messages"][0]["hex"], "089601");
    assert!(
        result["messages"][0]["text"]
            .as_str()
            .unwrap()
            .contains("150")
    );
    task.await.unwrap();
}

#[tokio::test]
async fn grpc_json_client_and_server_streams_with_compressed_frames() {
    let (dir, ctx) = context();
    std::fs::write(dir.path().join("proto_schemas.json"),json!([{
        "name":"demo.proto","kind":"proto","content":
            "syntax = \"proto3\"; package demo; message Msg { uint32 n = 1; } service S { rpc Test(stream Msg) returns (stream Msg); }"
    }]).to_string()).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let ctx = ctx.with_emitter(move |e, v| {
        if e == "request-stream" {
            tx.send(v).unwrap()
        }
    });
    let (url, listener) = endpoint().await;
    let task = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut conn = h2::server::handshake(socket).await.unwrap();
        let (req, mut respond) = conn.accept().await.unwrap().unwrap();
        assert_eq!(req.uri().path(), "/demo.S/Test");
        let mut request = req.into_body();
        let mut raw = vec![];
        while let Some(chunk) = request.data().await {
            raw.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(raw, [0, 0, 0, 0, 2, 8, 1, 0, 0, 0, 0, 2, 8, 2]);
        let response = http::Response::builder()
            .header("content-type", "application/grpc")
            .header("grpc-encoding", "gzip")
            .body(())
            .unwrap();
        let mut response = respond.send_response(response, false).unwrap();
        for n in [10, 11] {
            let gz = gzip(&[8, n]);
            let mut frame = vec![1];
            frame.extend_from_slice(&(gz.len() as u32).to_be_bytes());
            frame.extend_from_slice(&gz);
            response.send_data(Bytes::from(frame), false).unwrap();
        }
        let mut trailers = http::HeaderMap::new();
        trailers.insert("grpc-status", "12".parse().unwrap());
        trailers.insert("grpc-message", "no%20method".parse().unwrap());
        response.send_trailers(trailers).unwrap();
        conn.graceful_shutdown();
        let _ = conn.accept().await;
    });
    let result=call(&ctx,"SendGRPCRequest",&[json!({
        "target":url, "method":"/demo.S/Test", "message":r#"[{"n":1},{"n":2}]"#, "messageKind":"json","requestId":"bidi"
    })]).await;
    assert_eq!(result["grpcStatus"], 12, "{result}");
    assert_eq!(result["grpcMessage"], "no method");
    assert_eq!(result["statusName"], "UNIMPLEMENTED");
    let open = rx.try_recv().unwrap();
    assert_eq!(open["type"], "grpc-open");
    assert_eq!(open["sentCount"], 2);
    assert_eq!(open["sentBytes"], 4);
    assert_eq!(result["receivedBytes"], 4);
    assert_eq!(result["receivedCount"], 2);
    let mut count = 0;
    while let Ok(event) = rx.try_recv() {
        assert_eq!(event["bytes"], 2);
        assert_eq!(event["type"], "message");
        assert_eq!(event["requestId"], "bidi");
        let msg: Value = serde_json::from_str(event["data"].as_str().unwrap()).unwrap();
        assert_eq!(msg["n"], 10 + count);
        assert_eq!(result["messages"][count]["text"], event["data"]);
        count += 1;
    }
    assert_eq!(count, 2);
    task.await.unwrap();
}

#[tokio::test]
async fn grpc_json_requires_a_schema() {
    let (_dir, ctx) = context();
    let result = call(
        &ctx,
        "SendGRPCRequest",
        &[json!({
            "target":"http://127.0.0.1:1","method":"demo.S/Echo","message":"{}","messageKind":"json"
        })],
    )
    .await;
    assert_eq!(result["grpcStatus"], -1);
    assert!(result["error"].as_str().unwrap().contains(".proto"));
}

#[tokio::test]
async fn explicit_http_proxy_receives_an_absolute_uri_and_get_body() {
    let (_dir, ctx) = context();
    let (url, listener) = endpoint().await;
    let task = tokio::spawn(async move {
        let (socket, headers, bytes) = accept(&listener).await;
        assert!(
            headers.starts_with("GET http://127.0.0.1:1/sample HTTP/1.1"),
            "{headers}"
        );
        assert_eq!(bytes, b"body");
        reply(socket, "", b"ok").await;
    });
    let result = http_call(
        &ctx,
        json!({
            "url":"http://127.0.0.1:1/sample","proxyMode":"custom","proxyUrl":url,"body":"body"
        }),
    )
    .await;
    assert_eq!(result["body"], "ok", "{result}");
    task.await.unwrap();
}

#[tokio::test]
async fn history_preserves_concurrent_updates_and_keeps_latest_entries() {
    let (dir, ctx) = context();
    let previous: Vec<_> = (0..200).map(|id| json!({"id":id.to_string()})).collect();
    std::fs::write(
        dir.path().join("request_history.json"),
        json!(previous).to_string(),
    )
    .unwrap();
    let mut jobs = vec![];
    for n in 0..8 {
        let request = ctx.clone();
        jobs.push(tokio::spawn(async move {
            http_call(
                &request,
                json!({"url":format!("http://127.0.0.1:1/{n}"),"bodyBase64":"[invalid]"}),
            )
            .await
        }));
    }
    for job in jobs {
        assert_eq!(job.await.unwrap()["error"], "Body Base64 解码失败");
    }
    let updated = call(&ctx, "ListRequestHistory", &[]).await;
    let values = updated.as_array().unwrap();
    assert_eq!(values.len(), 200);
    assert_eq!(values[199]["id"], "191");
    for n in 0..8 {
        assert!(
            values
                .iter()
                .any(|v| v["url"] == format!("http://127.0.0.1:1/{n}"))
        );
    }
}

#[tokio::test]
async fn cancelling_grpc_stream_keeps_received_messages() {
    let (dir, ctx) = context();
    std::fs::write(dir.path().join("proto_schemas.json"),json!([{
        "name":"watch.proto","kind":"proto","content":
            r#"syntax = "proto3"; package demo; message Msg { uint32 n = 1; } service S { rpc Watch(Msg) returns (stream Msg); }"#
    }]).to_string()).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let ctx = ctx.with_emitter(move |event, payload| {
        if event == "request-stream" {
            tx.send(payload).unwrap()
        }
    });
    let (url, listener) = endpoint().await;
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut conn = h2::server::handshake(socket).await.unwrap();
        let (_, mut respond) = conn.accept().await.unwrap().unwrap();
        let response = http::Response::builder()
            .header("content-type", "application/grpc")
            .body(())
            .unwrap();
        let mut stream = respond.send_response(response, false).unwrap();
        stream
            .send_data(Bytes::from_static(&[0, 0, 0, 0, 2, 8, 9]), false)
            .unwrap();
        let _ = conn.accept().await;
    });
    let owner = ctx.clone();
    let req = tokio::spawn(async move {
        call(
            &owner,
            "SendGRPCRequest",
            &[json!({
                "target":url,"method":"/demo.S/Watch","message":"{}","requestId":"watch"
            })],
        )
        .await
    });
    let open = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(open["type"], "grpc-open");
    let event = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event["requestId"], "watch");
    assert_eq!(
        call(&ctx, "CancelHTTPRequest", &[json!("watch")]).await,
        true
    );
    let result = req.await.unwrap();
    assert_eq!(result["messages"][0]["hex"], "0809");
    assert_eq!(result["statusName"], "CANCELLED");
    server.abort();
}

#[tokio::test]
async fn direct_timing_phases_do_not_double_count_dns_and_connection() {
    let (_dir, ctx) = context();
    // Start the body delay only after the client has observed the headers.
    // With an unsynchronised delay both writes may land in one socket read.
    let (opened, mut ready) = mpsc::unbounded_channel();
    let ctx = ctx.with_emitter(move |name, event| {
        if name == "request-stream" && event["type"] == "open" {
            opened.send(()).unwrap();
        }
    });
    let (url, listener) = endpoint().await;
    let url = url.replace("127.0.0.1", "localhost");
    let task = tokio::spawn(async move {
        let (mut stream, _, _) = accept(&listener).await;
        tokio::time::sleep(Duration::from_millis(24)).await;
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        ready.recv().await.unwrap();
        tokio::time::sleep(Duration::from_millis(24)).await;
        stream.write_all(b"data: ok\n\n").await.unwrap();
    });
    let result = http_call(&ctx, json!({"url":url})).await;
    assert_eq!(result["statusCode"], 200, "{result}");
    assert_eq!(result["receivedCount"], 1, "{result}");
    let t = &result["timings"];
    assert_eq!(t["reused"], false, "{t}");
    assert!(t["dns"].as_f64().unwrap() > 0.0);
    assert!(t["connect"].as_f64().unwrap() > 0.0);
    assert!(t["ttfb"].as_f64().unwrap() >= 10.0);
    assert!(t["download"].as_f64().unwrap() >= 10.0);
    let list = call(&ctx, "ListRequestHistory", &[]).await;
    let phases = &list[0]["phases"];
    for (phase, name) in [
        ("blocked", "prepare"),
        ("dns", "dns"),
        ("connect", "connect"),
        ("wait", "ttfb"),
        ("receive", "download"),
    ] {
        assert_eq!(phases[phase], t[name], "{phase}");
    }
    let sum: f64 = phases
        .as_object()
        .unwrap()
        .values()
        .map(|v| v.as_f64().unwrap())
        .sum();
    assert!((sum - t["total"].as_f64().unwrap()).abs() < 0.01, "{t}");
    task.await.unwrap();
}

#[tokio::test]
async fn redirect_tracks_reused_connection_and_retains_prior_hops_on_error() {
    let (_dir, ctx) = context();
    let (url, listener) = endpoint().await;
    let task = tokio::spawn(async move {
        let (mut stream, _, _) = accept(&listener).await;
        stream
            .write_all(b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\nLocation: /ok\r\n\r\n")
            .await
            .unwrap();
        let mut next = BufReader::new(stream);
        let mut line = String::new();
        next.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("GET /ok "));
        while !line.ends_with("\r\n\r\n") {
            assert!(next.read_line(&mut line).await.unwrap() > 0);
        }
        reply(next.into_inner(), "", b"done").await;
        let (mut stream, _, _) = accept(&listener).await;
        stream.write_all(b"HTTP/1.1 301 Moved\r\nContent-Length: 0\r\nLocation: /failure\r\nConnection: close\r\n\r\n").await.unwrap();
        let (broken, _, _) = accept(&listener).await;
        drop(broken);
    });
    let result = http_call(&ctx, json!({"url":url,"timeout":5})).await;
    assert_eq!(result["body"], "done", "{result}");
    assert_eq!(result["timings"]["reused"], true, "{result}");
    assert_eq!(result["redirects"][0]["reused"], false);
    assert!(result["redirects"][0]["durationMs"].is_number());
    let failed = http_call(&ctx, json!({"url":url,"timeout":5})).await;
    assert!(failed["error"].is_string(), "{failed}");
    assert_eq!(failed["redirects"][0]["statusCode"], 301);
    assert_eq!(failed["finalUrl"], format!("{url}/failure"));
    task.await.unwrap();
}
