//! Real loopback client and disposable application data only.
use mercury_capture::{CaptureService, types::CaptureRequest};
use mercury_core::Context;
use mercury_mcp::{METHODS, Service};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::{Value, json};
use std::{
    fs,
    net::{Ipv4Addr, TcpListener},
    sync::{Arc, Mutex},
    time::Duration,
};

const ACCEPT: &str = "application/json, text/event-stream";
const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"local-test","version":"1.0"}}}"#;

struct Fixture {
    _dir: tempfile::TempDir,
    ctx: Context,
    service: Service,
    client: Client,
    port: u16,
    events: Arc<Mutex<Vec<(String, Value)>>>,
}

fn available() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

impl Fixture {
    fn client() -> Client {
        Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap()
    }

    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let sink = events.clone();
        let ctx = Context::new(dir.path().to_owned()).with_emitter(move |name, data| {
            sink.lock().unwrap().push((name.to_owned(), data));
        });
        let service = Service::new(ctx.clone());
        let client = Self::client();
        let port = available();
        let original = service.dispatch("GetMcpStatus", &[]).await.unwrap();
        assert_eq!(original["enabled"], false);
        assert_eq!(original["running"], false);
        assert_eq!(original["port"], 47821);
        assert_eq!(original["token"].as_str().unwrap().len(), 64);
        service
            .dispatch("SetMcpPort", &[json!(port)])
            .await
            .unwrap();
        Self {
            _dir: dir,
            ctx,
            service,
            client,
            port,
            events,
        }
    }

    async fn status(&self) -> Value {
        self.service.dispatch("GetMcpStatus", &[]).await.unwrap()
    }

    async fn with_capture() -> (Self, CaptureService) {
        let mut fixture = Self::new().await;
        let capture = CaptureService::isolated(fixture.ctx.clone());
        fixture.service = Service::with_capture(fixture.ctx.clone(), capture.clone());
        fixture.start().await;
        (fixture, capture)
    }

    async fn wait_for_calls(&self, count: u64) {
        tokio::time::timeout(Duration::from_secs(3), async {
            while self.status().await["calls"].as_u64().unwrap() < count {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    async fn changes(&self, args: Value) -> Value {
        let text = self.call("sniff_wait_changes", args).await.unwrap();
        serde_json::from_str(&text).unwrap()
    }

    async fn start(&self) {
        let status = self
            .service
            .dispatch("SetMcpEnabled", &[json!(true)])
            .await
            .unwrap();
        assert_eq!(status["url"], format!("http://127.0.0.1:{}/mcp", self.port));
        assert_eq!(status["running"], true);
    }

    async fn stop(&self) {
        let status = self
            .service
            .dispatch("SetMcpEnabled", &[json!(false)])
            .await
            .unwrap();
        assert_eq!(status["running"], false);
    }

    async fn request(&self) -> RequestBuilder {
        let status = self.status().await;
        self.client
            .post(status["url"].as_str().unwrap())
            .header("Accept", ACCEPT)
            .header("MCP-Protocol-Version", "2025-06-18")
            .bearer_auth(status["token"].as_str().unwrap())
    }

    async fn rpc(&self, method: &str, params: Value) -> Value {
        let req = json!({"jsonrpc":"2.0","id":7,"method":method,"params":params});
        let response = self.request().await.json(&req).send().await.unwrap();
        assert_eq!(response.status(), 200, "{method}");
        let doc: Value = response.json().await.unwrap();
        assert_eq!(doc["jsonrpc"], "2.0");
        assert_eq!(doc["id"], 7);
        doc
    }

    async fn call(&self, name: &str, args: Value) -> Result<String, String> {
        let doc = self
            .rpc("tools/call", json!({"name":name,"arguments":args}))
            .await;
        if let Some(e) = doc["error"].as_object() {
            return Err(e["message"].as_str().unwrap().to_owned());
        }
        let result = &doc["result"];
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        if result["isError"] == true {
            Err(text)
        } else {
            Ok(text)
        }
    }
}

#[tokio::test]
async fn sniff_wait_changes_reports_only_counts_in_the_bound_store() {
    let (f, capture) = Fixture::with_capture().await;
    let store = &capture.proxy.store;
    let other = tempfile::tempdir().unwrap();
    let other_capture = CaptureService::isolated(Context::new(other.path().into()));
    other_capture
        .proxy
        .store
        .upsert(CaptureRequest {
            id: "separate".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        f.changes(json!({"timeoutMs": 0})).await,
        json!({"status": "timeout", "revision": 0, "changeCount": 0})
    );
    for bad in [
        json!({"afterRevision": -1}),
        json!({"timeoutMs": 30001}),
        json!({"timeoutMs": "0"}),
        json!({"taskId": "separate"}),
        json!({"sessionId": "private"}),
    ] {
        assert!(f.call("sniff_wait_changes", bad).await.is_err());
    }
    let sample = CaptureRequest {
        id: "private".into(),
        url: "https://local.invalid/?secret=sample".into(),
        headers: [("Authorization".into(), "sample".into())].into(),
        req_body_raw: b"sensitive".to_vec(),
        ..Default::default()
    };
    store.upsert(sample.clone()).unwrap();
    assert_eq!(
        f.changes(json!({})).await,
        json!({"status": "changed", "revision": 1, "changeCount": 1})
    );
    f.service
        .dispatch("SetMcpShowSecrets", &[json!(true)])
        .await
        .unwrap();
    store.upsert(sample).unwrap();
    assert_eq!(
        f.changes(json!({"afterRevision": 1})).await,
        json!({"status": "changed", "revision": 2, "changeCount": 1})
    );
    assert!(store.delete("private"));
    assert_eq!(
        f.changes(json!({"afterRevision": 1, "timeoutMs": 0})).await,
        json!({"status": "changed", "revision": 3, "changeCount": 2})
    );
    store.clear().unwrap();
    for cursor in [0, 3, u64::MAX] {
        assert_eq!(
            f.changes(json!({"afterRevision": cursor})).await,
            json!({"status": "reset", "revision": 4, "changeCount": 0})
        );
    }
    let start = tokio::time::Instant::now();
    assert_eq!(
        f.changes(json!({"afterRevision": 4, "timeoutMs": 40}))
            .await,
        json!({"status": "timeout", "revision": 4, "changeCount": 0})
    );
    assert!(start.elapsed() >= Duration::from_millis(30));
    assert!(!capture.proxy.is_running());
    assert_eq!(f.status().await["allowSend"], false);
    f.stop().await;
}

#[tokio::test]
async fn sniff_wait_changes_wakes_all_waiters_and_leaves_room_for_other_tools() {
    let (f, capture) = Fixture::with_capture().await;
    // Single-thread runtime: a blocking wait would also prevent this writer and
    // the other authenticated requests from making progress.
    let (a, b, ()) = tokio::join!(
        f.changes(json!({})),
        f.changes(json!({"timeoutMs": 30000})),
        async {
            f.wait_for_calls(2).await;
            assert!(
                f.call("sniff_wait_changes", json!({"timeoutMs": 0}))
                    .await
                    .unwrap_err()
                    .contains("繁忙")
            );
            assert!(f.call("codec_ops", json!({})).await.is_ok());
            capture
                .proxy
                .store
                .upsert(CaptureRequest {
                    id: "new".into(),
                    ..Default::default()
                })
                .unwrap();
        }
    );
    assert_eq!(
        a,
        json!({"status": "changed", "revision": 1, "changeCount": 1})
    );
    assert_eq!(a, b);
    let (reply, ()) = tokio::join!(f.changes(json!({"afterRevision": 1})), async {
        f.wait_for_calls(5).await;
        capture.proxy.store.clear().unwrap();
    });
    assert_eq!(
        reply,
        json!({"status": "reset", "revision": 2, "changeCount": 0})
    );
    f.stop().await;
}

#[tokio::test]
async fn sniff_wait_changes_releases_slots_on_disconnect_rotation_and_stop() {
    let (mut f, _capture) = Fixture::with_capture().await;
    let wait = || f.call("sniff_wait_changes", json!({"timeoutMs": 30000}));
    let (revoked, ()) = tokio::join!(wait(), async {
        tokio::select! {
            reply = wait() => panic!("unexpected response: {reply:?}"),
            _ = f.wait_for_calls(2) => {}
        }
        // Dropping the second HTTP request must free its slot before expiry.
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match f.call("sniff_wait_changes", json!({"timeoutMs": 0})).await {
                    Ok(reply) => {
                        assert!(reply.contains("timeout"));
                        break;
                    }
                    Err(err) => assert!(err.contains("繁忙")),
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        f.service.dispatch("ResetMcpToken", &[]).await.unwrap();
    });
    assert!(revoked.unwrap_err().contains("取消"));
    let calls = f.status().await["calls"].as_u64().unwrap();
    let request = f.request().await.json(&json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "sniff_wait_changes", "arguments": {"timeoutMs": 30000}}
    }));
    tokio::time::timeout(Duration::from_secs(3), async {
        let (_, ()) = tokio::join!(request.send(), async {
            f.wait_for_calls(calls + 1).await;
            f.stop().await;
        });
    })
    .await
    .unwrap();
    // A pooled connection from the stopped listener can still be closing.
    f.client = Fixture::client();
    f.start().await;
    assert_eq!(
        f.changes(json!({"timeoutMs": 0})).await["status"],
        "timeout"
    );
    f.stop().await;
}

#[tokio::test]
async fn handshake_tool_catalog_and_notifications() {
    let fixture = Fixture::new().await;
    fixture.start().await;
    let init = fixture
        .request()
        .await
        .header("content-type", "application/json")
        .body(INIT)
        .send()
        .await
        .unwrap();
    assert_eq!(init.status(), StatusCode::OK);
    assert!(
        init.headers()["content-type"]
            .to_str()
            .unwrap()
            .contains("application/json")
    );
    let init: Value = init.json().await.unwrap();
    assert_eq!(init["result"]["serverInfo"]["name"], "mercury");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    let ready = fixture
        .request()
        .await
        .json(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .send()
        .await
        .unwrap();
    assert_eq!(ready.status(), StatusCode::ACCEPTED);
    assert_eq!(fixture.rpc("ping", json!({})).await["result"], json!({}));
    let doc = fixture.rpc("tools/list", json!({})).await;
    let tools = doc["result"]["tools"].as_array().unwrap();
    let mut names = Vec::new();
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        names.push(name);
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        assert_eq!(tool["annotations"]["openWorldHint"], name == "http_send");
        if name == "sniff_wait_changes" {
            assert_eq!(tool["annotations"]["readOnlyHint"], true);
            assert_eq!(tool["annotations"]["destructiveHint"], false);
            let properties = tool["inputSchema"]["properties"].as_object().unwrap();
            assert_eq!(properties.len(), 2);
            assert_eq!(properties["afterRevision"]["default"], 0);
            assert_eq!(properties["timeoutMs"]["default"], 10000);
            assert_eq!(properties["timeoutMs"]["maximum"].as_f64(), Some(30000.0));
        }
        if name == "run_analysis" {
            let schema = &tool["inputSchema"];
            assert!(schema["properties"]["steps"].is_object());
            assert!(schema["properties"]["scheme"].is_object());
            assert!(schema["properties"]["data"].is_object());
            assert!(schema["properties"]["sessionId"].is_object());
            assert!(schema["properties"]["part"].is_object());
        }
    }
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "analysis_list_schemes",
            "codec",
            "codec_ops",
            "decompress",
            "diff_compare",
            "http_send",
            "nic_connections",
            "nic_dissect_results",
            "nic_packets",
            "nic_read_packet",
            "nic_status",
            "note_create",
            "note_get",
            "note_list",
            "note_log",
            "note_update",
            "run_analysis",
            "sniff_get",
            "sniff_list",
            "sniff_read_body",
            "sniff_search",
            "sniff_status",
            "sniff_wait_changes",
            "symmetric_crypto",
            "todo_add",
            "todo_update",
            "unpb"
        ]
    );
    assert_eq!(fixture.status().await["calls"], 0);
    assert_eq!(
        fixture
            .call("sniff_wait_changes", json!({}))
            .await
            .unwrap_err(),
        "抓包模块未初始化"
    );
    fixture.stop().await;
}

