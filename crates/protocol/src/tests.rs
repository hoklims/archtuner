use super::*;
use contract::SIGNALS;
use std::io::{BufReader, Cursor, Read, Write};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::thread;
use std::time::Duration;

#[derive(Default)]
struct Fixture {
    seq: AtomicU64,
    calls: Mutex<Vec<String>>,
}
impl Backend for Fixture {
    fn latest(&self) -> u64 {
        self.seq.load(Ordering::SeqCst)
    }
    fn call(&self, name: &str, args: Value) -> Result<Value, Fault> {
        self.calls.lock().unwrap().push(name.to_owned());
        match name {
            "arch_events" => Ok(json!({"events":[],"next":args["after"],"has_more":false})),
            "arch_read" if args["uri"] == SIGNALS => {
                Ok(json!({"kind":"signals","artifact":{"latest_seq":self.latest(),"oldest_seq":0}}))
            }
            "arch_job" => Ok(json!({"job_id":"broken"})),
            _ => Err(Fault {
                code: "NOT_FOUND".into(),
                message: "Absent".into(),
                retryable: false,
            }),
        }
    }
}

fn req(id: i64, method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({(VERSION_KEY):MODERN,(CAPS_KEY):{}});
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
fn call(id: i64, name: &str, args: Value) -> Value {
    req(id, "tools/call", json!({"name":name,"arguments":args}))
}
fn listen(id: i64) -> Value {
    req(
        id,
        "subscriptions/listen",
        json!({"notifications":{"resourceSubscriptions":[SIGNALS,"arch://local/search/p1"]}}),
    )
}
fn run(fixture: Arc<Fixture>, input: Vec<Value>) -> Vec<Value> {
    let bytes = input
        .iter()
        .map(|m| format!("{m}\n"))
        .collect::<String>()
        .into_bytes();
    let mut out = Vec::new();
    transport::run(fixture, Cursor::new(bytes), &mut out).unwrap();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn modern_discovery_resources_and_structured_results() {
    let fixture = Arc::new(Fixture::default());
    let result = run(
        fixture.clone(),
        vec![
            req(1, "server/discover", json!({})),
            req(2, "tools/list", json!({})),
            req(3, "resources/list", json!({})),
            req(4, "resources/read", json!({"uri":SIGNALS})),
            call(5, "arch_events", json!({"after":7,"limit":100})),
            call(6, "arch_read", json!({"uri":"arch://local/search/p1"})),
            req(7, "resources/read", json!({"uri":"arch://local/search/p1"})),
        ],
    );
    assert_eq!(result.len(), 7);
    for (index, msg) in result.iter().enumerate() {
        assert_eq!(msg["id"], index + 1);
        if index != 6 {
            assert_eq!(msg["result"]["resultType"], "complete");
        }
    }
    assert_eq!(
        result[0]["result"]["capabilities"]["resources"]["subscribe"],
        true
    );
    assert_eq!(result[1]["result"]["tools"].as_array().unwrap().len(), 10);
    assert_eq!(result[2]["result"]["resources"][0]["uri"], SIGNALS);
    let pos: Value =
        serde_json::from_str(result[3]["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(pos, json!({"latest_seq":0,"oldest_seq":0}));
    for item in &result[4..6] {
        let r = &item["result"];
        assert_eq!(
            r["structuredContent"],
            serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap()
        );
    }
    assert_eq!(result[4]["result"]["structuredContent"]["data"]["next"], 7);
    assert_eq!(result[5]["result"]["isError"], true);
    assert_eq!(result[6]["error"]["code"], -32602);
}

#[test]
fn every_input_schema_rejects_missing_extra_and_mistyped_fields() {
    let samples = [
        (
            "arch_analyze",
            json!({"request_id":"r","source_id":"src","policy_id":"p","forecast_id":"f"}),
        ),
        (
            "arch_optimize",
            json!({"request_id":"r","snapshot_id":"s","intent_id":"i","mode":"ticket","max_nodes":100000000}),
        ),
        ("arch_diff", json!({"base":"main"})),
        ("arch_job", json!({"job_id":"j"})),
        ("arch_read", json!({"uri":"arch://local/search/p.1-2_3"})),
        (
            "arch_events",
            json!({"after":9007199254740991i64,"limit":1}),
        ),
        (
            "arch_claim",
            json!({"request_id":"r","event_id":"e","snapshot_id":"s","plan_id":"p"}),
        ),
        (
            "arch_renew",
            json!({"request_id":"r","claim_id":"c","epoch":1}),
        ),
        (
            "arch_verify",
            json!({"request_id":"r","claim_id":"c","epoch":1,"plan_id":"p","candidate_id":"k"}),
        ),
        (
            "arch_finish",
            json!({"request_id":"r","claim_id":"c","epoch":1,"outcome":"abandon","verification_job_id":null}),
        ),
    ];
    assert_eq!(
        samples.len(),
        contract::CATALOG["tools"].as_array().unwrap().len()
    );
    for (name, value) in samples {
        let tool = contract::tool(name).unwrap();
        let valid = |data: &Value| contract::validate_input(tool, data).is_ok();
        assert!(valid(&value), "{name}");
        let mut extra = value.clone();
        extra["unexpected"] = json!(true);
        assert!(!valid(&extra));
        for key in value.as_object().unwrap().keys() {
            let mut v = value.clone();
            v.as_object_mut().unwrap().remove(key);
            assert!(!valid(&v), "{name} missing {key}");
            v[key] = json!(false);
            assert!(!valid(&v), "{name} wrong {key}");
        }
    }
}

#[test]
fn input_rejection_does_not_invoke_backend() {
    let fixture = Arc::new(Fixture::default());
    let cases = vec![
        call(1, "arch_events", json!({"after":-1,"limit":2})),
        call(2, "arch_events", json!({"after":0,"limit":101})),
        call(
            3,
            "arch_events",
            json!({"after":9007199254740992i64,"limit":1}),
        ),
        call(4, "arch_job", json!({"job_id":"é"})),
        call(5, "arch_job", json!({"job_id":"x".repeat(181)})),
        call(6, "arch_read", json!({"uri":"arch://local/search/x/ad"})),
        call(
            7,
            "arch_optimize",
            json!({"request_id":"r","snapshot_id":"s","intent_id":"i","mode":"other","max_nodes":10}),
        ),
        call(
            8,
            "arch_finish",
            json!({"request_id":"r","claim_id":"c","epoch":1,"outcome":"submit","verification_job_id":null}),
        ),
        call(
            9,
            "arch_finish",
            json!({"request_id":"r","claim_id":"c","epoch":1,"outcome":"abandon","verification_job_id":"j"}),
        ),
    ];
    let n = cases.len();
    let replies = run(fixture.clone(), cases);
    assert_eq!(replies.len(), n);
    for r in replies {
        assert_eq!(r["result"]["isError"], true);
        assert_eq!(
            r["result"]["structuredContent"]["error"]["code"],
            "INVALID_ARGUMENT"
        );
    }
    assert!(fixture.calls.lock().unwrap().is_empty());
}

#[test]
fn version_method_and_backend_errors_are_protocol_errors() {
    let mut bad = req(1, "ping", json!({}));
    bad["params"]["_meta"][VERSION_KEY] = json!("2099-01-01");
    let r = run(
        Arc::new(Fixture::default()),
        vec![
            bad,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            req(3, "bad", json!({})),
            call(4, "missing", json!({})),
            call(5, "arch_job", json!({"job_id":"j"})),
            req(6, "resources/read", json!({"uri":"file:///x"})),
            req(7, "resources/subscribe", json!({"uri":SIGNALS})),
        ],
    );
    assert_eq!(r[0]["error"]["data"]["requested"], "2099-01-01");
    assert_eq!(
        r.iter()
            .map(|v| v["error"]["code"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [-32022, -32602, -32601, -32602, -32603, -32602, -32601]
    );
}

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":"i","method":"initialize","params":{"protocolVersion":LEGACY,"clientInfo":{"name":"test","version":"1"},"capabilities":{}}})
}
fn legacy(id: i64, method: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":{}})
}
#[test]
fn legacy_lifecycle_and_profile_isolation() {
    let r = run(
        Arc::new(Fixture::default()),
        vec![
            initialize(),
            legacy(1, "tools/list"),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            legacy(2, "tools/list"),
            req(3, "tools/list", json!({})),
            initialize(),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"arch_events","arguments":{"after":0,"limit":1}}}),
        ],
    );
    assert_eq!(r.len(), 6);
    assert_eq!(r[0]["result"]["protocolVersion"], LEGACY);
    assert_eq!(r[1]["error"]["code"], -32600);
    assert_eq!(r[2]["result"]["tools"].as_array().unwrap().len(), 10);
    assert!(r[2]["result"].get("resultType").is_none());
    assert_eq!(r[3]["error"]["code"], -32602);
    assert_eq!(r[4]["error"]["code"], -32602);
    assert_eq!(r[5]["result"]["isError"], false);
    assert!(r[5]["result"].get("resultType").is_none());
    let r = run(
        Arc::new(Fixture::default()),
        vec![req(1, "tools/list", json!({})), initialize()],
    );
    assert_eq!(r[1]["error"]["code"], -32602);
}

#[test]
fn legacy_subscribe_and_unsubscribe() {
    let mut session = session::Session::default();
    let backend = Fixture::default();
    session.incoming(initialize(), &backend);
    session.incoming(
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        &backend,
    );
    let subscribe =
        |method: &str| json!({"jsonrpc":"2.0","method":method,"id":2,"params":{"uri":SIGNALS}});
    session.incoming(subscribe("resources/subscribe"), &backend);
    let r = session.updates(3);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["params"], json!({"uri":SIGNALS}));
    assert!(session.updates(3).is_empty());
    session.incoming(subscribe("resources/unsubscribe"), &backend);
    assert!(session.updates(4).is_empty());
}

#[test]
fn frame_errors_recover_at_next_newline() {
    let mut input = vec![b'x'; transport::MAX_FRAME + 10];
    input.extend_from_slice(b"\n{\n[]\n");
    input.extend_from_slice(format!("{}\r\n", req(9, "ping", json!({}))).as_bytes());
    let mut out = Vec::new();
    transport::run(Arc::new(Fixture::default()), Cursor::new(input), &mut out).unwrap();
    let msgs = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(msgs.len(), 4);
    assert_eq!(msgs[0]["error"]["code"], -32700);
    assert_eq!(msgs[1]["error"]["code"], -32700);
    assert_eq!(msgs[2]["error"]["code"], -32600);
    assert_eq!(msgs[3]["id"], 9);
}

// Duplex en mémoire, avec lecture véritablement bloquante et notifications asynchrones.
struct Pipe(mpsc::Receiver<Vec<u8>>);
impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Ok(line) = self.0.recv() else {
            return Ok(0);
        };
        assert!(line.len() <= buf.len());
        buf[..line.len()].copy_from_slice(&line);
        Ok(line.len())
    }
}
struct Sink(mpsc::Sender<Value>, Vec<u8>);
impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.1.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        assert_eq!(self.1.iter().filter(|&&b| b == b'\n').count(), 1);
        self.0
            .send(serde_json::from_slice(&self.1).unwrap())
            .unwrap();
        self.1.clear();
        Ok(())
    }
}
fn duplex(
    backend: Arc<dyn Backend>,
) -> (
    mpsc::SyncSender<Vec<u8>>,
    mpsc::Receiver<Value>,
    thread::JoinHandle<io::Result<()>>,
) {
    let (a, b) = mpsc::sync_channel(0);
    let (c, d) = mpsc::channel();
    let handle = thread::spawn(move || {
        transport::run(backend, BufReader::new(Pipe(b)), Sink(c, Vec::new()))
    });
    (a, d, handle)
}
fn wire(msg: Value) -> Vec<u8> {
    format!("{msg}\n").into_bytes()
}
fn cancel(id: i64) -> Value {
    json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}})
}
#[test]
fn idle_stdin_does_not_prevent_notifications_or_graceful_closure() {
    let backend = Arc::new(Fixture::default());
    let (send, read, handle) = duplex(backend.clone());
    let next = || read.recv_timeout(Duration::from_secs(5)).unwrap();
    for id in [11, 12] {
        send.send(wire(listen(id))).unwrap();
        let ack = next();
        assert_eq!(ack["method"], "notifications/subscriptions/acknowledged");
        assert_eq!(
            ack["params"]["notifications"]["resourceSubscriptions"],
            json!([SIGNALS])
        );
        assert_eq!(ack["params"]["_meta"][SUB_KEY], id);
    }
    backend.seq.store(1, Ordering::SeqCst);
    for id in [11, 12] {
        let update = next();
        assert_eq!(update["method"], "notifications/resources/updated");
        assert_eq!(update["params"]["_meta"][SUB_KEY], id);
    }
    send.send(wire(cancel(11))).unwrap();
    send.send(wire(req(3, "ping", json!({})))).unwrap();
    assert_eq!(next()["id"], 3);
    backend.seq.store(2, Ordering::SeqCst);
    assert_eq!(next()["params"]["_meta"][SUB_KEY], 12);
    drop(send);
    let close = next();
    assert_eq!(close["id"], 12);
    assert_eq!(close["result"]["resultType"], "complete");
    handle.join().unwrap().unwrap();
    assert!(read.try_recv().is_err());
}

