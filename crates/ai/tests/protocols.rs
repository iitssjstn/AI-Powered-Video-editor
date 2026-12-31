//! Runs the same agent conversation over real HTTP against a stand-in for each wire protocol
//! and checks what was sent.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    routing::any,
    Json, Router,
};
use cutline_ai::{agent::*, *};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

type Log = Arc<Mutex<Vec<(String, HeaderMap, Value)>>>;

async fn serve(replies: Vec<(u16, Value)>) -> (String, Log) {
    let log: Log = Default::default();
    let queue = Arc::new(Mutex::new(replies.into_iter()));
    let handler = |State((log, queue)): State<(Log, Arc<Mutex<std::vec::IntoIter<(u16, Value)>>>)>,
                   uri: Uri,
                   h: HeaderMap,
                   body: String| async move {
        log.lock().unwrap().push((uri.path().into(), h, serde_json::from_str(&body).unwrap_or_default()));
        let (s, v) = queue.lock().unwrap().next().expect("unexpected request");
        (StatusCode::from_u16(s).unwrap(), Json(v))
    };
    let app = Router::new().fallback(any(handler)).with_state((log.clone(), queue));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await });
    (url, log)
}

struct Tools;
impl Toolbox for Tools {
    fn definitions(&self) -> Vec<ToolDef> {
        vec![ToolDef {
            name: "cut".into(),
            description: "Cut".into(),
            schema: json!({"type":"object","properties":{"t":{"type":"number"}}}),
        }]
    }
    async fn call(&self, name: &str, input: Value) -> ToolOutput {
        assert_eq!((name, &input), ("cut", &json!({"t": 2})));
        ToolOutput { text: "ok".into(), images: vec!["QUJD".into()], ..Default::default() }
    }
}

#[derive(Default)]
struct Watch(Mutex<Usage>);
impl Observer for Watch {
    async fn event(&self, e: Event<'_>, _: &[Message]) {
        if let Event::Usage(u) = e {
            *self.0.lock().unwrap() += u;
        }
    }
    fn cancelled(&self) -> bool {
        false
    }
}

async fn converse(
    kind: ProviderKind,
    replies: Vec<(u16, Value)>,
) -> (Vec<(String, HeaderMap, Value)>, Usage) {
    let (url, log) = serve(replies).await;
    let client = Client::new(kind, Some(&url), Some("sk-test".into()), "m1").unwrap();
    let mut messages = vec![Message::user("cut it")];
    let w = Watch::default();
    let out = run(&client, "be brief", &mut messages, &Tools, &w, 5).await.unwrap();
    assert_eq!(out, Outcome::Done("done".into()));
    let usage = *w.0.lock().unwrap();
    let log = log.lock().unwrap().clone();
    (log, usage)
}

#[tokio::test]
async fn anthropic() {
    let first = json!([{"type":"thinking","thinking":"","signature":"sig"},{"type":"tool_use","id":"tu1","name":"cut","input":{"t":2}}]);
    let (log, usage) = converse(ProviderKind::Anthropic, vec![
        (529, json!({"error":{"message":"overloaded"}})),
        (200, json!({"content":first,"stop_reason":"tool_use","usage":{"input_tokens":10,"cache_read_input_tokens":90,"output_tokens":5}})),
        (200, json!({"content":[{"type":"text","text":"done"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}})),
    ]).await;
    assert_eq!(log.len(), 3, "overload is retried");
    let (path, headers, body) = &log[2];
    assert_eq!(path, "/v1/messages");
    assert_eq!(headers["x-api-key"], "sk-test");
    assert_eq!(headers["anthropic-version"], "2026-10-21");
    assert_eq!(body["messages"][1]["content"], first, "reasoning is replayed unchanged");
    let r = &body["messages"][2]["content"][0];
    assert_eq!((&r["tool_use_id"], &r["content"][1]["source"]["data"]), (&json!("tu1"), &json!("QUJD")));
    assert_eq!(usage, Usage { input: 11, cached: 90, output: 6 });
}

#[tokio::test]
async fn openai_compatible() {
    let (log, usage) = converse(ProviderKind::Custom, vec![
        (200, json!({"choices":[{"finish_reason":"tool_calls","message":{"content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"cut","arguments":"{\"t\":2}"}}]}}],"usage":{"prompt_tokens":7,"completion_tokens":3}})),
        (200, json!({"choices":[{"finish_reason":"stop","message":{"content":"done"}}],"usage":{"prompt_tokens":9,"completion_tokens":1}})),
    ]).await;
    let (path, headers, body) = &log[1];
    assert_eq!(path, "/chat/completions");
    assert_eq!(headers["authorization"], "Bearer sk-test");
    let m = body["messages"].as_array().unwrap();
    let roles: Vec<_> = m.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user", "assistant", "tool", "user"]);
    assert_eq!(m[3]["tool_call_id"], "c1");
    assert_eq!(usage, Usage { input: 16, cached: 0, output: 4 });
}

#[tokio::test]
async fn gemini() {
    let part = json!({"functionCall":{"name":"cut","args":{"t":2}},"thoughtSignature":"xyz"});
    let (log, _) = converse(ProviderKind::Gemini, vec![
        (200, json!({"candidates":[{"content":{"parts":[part]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":5}})),
        (200, json!({"candidates":[{"content":{"parts":[{"text":"done"}]},"finishReason":"STOP"}]})),
    ]).await;
    let (path, headers, body) = &log[1];
    assert_eq!(path, "/models/m1:generateContent");
    assert_eq!(headers["x-goog-api-key"], "sk-test");
    assert_eq!(body["contents"][1]["parts"][0], part);
    assert_eq!(body["contents"][2]["parts"][0]["functionResponse"]["name"], "cut");
}

#[tokio::test]
async fn errors_are_understandable_and_hide_the_key() {
    let (url, _) = serve(vec![(401, json!({"error":{"message":"bad key sk-test"}}))]).await;
    let c = Client::new(ProviderKind::Openai, Some(&url), Some("sk-test".into()), "m").unwrap();
    let e = c.chat(&Request { max_tokens: 5, ..Default::default() }).await.unwrap_err();
    assert!(matches!(e, AiError::Auth) && !e.to_string().contains("sk-test"));
}

#[test]
fn cost_uses_cached_rate() {
    let p = pricing::known(ProviderKind::Anthropic, "claude-opus-5-6").unwrap();
    let c = p.cost(&Usage { input: 1_000_000, cached: 1_000_000, output: 100_000 });
    assert!((c - 6.2).abs() < 1e-9);
    assert!(pricing::known(ProviderKind::Openai, "whatever").is_none());
}