#[tokio::test]
async fn auth_origin_host_port_size_and_rotation_are_enforced() {
    let f = Fixture::new().await;
    f.start().await;
    let s = f.status().await;
    let url = s["url"].as_str().unwrap();
    let response = f.client.post(url).body(INIT).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.headers().contains_key("WWW-Authenticate"));
    for (header, value) in [
        ("Origin", "https://example.invalid"),
        ("Origin", "null"),
        ("Host", "example.invalid"),
        ("Host", "127.0.0.1:1"),
    ] {
        let response = f
            .request()
            .await
            .header(header, value)
            .body(INIT)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let too_big = f
        .request()
        .await
        .body("a".repeat((1 << 20) + 1))
        .send()
        .await
        .unwrap();
    assert_eq!(too_big.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let old = f.request().await;
    let new = f.service.dispatch("ResetMcpToken", &[]).await.unwrap();
    assert!(s["token"] != new["token"]);
    assert_eq!(new["running"], true);
    assert_eq!(
        old.body(INIT).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert!(f.call("note_list", json!({})).await.is_ok());
    assert_eq!(f.status().await["calls"], 1);
    assert!(f.status().await["lastCallAt"].as_u64().unwrap() > 0);
    assert!(f.events.lock().unwrap().iter().all(|(_, v)| v.is_null()));
    f.stop().await;
    assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, f.port)).is_ok());
    let status = Service::new(f.ctx.clone())
        .dispatch("GetMcpStatus", &[])
        .await
        .unwrap();
    assert!(status["token"] == new["token"]);
    assert_eq!(status["port"], f.port);
    assert_eq!(status["enabled"], false);
    assert_eq!(status["running"], false);
    assert_eq!(status["calls"], 0);
}