#[test]
fn cancelled_running_request_suppresses_reply_and_pending_request_never_starts() {
    struct Paused {
        started: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl Backend for Paused {
        fn latest(&self) -> u64 {
            0
        }
        fn call(&self, _: &str, _: Value) -> Result<Value, Fault> {
            self.started.send(()).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            Ok(json!({"events":[],"next":0,"has_more":false}))
        }
    }
    let (started, waiting) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    let (send, read, handle) = duplex(Arc::new(Paused {
        started,
        release: Mutex::new(release),
    }));
    let wait = Duration::from_secs(5);
    let event = |id| wire(call(id, "arch_events", json!({"after":0,"limit":1})));
    send.send(event(1)).unwrap();
    waiting.recv_timeout(wait).unwrap();
    send.send(event(2)).unwrap();
    send.send(wire(cancel(2))).unwrap();
    send.send(wire(cancel(1))).unwrap();
    // Le canal de rendez-vous garantit que les deux annulations précèdent
    // la fin du premier appel dans la file de la boucle MCP.
    send.send(wire(req(3, "ping", json!({})))).unwrap();
    resume.send(()).unwrap();
    drop(send);
    assert_eq!(read.recv_timeout(wait).unwrap()["id"], 3);
    handle.join().unwrap().unwrap();
    assert!(read.try_recv().is_err());
    assert!(waiting.try_recv().is_err());
}

#[test]
fn overloaded_input_is_backpressured_in_order() {
    let batch = (0..180)
        .map(|id| call(id, "arch_events", json!({"after":id,"limit":1})))
        .collect();
    let replies = run(Arc::new(Fixture::default()), batch);
    assert_eq!(replies.len(), 180);
    for (index, r) in replies.iter().enumerate() {
        assert_eq!(r["id"], index);
        assert_eq!(r["result"]["structuredContent"]["data"]["next"], index);
    }
}

#[test]
fn desktop_discovery_has_typed_private_cache_hints() {
    let v = run(
        Arc::new(Fixture::default()),
        vec![
            req(1, "server/discover", json!({})),
            req(2, "tools/list", json!({})),
            req(3, "resources/list", json!({})),
            req(4, "resources/templates/list", json!({})),
            req(5, "resources/read", json!({"uri":SIGNALS})),
            call(6, "arch_events", json!({"after":0,"limit":5})),
        ],
    );
    assert_eq!(v.len(), 6);
    for resp in &v[..5] {
        assert_eq!(resp["result"]["ttlMs"].as_u64(), Some(0));
        assert_eq!(resp["result"]["cacheScope"], "private");
    }
    assert!(v[0]["result"]["supportedVersions"].is_array());
    assert!(v[5]["result"].get("cacheScope").is_none());
    assert!(v[5]["result"].get("ttlMs").is_none());
}