#[tokio::test]
async fn busy_ports_do_not_break_active_connections_or_persist_bad_configuration() {
    let f = Fixture::new().await;
    let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let busy = occupied.local_addr().unwrap().port();
    f.start().await;
    for port in [
        json!(12),
        json!(-1),
        json!(65536),
        json!("1024"),
        json!(busy),
    ] {
        assert!(f.service.dispatch("SetMcpPort", &[port]).await.is_err());
        let status = f.status().await;
        assert_eq!(status["running"], true);
        assert_eq!(status["port"], f.port);
        assert!(!status["error"].as_str().unwrap().is_empty());
        assert!(f.call("note_list", json!({})).await.is_ok());
    }
    let new = available();
    let moved = f
        .service
        .dispatch("SetMcpPort", &[json!(new)])
        .await
        .unwrap();
    assert_eq!(moved["running"], true);
    assert_eq!(moved["port"], new);
    assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, f.port)).is_ok());
    assert!(f.call("note_list", json!({})).await.is_ok());
    f.stop().await;
    assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, new)).is_ok());
    assert_eq!(
        Service::new(f.ctx.clone())
            .dispatch("GetMcpStatus", &[])
            .await
            .unwrap()["port"],
        new
    );
}

#[tokio::test]
async fn defaults_are_off_even_for_previously_enabled_settings_and_corrupted_tokens() {
    assert_eq!(
        METHODS,
        [
            "GetMcpStatus",
            "SetMcpEnabled",
            "SetMcpPort",
            "ResetMcpToken",
            "SetMcpShowSecrets",
            "SetMcpAllowSend"
        ]
    );
    let f = Fixture::new().await;
    let path = f.ctx.data_dir.join("mcp.json");
    fs::write(
        &path,
        json!({"enabled":true,"port":f.port,"token":"a".repeat(48)}).to_string(),
    )
    .unwrap();
    let service = Service::new(f.ctx.clone());
    assert_eq!(
        service.dispatch("GetMcpStatus", &[]).await.unwrap()["enabled"],
        false
    );
    fs::write(&path, r#"{"token":"\n","port":1025}"#).unwrap();
    let broken = Service::new(f.ctx.clone());
    assert!(
        broken
            .dispatch("SetMcpEnabled", &[json!(true)])
            .await
            .is_err()
    );
    assert_eq!(
        broken.dispatch("GetMcpStatus", &[]).await.unwrap()["token"],
        ""
    );
    let reset = broken.dispatch("ResetMcpToken", &[]).await.unwrap();
    assert_eq!(reset["token"].as_str().unwrap().len(), 64);
    assert_eq!(reset["running"], false);
}

#[tokio::test]
async fn saved_scheme_list_is_metadata_only_and_runs_use_only_inline_input() {
    let f = Fixture::new().await;
    f.start().await;
    assert_eq!(
        f.call("analysis_list_schemes", json!({})).await.unwrap(),
        "[]"
    );
    let doc = json!({"version":1,"schemes":[
        {"id":"demo","name":"Decode", "inputKind":"text",
         "steps":[{"op":"base64_decode","params":{"alphabet":"url"}},{"op":"hex_encode","params":null}],
         "notes":"do not return this note","updatedAt":124,
         "baseline":{"kind":"text","text":"private","size":7,"signature":"private-signature"}},
        {"id":"a","name":"双份","inputKind":"hex","steps":[{"op":"hex_encode"}]},
        {"id":"b","name":"双份","inputKind":"hex","steps":[{"op":"reverse"}]},
        {"id":"c","name":"demo","inputKind":"hex","steps":[{"op":"utf8_decode"}]},
        {"id":"pb","name":"字段解析","inputKind":"hex",
         "steps":[{"op":"protobuf","params":{"message":"sample.Ping"}}]},
    ]});
    mercury_store::dispatch("SaveAnalysisSchemes", &[json!(doc.to_string())], &f.ctx).unwrap();
    fs::write(f.ctx.data_dir.join("proto_schemas.json"),json!([{
        "name":"sample.proto","kind":"proto","content":"syntax = \"proto3\"; package sample; message Ping { uint32 id = 1; }"
    }]).to_string()).unwrap();
    let list: Value =
        serde_json::from_str(&f.call("analysis_list_schemes", json!({})).await.unwrap()).unwrap();
    assert_eq!(
        list,
        json!([
            {"id":"demo","name":"Decode","inputKind":"text","steps":["base64_decode","hex_encode"]},
            {"id":"a","name":"双份","inputKind":"hex","steps":["hex_encode"]},
            {"id":"b","name":"双份","inputKind":"hex","steps":["reverse"]},
            {"id":"c","name":"demo","inputKind":"hex","steps":["utf8_decode"]},
            {"id":"pb","name":"字段解析","inputKind":"hex","steps":["protobuf"]},
        ])
    );
    for reference in ["demo", "dEcOdE"] {
        let result = f
            .call(
                "run_analysis",
                json!({"scheme":reference,"data":"-_8=","encoding":"text"}),
            )
            .await
            .unwrap();
        assert!(
            result.ends_with("fbff") && !result.contains("private"),
            "{result}"
        );
    }
    let decoded = f
        .call("run_analysis", json!({"scheme":"pb","data":"089601"}))
        .await
        .unwrap();
    assert!(
        decoded.contains("\"id\"") && decoded.contains("150") && !decoded.contains("sample.Ping")
    );
    let error = f
        .call("run_analysis", json!({"scheme":"双份","data":"6162"}))
        .await
        .unwrap_err();
    assert!(error.contains("id"));
    assert!(
        f.call("run_analysis", json!({"scheme":"b","data":"6162"}))
            .await
            .unwrap()
            .ends_with("ba")
    );
    for args in [
        json!({"scheme":"a"}),
        json!({"scheme":"a","data":"","encoding":"text"}),
        json!({"data":"00"}),
        json!({"data":"00","scheme":" "}),
        json!({"data":"00","scheme":"missing"}),
        json!({"data":"00","scheme":null,"steps":[{"op":"reverse"}]}),
        json!({"data":"00","scheme":"a","steps":null}),
        json!({"data":"00","scheme":"a","steps":[]}),
        json!({"data":"00","scheme":"a","steps":[{"op":"reverse"}]}),
        json!({"data":"089601","steps":[{"op":"protobuf","saved_message":"sample.Ping"}]}),
        json!({"data":"00","scheme":"a","sessionId":"1"}),
        json!({"data":"00","scheme":"a","params":{"path":"other"}}),
    ] {
        assert!(f.call("run_analysis", args).await.is_err());
    }
    assert_eq!(
        mercury_store::dispatch("LoadAnalysisSchemes", &[], &f.ctx).unwrap(),
        doc.to_string()
    );
    f.stop().await;
}

#[tokio::test]
async fn a_large_scheme_catalogue_returns_complete_json_pages_within_the_response_limit() {
    let f = Fixture::new().await;
    f.start().await;
    let schemes = (0..100)
        .map(|i| {
            json!({
                "id":format!("s{i}"),"name":"长".repeat(200),"inputKind":"text",
                "steps":[{"op":"reverse"}]
            })
        })
        .collect::<Vec<_>>();
    let doc = json!({"version":1,"schemes":schemes});
    mercury_store::dispatch("SaveAnalysisSchemes", &[json!(doc.to_string())], &f.ctx).unwrap();
    let mut count = 0;
    let mut pages = 0;
    loop {
        let args = if count == 0 {
            json!({})
        } else {
            json!({"offset":count})
        };
        let raw = f.call("analysis_list_schemes", args).await.unwrap();
        assert!(raw.len() <= 60_000);
        let rows: Vec<Value> = serde_json::from_str(&raw).unwrap();
        if rows.is_empty() {
            break;
        }
        pages += 1;
        for row in rows {
            assert_eq!(row["id"], format!("s{count}"));
            count += 1;
        }
        assert!(count <= 100);
    }
    assert_eq!(count, 100);
    assert!(pages > 1);
    assert!(
        f.call("analysis_list_schemes", json!({"path":"other"}))
            .await
            .is_err()
    );
    f.stop().await;
}

#[tokio::test]
async fn unsafe_saved_steps_are_rejected_before_running_and_errors_do_not_echo_storage() {
    let f = Fixture::new().await;
    f.start().await;
    let unsafe_steps = [
        json!({"op":"extension","params":{"extension":"private-marker","action":"noop"}}),
        json!({"op":"json_get","params":{"path":"private-marker"}}),
        json!({"op":"slice","params":{"offset":"private-marker"}}),
        json!({"op":"protobuf","params":{"message":"../private-marker"}}),
        json!({"op":"protobuf","params":{"message":"not_imported.Sample"}}),
        json!({"op":"hmac"}),
        json!({"op":"symmetric_decrypt"}),
    ];
    let schemes = unsafe_steps.iter().enumerate().map(|(i,step)| json!({
        "id":format!("s{i}"),"name":"受限","inputKind":"hex","steps":[{"op":"decompress"},step]
    })).collect::<Vec<_>>();
    let doc = json!({"version":1,"schemes":schemes});
    mercury_store::dispatch("SaveAnalysisSchemes", &[json!(doc.to_string())], &f.ctx).unwrap();
    let list = f.call("analysis_list_schemes", json!({})).await.unwrap();
    assert!(!list.contains("private-marker") && !list.contains("params"));
    for i in 0..unsafe_steps.len() {
        // Invalid gzip would fail step one if we executed a partially checked plan.
        let error = f
            .call(
                "run_analysis",
                json!({"scheme":format!("s{i}"),"data":"1f8b"}),
            )
            .await
            .unwrap_err();
        assert!(
            error.contains("不支持")
                && !error.contains("private-marker")
                && !error.contains("Gzip"),
            "{error}"
        );
    }
    let file = f.ctx.data_dir.join("analysis_schemes.json");
    let bad = r#"{"version":1,"schemes":[],"private-marker":"private-content"}"#;
    fs::write(&file, bad).unwrap();
    for (method, args) in [
        ("analysis_list_schemes", json!({})),
        ("run_analysis", json!({"scheme":"s0","data":"00"})),
    ] {
        let error = f.call(method, args).await.unwrap_err();
        assert!(
            !error.contains("private") && !error.contains("analysis_schemes.json"),
            "{error}"
        );
    }
    assert_eq!(fs::read_to_string(file).unwrap(), bad);
    assert!(
        f.call(
            "run_analysis",
            json!({"data":"6162","steps":[{"op":"reverse"}]})
        )
        .await
        .unwrap()
        .ends_with("ba")
    );
    f.stop().await;
}

#[tokio::test]
async fn inline_pipeline_decodes_steps_and_rejects_non_inline_or_unbounded_work() {
    let f = Fixture::new().await;
    f.start().await;
    let gzip = "H4sIAAAAAAAACuOYxijEmpGak5MPAGdextUKAAAA";
    let decoded = f
        .call(
            "decompress",
            json!({"data":gzip,"encoding":"base64","format":"hex"}),
        )
        .await
        .unwrap();
    assert!(
        decoded.contains("Gzip") && decoded.contains("089601120568656c6c6f"),
        "{decoded}"
    );
    let summary = f
        .call(
            "run_analysis",
            json!({"data":gzip,"encoding":"text","steps":[
                {"op":"base64_decode"},{"op":"decompress"},{"op":"protobuf"}
            ]}),
        )
        .await
        .unwrap();
    assert!(
        summary.contains("2. decompress") && summary.contains("150") && summary.contains("hello"),
        "{summary}"
    );
    let text = f
        .call(
            "run_analysis",
            json!({"data":"CJYBEgVoZWxsbw==","encoding":"text","steps":[
                {"op":"base64_decode"},{"op":"protobuf"}
            ]}),
        )
        .await
        .unwrap();
    assert!(text.contains("hello") && text.contains("150"), "{text}");
    let out = f
        .call(
            "run_analysis",
            json!({"data":"fbff","steps":[{"op":"base64_encode","params":{"alphabet":"url"}}]}),
        )
        .await
        .unwrap();
    assert!(out.ends_with("-_8="));
    for args in [
        json!({"data":"00","steps":[]}),
        json!({"data":"00","steps":vec![json!({"op":"reverse"});21]}),
        json!({"data":"00","scheme":"old","steps":[{"op":"reverse"}]}),
        json!({"data":"00","sessionId":"x","steps":[{"op":"reverse"}]}),
        json!({"data":"00","steps":[{"op":"extension"}]}),
        json!({"data":"00","steps":[{"op":"protobuf","params":{"message":"test.Msg"}}]}),
        json!({"data":"00","steps":[{"op":"reverse","params":{"command":"test"}}]}),
        json!({"data":"00","steps":[{"op":"json_get","params":{"path":"../demo"}}]}),
        json!({"data":"ff","steps":[{"op":"utf8_decode"}]}),
        json!({"data":"00","steps":[{"op":"slice","params":{"offset":"1".repeat(66_000)}}]}),
    ] {
        assert!(f.call("run_analysis", args).await.is_err());
    }
    assert!(
        f.call(
            "decompress",
            json!({"data":gzip,"encoding":"base64","path":"other"})
        )
        .await
        .is_err()
    );
    assert!(f.call("decompress", json!({"data":"1f8b"})).await.is_err());
    f.stop().await;
}

#[tokio::test]
async fn compressed_inline_results_use_a_preview_and_protobuf_checks_expanded_size() {
    let f = Fixture::new().await;
    f.start().await;
    let packed = mercury_codec::dispatch(
        "Compress",
        &[Value::String("61".repeat(256 * 1024 + 1))],
        &f.ctx,
    )
    .unwrap();
    let packed = packed.as_str().unwrap();
    let preview = f.call("decompress", json!({"data":packed})).await.unwrap();
    assert!(preview.contains("仅展示前 32768 字节，共 262145 字节"));
    let framed = format!("01{:08x}{packed}", packed.len() / 2);
    let error = f.call("unpb", json!({"data":framed})).await.unwrap_err();
    assert!(error.contains("256 KiB"), "{error}");
    let error = f
        .call(
            "run_analysis",
            json!({"data":packed,"steps":[{"op":"decompress"},{"op":"protobuf"}]}),
        )
        .await
        .unwrap_err();
    assert!(
        error.contains("2. protobuf") && error.contains("256 KiB"),
        "{error}"
    );
    let hex_diff = f
        .call(
            "diff_compare",
            json!({"left":{"data":"ff01"},"right":{"data":"ff02"},"as":"hex"}),
        )
        .await
        .unwrap();
    assert!(hex_diff.contains("-1 ff 01") && hex_diff.contains("+1 ff 02"));
    f.stop().await;
}

#[tokio::test]
async fn codec_accepts_scoped_parameters_and_unpb_only_accepts_a_type_name() {
    let f = Fixture::new().await;
    f.start().await;
    let ops = f.call("codec_ops", json!({})).await.unwrap();
    assert!(ops.contains("offset") && ops.contains("json_get") && !ops.contains("xor"));
    assert_eq!(
        f.call(
            "codec",
            json!({"op":"hex_encode","data":"-_8=","encoding":"Base64Url"})
        )
        .await
        .unwrap(),
        "fbff"
    );
    for malformed in ["QQ===", "QQ=x", "AA+_"] {
        assert!(
            f.call(
                "codec",
                json!({"op":"base64_decode","data":malformed,"encoding":"text"})
            )
            .await
            .is_err()
        );
    }
    for (op, params, input, expected) in [
        ("url_decode", json!({"plus":"keep"}), "a+b", "a+b"),
        ("slice", json!({"offset":"1","length":"2"}), "abcd", "bc"),
        (
            "json_get",
            json!({"path":"a[1]"}),
            r#"{"a":[1,"二"]}"#,
            "二",
        ),
    ] {
        assert!(
            f.call(
                "codec",
                json!({"op":op,"data":input,"encoding":"text","params":params})
            )
            .await
            .unwrap()
            .ends_with(expected)
        );
    }
    assert!(
        f.call(
            "codec",
            json!({"op":"hex_encode","data":"00","params":{"file":"a"}})
        )
        .await
        .is_err()
    );
    fs::write(f.ctx.data_dir.join("proto_schemas.json"),json!([{
        "name":"demo.proto","kind":"proto","content":"syntax = \"proto3\"; package demo; message Ping { uint32 id = 1; }"
    }]).to_string()).unwrap();
    let out = f
        .call(
            "unpb",
            json!({"data":"ff089601","skip":1,"message":"demo.Ping"}),
        )
        .await
        .unwrap();
    assert!(out.contains("\"id\"") && out.contains("150"), "{out}");
    assert!(
        f.call("unpb", json!({"data":"089601","message":"../demo.proto"}))
            .await
            .is_err()
    );
    f.stop().await;
}

#[tokio::test]
async fn only_inline_input_tools_are_allowed_and_output_matches_desktop() {
    let f = Fixture::new().await;
    f.start().await;
    let diff = f.call("diff_compare",json!({"left":{"data":"a\nb\nc","encoding":"text"},"right":{"data":"a\nx\nc","encoding":"text"}})).await.unwrap();
    assert!(diff.contains("-2 b") && diff.contains("+2 x") && !diff.contains("-1 a"));
    let pb = f
        .call(
            "unpb",
            json!({"data":"08 96 01 12 0b 68656c6c6f20776f726c64"}),
        )
        .await
        .unwrap();
    assert!(pb.contains("150") && pb.contains("hello world"));
    let ops = f.call("codec_ops", json!({})).await.unwrap();
    assert!(ops.contains("sha256") && ops.contains("varint_decode"));
    for (op, data, expected) in [
        ("md5", "abc", "900150983cd24fb0d6963f7d28e17f72"),
        (
            "sha256",
            "abc",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        ("base64_encode", "Hello", "SGVsbG8="),
        ("base64_decode", "SGVsbG8=", "Hello"),
        ("hex_encode", "A", "41"),
        ("hex_decode", "0x41:42", "AB"),
        ("url_encode", "a b", "a+b"),
        ("url_decode", "a+b", "a b"),
    ] {
        assert_eq!(
            f.call("codec", json!({"op":op,"data":data,"encoding":"text"}))
                .await
                .unwrap(),
            expected
        );
    }
    for (tool, args) in [
        ("read_file", json!({})),
        ("http_send", json!({})),
        ("run_analysis", json!({})),
        ("note_delete", json!({})),
        ("codec", json!({"op":"read_file","data":"00"})),
        ("unpb", json!({"sessionId":"x","data":"0801"})),
        ("codec", json!({"op":"md5","data":"01","path":"not-a-file"})),
        ("unpb", json!({"data":"01","skip":2})),
    ] {
        assert!(f.call(tool, args).await.is_err(), "{tool}");
    }
    f.stop().await;
}

#[tokio::test]
async fn note_tools_emit_source_merge_fields_and_reject_ambiguous_or_deleting_edits() {
    let f = Fixture::new().await;
    f.start().await;
    let created = f.call("note_create",json!({"title":"测试项目","key":"demo","path":"D:\\Example\\demo","content":"原文","todos":["存储","UI"]})).await.unwrap();
    assert!(created.contains("项目·进行中") && created.contains("待办（完成 0/2"));
    assert!(
        f.call("note_create", json!({"title":"重复","key":"DEMO"}))
            .await
            .is_err()
    );
    let done = f
        .call(
            "todo_update",
            json!({"ref":"d:/example/./temp/../demo//src","match":"存储","done":true}),
        )
        .await
        .unwrap();
    assert!(done.contains("已完成") && done.contains("1/2"));
    f.call(
        "note_log",
        json!({"ref":"DEMO","text":"存储就绪","nextStep":"编写界面","status":"paused"}),
    )
    .await
    .unwrap();
    let note = f.call("note_get", json!({"ref":"测试项目"})).await.unwrap();
    for expected in [
        "下一步: 编写界面",
        "[x] 存储",
        "完成于",
        "[AI] 存储就绪",
        "完成 1/2",
        "原文",
    ] {
        assert!(note.contains(expected), "{expected}");
    }
    let list = f
        .call(
            "note_list",
            json!({"kind":"project","status":"paused","query":"存储就绪"}),
        )
        .await
        .unwrap();
    assert!(list.contains("最近进度") && list.contains("待办 1/2"));
    let note = f
        .call(
            "note_update",
            json!({"ref":"demo","appendContent":"第二段","pinned":true}),
        )
        .await
        .unwrap();
    assert!(note.contains("原文\n第二段") && note.contains("置顶"));
    f.call("todo_add", json!({"ref":"demo","items":["UI 验证"]}))
        .await
        .unwrap();
    for (tool, args) in [
        ("note_update", json!({"ref":"demo","deletedAt":1})),
        ("note_update", json!({"ref":"demo","op":"purgeNote"})),
        ("note_update", json!({"ref":"demo","log":[]})),
        (
            "todo_update",
            json!({"ref":"demo","match":"UI","done":true}),
        ),
        (
            "note_log",
            json!({"ref":"demo","text":"invalid","status":"foo"}),
        ),
    ] {
        assert!(f.call(tool, args).await.is_err(), "{tool}");
    }
    let note = f.call("note_get", json!({"ref":"demo"})).await.unwrap();
    assert!(note.contains("完成 1/3"));
    let events: Vec<_> = f
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|(name, _)| name == "notes:changed")
        .map(|(_, v)| v.clone())
        .collect();
    assert_eq!(events.len(), 5);
    for (i, event) in events.iter().enumerate() {
        assert_eq!(event, &json!({"source":"mcp","revision":i+1}));
    }
    f.stop().await;
}

#[tokio::test]
async fn updates_and_concurrent_appends_keep_the_project_resolvable() {
    let f = Fixture::new().await;
    f.start().await;
    f.call(
        "note_create",
        json!({"title":"工作记录","key":"old","content":"开头"}),
    )
    .await
    .unwrap();
    f.call("note_update", json!({"ref":"old","key":"  New  "}))
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        f.call("note_update", json!({"ref":"new","appendContent":"更新一"})),
        f.call("note_update", json!({"ref":"NEW","appendContent":"更新二"}))
    );
    a.unwrap();
    b.unwrap();
    let text = f.call("note_get", json!({"ref":"new"})).await.unwrap();
    for part in ["开头", "更新一", "更新二"] {
        assert!(text.contains(part));
    }
    assert!(
        f.call("note_create", json!({"title":"重复","key":"new"}))
            .await
            .is_err()
    );
    f.stop().await;
}

#[tokio::test]
async fn failed_start_keeps_service_off_and_stopping_releases_the_port() {
    let f = Fixture::new().await;
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, f.port)).unwrap();
    assert!(
        f.service
            .dispatch("SetMcpEnabled", &[json!(true)])
            .await
            .is_err()
    );
    let status = f.status().await;
    assert_eq!(status["enabled"], false);
    assert_eq!(status["running"], false);
    assert!(!status["error"].as_str().unwrap().is_empty());
    drop(held);
    f.start().await;
    f.start().await;
    assert!(f.status().await["error"].as_str().unwrap().is_empty());
    let port = f.port;
    drop(f);
    tokio::time::timeout(Duration::from_secs(1), async move {
        loop {
            if let Ok(socket) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
                drop(socket);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn session_id_sources_work_across_all_analysis_tools() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::new(dir.path().to_owned());
    let capture = mercury_capture::CaptureService::isolated(ctx.clone());

    // Sample gzip-compressed Protobuf (field 1 = 150, field 2 = "hello")
    let gzip_pb = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        "H4sIAAAAAAAACuOYxijEmpGak5MPAGdextUKAAAA",
    )
    .unwrap();
    let plain_pb = hex::decode("089601120568656c6c6f").unwrap();

    capture
        .proxy
        .store
        .upsert(mercury_capture::types::CaptureRequest {
            id: "sess-1".into(),
            seq: 1,
            method: "POST".into(),
            url: "https://api.example.test/v1/item".into(),
            host: "api.example.test".into(),
            path: "/v1/item".into(),
            scheme: "https".into(),
            protocol: "HTTPS".into(),
            status_code: 200,
            request_size: plain_pb.len(),
            response_size: gzip_pb.len(),
            total_size: plain_pb.len() + gzip_pb.len(),
            req_body_raw: plain_pb,
            resp_body_raw: gzip_pb,
            ..Default::default()
        });
    capture
        .proxy
        .store
        .upsert(mercury_capture::types::CaptureRequest {
            id: "sess-2".into(),
            seq: 2,
            method: "GET".into(),
            url: "https://api.example.test/v1/text".into(),
            host: "api.example.test".into(),
            path: "/v1/text".into(),
            scheme: "https".into(),
            protocol: "HTTPS".into(),
            status_code: 200,
            request_size: 4,
            response_size: 6,
            total_size: 10,
            req_body_raw: b"ping".to_vec(),
            resp_body_raw: b"line1\nline2".to_vec(),
            ..Default::default()
        });
    capture
        .proxy
        .store
        .upsert(mercury_capture::types::CaptureRequest {
            id: "sess-3".into(),
            seq: 3,
            method: "GET".into(),
            url: "https://api.example.test/v1/text".into(),
            host: "api.example.test".into(),
            path: "/v1/text".into(),
            scheme: "https".into(),
            protocol: "HTTPS".into(),
            status_code: 200,
            request_size: 4,
            response_size: 6,
            total_size: 10,
            req_body_raw: b"ping".to_vec(),
            resp_body_raw: b"line1\nline3".to_vec(),
            ..Default::default()
        });

    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let service = Service::with_capture(ctx.clone(), capture);
    service
        .dispatch("SetMcpPort", &[json!(port)])
        .await
        .unwrap();
    let status = service
        .dispatch("SetMcpEnabled", &[json!(true)])
        .await
        .unwrap();
    let url = status["url"].as_str().unwrap().to_owned();
    let token = status["token"].as_str().unwrap().to_owned();
    let http = Client::builder().no_proxy().build().unwrap();

    let call = |name: &'static str, arguments: Value| {
        let http = http.clone();
        let url = url.clone();
        let token = token.clone();
        async move {
            let resp: Value = http
                .post(&url)
                .bearer_auth(&token)
                .header("accept", ACCEPT)
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": name, "arguments": arguments }
                }))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let text = resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if resp["result"]["isError"] == true {
                Err(text)
            } else {
                Ok(text)
            }
        }
    };

    // 1. unpb directly on request body via sessionId + part="request"
    let pb = call("unpb", json!({"sessionId": "sess-1", "part": "request"}))
        .await
        .unwrap();
    assert!(pb.contains("150") && pb.contains("hello"), "got: {pb}");

    // 2. decompress directly on response body via sessionId
    let dec = call("decompress", json!({"sessionId": "sess-1"}))
        .await
        .unwrap();
    assert!(dec.contains("会话 sess-1 响应正文"), "got: {dec}");

    // 3. run_analysis directly on gzip+pb response body via sessionId
    let pipe = call(
        "run_analysis",
        json!({
            "sessionId": "sess-1",
            "steps": [{"op": "decompress"}, {"op": "protobuf"}]
        }),
    )
    .await
    .unwrap();
    assert!(
        pipe.contains("150") && pipe.contains("hello"),
        "got: {pipe}"
    );

    // 4. codec directly on request body via sessionId
    let b64 = call(
        "codec",
        json!({"op": "base64_encode", "sessionId": "sess-2", "part": "request"}),
    )
    .await
    .unwrap();
    assert_eq!(b64, "cGluZw==");

    // 5. diff_compare directly comparing two captured session responses
    let diff = call(
        "diff_compare",
        json!({
            "left": {"sessionId": "sess-2"},
            "right": {"sessionId": "sess-3"}
        }),
    )
    .await
    .unwrap();
    assert!(
        diff.contains("-2 line2") && diff.contains("+2 line3"),
        "got: {diff}"
    );

    // 6. Reject passing both data and sessionId
    assert!(
        call("unpb", json!({"data": "089601", "sessionId": "sess-1"}))
            .await
            .is_err()
    );

    service
        .dispatch("SetMcpEnabled", &[json!(false)])
        .await
        .unwrap();
}
