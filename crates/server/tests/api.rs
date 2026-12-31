//! Drives a real server over HTTP with real media files. Only the language model is a
//! stand-in, because its replies must be predictable.

use axum::{extract::State, routing::post, Json, Router};
use cutline_server::{config::Config, start, webhooks, Running};
use reqwest::{multipart, Client, StatusCode};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("api-{}-{name}", std::process::id()));
    std::fs::remove_dir_all(&d).ok();
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 12 s of moving picture; the tone pauses at 3-5 s and 8-9 s.
fn talk() -> &'static Path {
    static F: OnceLock<PathBuf> = OnceLock::new();
    F.get_or_init(|| {
        let p = scratch("media").join("gesprek.mp4");
        let ok = Command::new("ffmpeg")
            .args([
                "-y",
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=640x360:r=30:d=12",
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=f=300:r=48000:d=12",
                "-af",
                "volume='if(between(t,3,5)+between(t,8,9),0.0003,2)':eval=frame",
            ])
            .args(["-pix_fmt", "yuv420p", "-c:v", "libx264", "-preset", "veryfast", "-c:a", "aac"])
            .arg(&p)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        p
    })
}

struct Server {
    base: String,
    http: Client,
    running: Running,
}

async fn boot(dir: &Path, change: impl FnOnce(&mut Config)) -> Server {
    let mut cfg = Config {
        data: dir.into(),
        bind: "127.0.0.1:0".into(),
        allow_private_webhooks: true,
        threads: 2,
        ..Default::default()
    };
    change(&mut cfg);
    let running = start(cfg, None).await.unwrap();
    Server {
        base: format!("http://{}/api/v1", running.address),
        http: Client::builder().no_proxy().cookie_store(true).build().unwrap(),
        running,
    }
}

impl Server {
    async fn new(name: &str) -> Self {
        let s = boot(&scratch(name), |_| {}).await;
        s.ok("POST", "/auth/setup", json!({"email": "a@example.com", "password": "correct horse battery"}))
            .await;
        s
    }
    async fn call(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let mut r = self.http.request(method.parse().unwrap(), format!("{}{path}", self.base));
        if !body.is_null() {
            r = r.json(&body);
        }
        let r = r.send().await.unwrap();
        (r.status(), r.json().await.unwrap_or_default())
    }
    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (s, v) = self.call(method, path, body).await;
        assert!(s.is_success(), "{method} {path}: {s} {v}");
        v
    }
    async fn get(&self, path: &str) -> Value {
        self.ok("GET", path, Value::Null).await
    }
    async fn upload(&self, project: &str) -> String {
        let part = multipart::Part::bytes(std::fs::read(talk()).unwrap()).file_name("gesprek.mp4");
        let r = self
            .http
            .post(format!("{}/media/upload?project_id={project}", self.base))
            .multipart(multipart::Form::new().part("file", part))
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{}", r.text().await.unwrap());
        let v: Value = r.json().await.unwrap();
        let id = v[0]["id"].as_str().unwrap().to_string();
        for _ in 0..200 {
            let m = self.get(&format!("/media/{id}")).await;
            match m["status"].as_str().unwrap() {
                "ready" => return id,
                "failed" => panic!("{m}"),
                _ => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
        panic!("import did not finish");
    }
    /// Project with the test clip on the timeline: (project, media).
    async fn project(&self) -> (String, String) {
        let p = self.ok("POST", "/projects", json!({"name": "Test", "width": 640, "height": 360})).await;
        let id = p["id"].as_str().unwrap().to_string();
        let media = self.upload(&id).await;
        let track = &p["timeline"]["tracks"][0]["id"];
        self.edit(&id, json!([{"type": "add_media", "track_id": track, "media_id": media, "id": "main"}]))
            .await;
        (id, media)
    }
    async fn edit(&self, id: &str, commands: Value) -> Value {
        self.ok("PATCH", &format!("/projects/{id}/timeline"), json!({"commands": commands})).await
    }
    async fn wait(&self, task: &Value) -> Value {
        let id = task["id"].as_str().unwrap();
        for _ in 0..600 {
            let t = self.get(&format!("/tasks/{id}")).await;
            if !["queued", "running"].contains(&t["status"].as_str().unwrap()) {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("task did not finish");
    }
    async fn tool(&self, project: &str, name: &str, input: Value) -> Value {
        let t = self.ok("POST", &format!("/projects/{project}/tools/{name}"), input).await;
        self.wait(&t).await
    }
}

fn transcript() -> Value {
    let words = [
        ("Hallo", 0.2, 0.6),
        ("allemaal,", 0.7, 1.2),
        ("welkom", 1.4, 1.9),
        ("bij", 2.0, 2.2),
        ("deze", 2.3, 2.5),
        ("video.", 2.6, 2.9),
        ("Vandaag", 5.2, 5.7),
        ("gaan", 5.8, 6.0),
        ("we", 6.1, 6.2),
        ("monteren!", 6.4, 7.0),
        ("Dit", 9.2, 9.4),
        ("is", 9.5, 9.6),
        ("geweldig!", 9.7, 10.4),
    ];
    json!({"language": "nl", "model": "test", "words": words.iter().map(|w| json!({"text": w.0, "start": w.1, "end": w.2})).collect::<Vec<_>>()})
}

type Seen = Arc<Mutex<Vec<Value>>>;

/// OpenAI-compatible model that gives the prepared replies in order and records requests.
async fn model(replies: Vec<Value>) -> (String, Seen) {
    let seen: Seen = Default::default();
    let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
    let handler = |State((seen, queue)): State<(Seen, Arc<Mutex<VecDeque<Value>>>)>,
                   Json(body): Json<Value>| async move {
        seen.lock().unwrap().push(body);
        let m = queue.lock().unwrap().pop_front().expect("the model was asked more often than expected");
        Json(
            json!({"choices": [{"message": m, "finish_reason": "stop"}], "usage": {"prompt_tokens": 1000, "completion_tokens": 100}}),
        )
    };
    let app = Router::new().route("/v1/chat/completions", post(handler)).with_state((seen.clone(), queue));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await });
    (url, seen)
}

fn tool(name: &str, input: Value) -> Value {
    json!({"content": null, "tool_calls": [{"id": format!("call_{name}"), "type": "function", "function": {"name": name, "arguments": input.to_string()}}]})
}
fn text(t: &str) -> Value {
    json!({"content": t})
}

impl Server {
    async fn use_model(&self, url: &str) {
        let p = self.ok("POST", "/providers", json!({"name": "Test", "kind": "custom", "base_url": url, "prices": {"m": {"input": 1.0, "output": 10.0}}})).await;
        let mut s = self.get("/settings").await;
        s["models"] = json!({"editing": {"provider_id": p["id"], "model": "m"}});
        self.ok("PUT", "/settings", s).await;
    }
}

#[tokio::test]
async fn accounts_scopes_and_isolation() {
    let s = Server::new("auth").await;
    let (id, media) = s.project().await;
    assert_eq!(
        s.call("POST", "/auth/setup", json!({"email": "x@example.com", "password": "another password"}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        s.call("POST", "/auth/register", json!({"email": "x@example.com", "password": "another password"}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    let anon = Client::builder().no_proxy().build().unwrap();
    for p in ["/projects", "/settings", "/system"] {
        assert_eq!(
            anon.get(format!("{}{p}", s.base)).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
    }

    // An API key can do no more than its scopes.
    let key = s.ok("POST", "/api-keys", json!({"name": "lezen", "scopes": ["read"]})).await["key"]
        .as_str()
        .unwrap()
        .to_string();
    let with = |m: reqwest::Method, p: String, k: String| {
        anon.request(m, format!("{}{p}", s.base)).bearer_auth(k).json(&json!({"name": "x"})).send()
    };
    assert_eq!(
        with(reqwest::Method::GET, "/projects".into(), key.clone()).await.unwrap().status(),
        StatusCode::OK
    );
    assert_eq!(
        with(reqwest::Method::POST, "/projects".into(), key.clone()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        with(reqwest::Method::GET, "/users".into(), key).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    // Another user sees nothing of this project, whatever id they try.
    s.ok(
        "POST",
        "/users",
        json!({"email": "b@example.com", "password": "another password", "role": "editor"}),
    )
    .await;
    let b = Server {
        base: s.base.clone(),
        http: Client::builder().no_proxy().cookie_store(true).build().unwrap(),
        running: boot(&scratch("unused"), |_| {}).await.running,
    };
    assert_eq!(
        b.call("POST", "/auth/login", json!({"email": "b@example.com", "password": "wrong password"}))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    b.ok("POST", "/auth/login", json!({"email": "b@example.com", "password": "another password"})).await;
    assert_eq!(b.get("/projects").await, json!([]));
    for p in [
        format!("/projects/{id}"),
        format!("/media/{media}"),
        format!("/media/{media}/files/original"),
        format!("/projects/{id}/frame"),
        format!("/projects/{id}/messages"),
    ] {
        assert_eq!(b.call("GET", &p, Value::Null).await.0, StatusCode::NOT_FOUND, "{p}");
    }
    let own = b.ok("POST", "/projects", json!({"name": "B"})).await;
    let steal = json!({"commands": [{"type": "add_media", "track_id": own["timeline"]["tracks"][0]["id"], "media_id": media}]});
    assert!(b
        .call("PATCH", &format!("/projects/{}/timeline", own["id"].as_str().unwrap()), steal)
        .await
        .0
        .is_client_error());
    assert_eq!(b.call("GET", "/users", Value::Null).await.0, StatusCode::FORBIDDEN);
    let _ = &b.running;
}

#[tokio::test]
async fn login_attempts_are_limited() {
    let s = Server::new("limit").await;
    let mut last = StatusCode::OK;
    for _ in 0..12 {
        last = s
            .call("POST", "/auth/login", json!({"email": "a@example.com", "password": "guess guess"}))
            .await
            .0;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn whole_edit_through_the_public_api() {
    let s = Server::new("external").await;
    let hooks: Arc<Mutex<Vec<(axum::http::HeaderMap, String)>>> = Default::default();
    let log = hooks.clone();
    let app = Router::new().route(
        "/hook",
        post(move |h: axum::http::HeaderMap, b: String| async move { log.lock().unwrap().push((h, b)) }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await });
    let secret = s.ok("POST", "/webhooks", json!({"url": url, "events": ["task.completed"]})).await["secret"]
        .as_str()
        .unwrap()
        .to_string();
    let key = s
        .ok("POST", "/api-keys", json!({"name": "extern", "scopes": ["read", "write", "render"]}))
        .await["key"]
        .as_str()
        .unwrap()
        .to_string();

    let mut h = reqwest::header::HeaderMap::new();
    h.insert("authorization", format!("Bearer {key}").parse().unwrap());
    let x = Server {
        base: s.base.clone(),
        http: Client::builder().no_proxy().default_headers(h).build().unwrap(),
        running: s.running,
    };
    let (id, media) = x.project().await;
    let original = std::fs::read(talk()).unwrap();

    let out = x.tool(&id, "remove_silences", json!({"min_seconds": 0.5, "padding": 0.1})).await;
    assert_eq!(out["status"], "completed", "{out}");
    let p = x.get(&format!("/projects/{id}")).await;
    let length = p["duration"].as_f64().unwrap();
    assert!((length - 9.4).abs() < 0.25, "3 s of silence minus padding must be gone, got {length}");

    let task = x
        .ok(
            "POST",
            &format!("/projects/{id}/render"),
            json!({"settings": {"container": "mp4", "quality": "draft", "hardware": false}}),
        )
        .await;
    let done = x.wait(&task).await;
    assert_eq!(done["status"], "completed", "{done}");
    let r = x
        .http
        .get(format!("{}/tasks/{}/download", x.base, task["id"].as_str().unwrap()))
        .send()
        .await
        .unwrap();
    assert!(r.headers()["content-disposition"].to_str().unwrap().contains("Test.mp4"));
    let file = scratch("external-out").join("out.mp4");
    std::fs::write(&file, r.bytes().await.unwrap()).unwrap();
    let probe = cutline_media::probe::probe(&Default::default(), &file).unwrap();
    assert!((probe.info.duration - length).abs() < 0.1);
    assert_eq!((probe.info.width, probe.info.height), (640, 360));

    let kept = x.running.app.cfg.dir("renders").join(task["id"].as_str().unwrap());
    assert!(kept.exists());
    x.ok("DELETE", &format!("/tasks/{}", task["id"].as_str().unwrap()), Value::Null).await;
    assert!(!kept.exists(), "deleting an export frees its disk space");

    let r = x.http.get(format!("{}/media/{media}/files/original", x.base)).send().await.unwrap();
    assert_eq!(r.bytes().await.unwrap(), original, "the source is untouched");
    let r = x
        .http
        .get(format!("{}/media/{media}/files/preview", x.base))
        .header("range", "bytes=0-99")
        .send()
        .await
        .unwrap();
    assert_eq!((r.status(), r.bytes().await.unwrap().len()), (StatusCode::PARTIAL_CONTENT, 100));

    for _ in 0..60 {
        if hooks.lock().unwrap().iter().any(|h| h.1.contains("\"render\"")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let got = hooks.lock().unwrap().clone();
    let (head, body) = got.iter().find(|h| h.1.contains("\"render\"")).expect("webhook for the render");
    assert_eq!(
        head["x-cutline-signature"],
        webhooks::sign(&secret, head["x-cutline-timestamp"].to_str().unwrap(), body)
    );
}

#[tokio::test]
async fn history_undo_redo_and_conflicts() {
    let s = Server::new("history").await;
    let (id, _) = s.project().await;
    let before = s.get(&format!("/projects/{id}")).await;
    let after = s.edit(&id, json!([{"type": "split", "time": 4.0}])).await;
    let stale = json!({"base_revision": before["revision"], "commands": [{"type": "split", "time": 6.0}]});
    assert_eq!(s.call("PATCH", &format!("/projects/{id}/timeline"), stale).await.0, StatusCode::CONFLICT);
    let undone = s.ok("POST", &format!("/projects/{id}/undo"), json!({})).await;
    assert_eq!(undone["timeline"], before["timeline"]);
    let redone = s.ok("POST", &format!("/projects/{id}/redo"), json!({})).await;
    assert_eq!(redone["timeline"], after["timeline"]);
    assert_eq!(s.call("POST", &format!("/projects/{id}/redo"), json!({})).await.0, StatusCode::CONFLICT);
    s.ok("POST", &format!("/projects/{id}/revisions"), json!({"label": "Ruwe versie"})).await;
    s.edit(&id, json!([{"type": "remove_clips", "clip_ids": ["main"]}])).await;
    let list = s.get(&format!("/projects/{id}/revisions")).await;
    let named = list.as_array().unwrap().iter().find(|r| r["named"] == true).unwrap();
    assert_eq!(named["label"], "Ruwe versie");
    let restored =
        s.ok("POST", &format!("/projects/{id}/revisions/{}/restore", named["id"]), json!({})).await;
    assert_eq!(restored["timeline"], after["timeline"]);
    // Invalid input explains itself and changes nothing.
    let (st, v) = s
        .call(
            "PATCH",
            &format!("/projects/{id}/timeline"),
            json!({"commands": [{"type": "split", "time": 500.0}]}),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"]["message"].as_str().unwrap().contains("ligt geen clip"));
}

#[tokio::test]
async fn captions_shorts_and_subtitles() {
    let s = Server::new("captions").await;
    let (id, media) = s.project().await;
    s.ok("PUT", &format!("/media/{media}/transcript"), transcript()).await;
    s.tool(&id, "remove_silences", json!({})).await;
    let t = s.tool(&id, "add_captions", json!({"style": "karaoke"})).await;
    assert_eq!(t["status"], "completed", "{t}");
    let srt = s
        .http
        .get(format!("{}/projects/{id}/subtitles/srt", s.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(srt.contains("monteren!"), "{srt}");
    let t = s.tool(&id, "make_shorts", json!({"count": 2, "seconds": 4, "captions": "bold"})).await;
    assert_eq!(t["status"], "completed", "{t}");
    let made = t["result"]["projects"].as_array().unwrap();
    assert_eq!(made.len(), 2);
    let short = s.get(&format!("/projects/{}", made[0]["id"].as_str().unwrap())).await;
    assert_eq!(
        (&short["timeline"]["settings"]["width"], &short["timeline"]["settings"]["height"]),
        (&json!(1080), &json!(1920))
    );
    assert_eq!(short["timeline"]["tracks"][0]["clips"][0]["transform"]["fit"], "cover");
    let t = s.tool(&id, "check_result", json!({"target_seconds": 60})).await;
    let report = t["result"]["text"].as_str().unwrap();
    assert!(report.contains("de lengte wijkt") && report.contains("LUFS"), "{report}");
    let r = s.http.get(format!("{}/projects/{id}/frame?t=1&height=180", s.base)).send().await.unwrap();
    assert_eq!(&r.bytes().await.unwrap()[1..4], b"PNG");
}

#[tokio::test]
async fn autopilot_edits_and_reports_cost() {
    let s = Server::new("autopilot").await;
    let (id, _) = s.project().await;
    let (url, seen) = model(vec![
        tool(
            "edit_timeline",
            json!({"label": "Fout", "commands": [{"type": "run_shell", "cmd": "rm -rf /"}]}),
        ),
        tool("remove_silences", json!({"min_seconds": 0.5})),
        tool("check_result", json!({})),
        text("Klaar: de stiltes zijn weg."),
    ])
    .await;
    s.use_model(&url).await;
    let t = s
        .ok(
            "POST",
            "/ai/tasks",
            json!({"project_id": id, "prompt": "Verwijder de stiltes", "profile_id": "podcast"}),
        )
        .await;
    let done = s.wait(&t).await;
    assert_eq!(done["status"], "completed", "{done}");
    assert!(s.get(&format!("/projects/{id}")).await["duration"].as_f64().unwrap() < 10.0);
    let seen = seen.lock().unwrap().clone();
    let first = seen[0]["messages"][1]["content"].as_str().unwrap();
    assert!(
        first.contains("Verwijder de stiltes") && first.contains("gesprek.mp4") && first.contains("Podcast")
    );
    assert!(!first.contains(env!("CARGO_TARGET_TMPDIR")), "no storage paths go to the model");
    let refused =
        seen[1]["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_string();
    assert!(refused.starts_with("Fout:") && refused.contains("run_shell"), "{refused}");
    let usage = s.get(&format!("/tasks/{}/usage", t["id"].as_str().unwrap())).await;
    assert_eq!((&usage[0]["requests"], &usage[0]["input"]), (&json!(4), &json!(4000)));
    assert!((usage[0]["cost"].as_f64().unwrap() - 0.008).abs() < 1e-9);
    let audit = s.get(&format!("/audit?project_id={id}")).await;
    assert!(audit.as_array().unwrap().iter().any(|a| a["action"] == "edit_timeline" && a["ok"] == false));
    // Everything the AI did can be undone in one go.
    let r = s
        .ok(
            "POST",
            &format!("/projects/{id}/revisions/{}/restore", done["result"]["first_revision"]),
            json!({}),
        )
        .await;
    assert!((r["duration"].as_f64().unwrap() - 12.0).abs() < 0.1);
}

#[tokio::test]
async fn a_whole_edit_takes_two_requests() {
    let s = Server::new("economical").await;
    let (id, media) = s.project().await;
    s.ok("PUT", &format!("/media/{media}/transcript"), transcript()).await;
    let edit = json!({"segments": [{"media_id": media, "start": 0.0, "end": 7.5}, {"media_id": media, "start": 9.0, "end": 12.0}],
        "remove_silences": true, "zoom": true, "enhance_audio": true, "width": 360, "height": 640, "captions": "karaoke", "target_seconds": 9});
    let (url, seen) = model(vec![tool("edit_video", edit), text("Klaar.")]).await;
    s.use_model(&url).await;
    let t = s
        .ok("POST", "/ai/tasks", json!({"project_id": id, "prompt": "Maak een verticale samenvatting"}))
        .await;
    let done = s.wait(&t).await;
    assert_eq!(done["status"], "completed", "{done}");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    let first = seen[0]["messages"][1]["content"].as_str().unwrap();
    for known in ["Hallo allemaal", "Scenes (", "silences", "<timeline>"] {
        assert!(first.contains(known), "'{known}' is in the first message: {first}");
    }
    let result =
        seen[1]["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_string();
    assert!(!result.contains("Overgeslagen"), "{result}");
    let p = s.get(&format!("/projects/{id}")).await;
    assert!((p["duration"].as_f64().unwrap() - 9.1).abs() < 0.2, "{}", p["duration"]);
    assert_eq!(p["timeline"]["settings"]["height"], 640);
    let tracks = p["timeline"]["tracks"].as_array().unwrap();
    let on = |kind: &str| {
        tracks
            .iter()
            .filter(|t| t["kind"] == kind)
            .flat_map(|t| t["clips"].as_array().unwrap().clone())
            .collect::<Vec<_>>()
    };
    let (video, audio) = (on("video"), on("audio"));
    assert_eq!((video.len(), audio.len()), (3, 3), "every picture has its own sound clip");
    assert!(audio
        .iter()
        .all(|c| c["audio"]["processing"]["voice_enhance"] == true
            && video.iter().any(|v| v["link"] == c["link"])));
    assert!(!on("subtitle").is_empty());
    // Every step is a version of its own, so the interface can show them one by one.
    let labels: Vec<String> = s
        .get(&format!("/projects/{id}/revisions"))
        .await
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["actor"] == "ai")
        .map(|r| r["label"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(labels.len(), 6, "{labels:?}");
}

#[tokio::test]
async fn effects_follow_the_source_and_can_be_placed_automatically() {
    let s = Server::new("effects").await;
    let (id, media) = s.project().await;
    // After this cut, second 6 of the recording is at second 4 of the video.
    s.edit(&id, json!([{"type": "delete_ranges", "ranges": [{"start": 1.0, "end": 3.0}]}])).await;
    let pictures = || async {
        let p = s.get(&format!("/projects/{id}")).await;
        p["timeline"]["tracks"][0]["clips"].as_array().unwrap().clone()
    };
    let list = json!({"effects": [
        {"effect": "film"},
        {"effect": "glitch", "strength": 1.0, "media_id": media, "start": 6.0, "end": 6.5}]});
    let t = s.tool(&id, "add_effects", list).await;
    assert_eq!(t["status"], "completed", "{t}");
    let clips = pictures().await;
    assert!(clips.iter().all(|c| c["effects"]["grain"].as_f64().unwrap() > 0.0), "the look is everywhere");
    let keys = clips[1]["keyframes"]["glitch"].as_array().unwrap();
    let on = keys.iter().find(|k| k["value"] == 1.0).unwrap();
    let at = clips[1]["start"].as_f64().unwrap() + on["time"].as_f64().unwrap();
    assert!((at - 4.0).abs() < 0.05, "the glitch starts at {at}");
    assert!(clips[0]["keyframes"]["glitch"].is_null());

    let gone = json!({"effects": [{"effect": "glitch", "media_id": media, "start": 1.5, "end": 2.5}]});
    assert_eq!(s.tool(&id, "add_effects", gone).await["status"], "failed", "this moment was cut out");

    s.tool(&id, "add_effects", json!({"effects": [{"effect": "none"}]})).await;
    assert!(pictures()
        .await
        .iter()
        .all(|c| c["effects"]["grain"] == 0.0 && c["keyframes"]["glitch"].is_null()));
    for style in ["subtle", "dynamic", "wild"] {
        let t = s.tool(&id, "auto_effects", json!({"style": style})).await;
        assert_eq!(t["status"], "completed", "{style}: {t}");
    }
    let clips = pictures().await;
    assert!(clips.iter().any(|c| c["keyframes"].as_object().is_some_and(|k| !k.is_empty())));
    assert!(!clips[1]["transition_in"].is_null(), "the cut got a transition");
    let frame = s.http.get(format!("{}/projects/{id}/frame?t=4.1&height=180", s.base)).send().await.unwrap();
    assert!(frame.status().is_success() && frame.bytes().await.unwrap().len() > 1000);
}

/// Cuts only where something goes, whole words, and an ending that is an ending.
#[tokio::test]
async fn parts_follow_the_speech_and_the_video_ends_well() {
    let s = Server::new("speech_cuts").await;
    let (id, media) = s.project().await;
    s.ok("PUT", &format!("/media/{media}/transcript"), transcript()).await;
    let analyze = json!({"media_ids": [media], "stages": ["visual"]});
    s.wait(&s.ok("POST", "/media/analyze", analyze).await).await;
    let ranges = || async {
        let p = s.get(&format!("/projects/{id}")).await;
        let clips = p["timeline"]["tracks"][0]["clips"].as_array().unwrap().clone();
        clips
            .iter()
            .map(|c| {
                let from = c["source_in"].as_f64().or(c["content"]["source_in"].as_f64()).unwrap();
                (from, from + c["duration"].as_f64().unwrap())
            })
            .collect::<Vec<_>>()
    };
    let part = |start: f64, end: f64| json!({"media_id": media, "start": start, "end": end});
    // Two parts that follow each other are one; the ending stops halfway its last word.
    let edit = json!({"segments": [part(0.2, 1.2), part(1.4, 2.9), part(5.2, 6.5)], "ending": part(5.2, 6.5), "target_seconds": 5.5});
    let t = s.tool(&id, "edit_video", edit).await;
    assert_eq!(t["status"], "completed", "{t}");
    let r = ranges().await;
    assert_eq!(r.len(), 2, "{r:?}");
    assert!(r[0].0 < 0.2 && (2.99..3.4).contains(&r[0].1), "{r:?}");
    assert!((4.8..5.2).contains(&r[1].0) && (7.05..7.4).contains(&r[1].1), "{r:?}");
    let text = t["result"].to_string();
    assert!(
        text.contains("Laatste woorden") && text.contains("monteren!") && !text.contains("wijkt"),
        "{text}"
    );

    // Exact times stay possible for programs that know what they want.
    let exact = json!({"segments": [part(0.5, 1.0), part(1.0, 2.0)], "exact": true});
    s.tool(&id, "build_montage", exact).await;
    let r = ranges().await;
    assert!(r.len() == 2 && (r[0].0 - 0.5).abs() < 0.04 && (r[1].1 - 2.0).abs() < 0.04, "{r:?}");
    let t = s.tool(&id, "check_result", json!({})).await;
    assert!(t["result"].to_string().contains("midden in een zin"), "{t}");
}

#[tokio::test]
async fn assisted_mode_waits_for_approval() {
    let s = Server::new("assisted").await;
    let (id, _) = s.project().await;
    let plan = json!({"summary": "Korter", "steps": [{"title": "Knippen", "detail": "Stiltes weg"}], "expected_seconds": 9});
    let (url, seen) = model(vec![
        tool("remove_silences", json!({})),
        tool("propose_plan", plan.clone()),
        tool("propose_plan", plan),
        tool("remove_silences", json!({})),
        text("Gedaan."),
    ])
    .await;
    s.use_model(&url).await;
    let t = s
        .ok("POST", "/ai/tasks", json!({"project_id": id, "prompt": "Maak korter", "mode": "assisted"}))
        .await;
    let waiting = s.wait(&t).await;
    assert_eq!(waiting["status"], "waiting_approval", "{waiting}");
    assert_eq!(waiting["result"]["plan"]["steps"][0]["title"], "Knippen");
    assert!(
        (s.get(&format!("/projects/{id}")).await["duration"].as_f64().unwrap() - 12.0).abs() < 0.1,
        "nothing changes before approval"
    );
    let path = format!("/ai/tasks/{}/plan", t["id"].as_str().unwrap());
    s.ok("POST", &path, json!({"approve": false, "note": "Iets rustiger"})).await;
    assert_eq!(s.wait(&t).await["status"], "waiting_approval");
    s.ok("POST", &path, json!({"approve": true})).await;
    assert_eq!(s.wait(&t).await["status"], "completed");
    assert!(s.get(&format!("/projects/{id}")).await["duration"].as_f64().unwrap() < 10.0);
    let log = seen.lock().unwrap().clone();
    assert!(log[1].to_string().contains("nog geen plan goedgekeurd"));
    assert!(log[2].to_string().contains("Iets rustiger"));
}

#[tokio::test]
async fn assistant_mode_only_suggests() {
    let s = Server::new("assistant").await;
    let (id, _) = s.project().await;
    let (url, _) = model(vec![
        tool(
            "edit_timeline",
            json!({"label": "Splits op 4 s", "commands": [{"type": "split", "time": 4.0}]}),
        ),
        tool(
            "edit_timeline",
            json!({"label": "Titel", "commands": [{"type": "add_track", "kind": "video"}]}),
        ),
        text("Twee voorstellen."),
    ])
    .await;
    s.use_model(&url).await;
    let t =
        s.ok("POST", "/ai/tasks", json!({"project_id": id, "prompt": "Tips?", "mode": "assistant"})).await;
    let w = s.wait(&t).await;
    assert_eq!(w["result"]["suggestions"].as_array().unwrap().len(), 2, "{w}");
    assert_eq!(
        s.get(&format!("/projects/{id}")).await["timeline"]["tracks"][0]["clips"].as_array().unwrap().len(),
        1
    );
    let r = s
        .ok("POST", &format!("/ai/tasks/{}/apply", t["id"].as_str().unwrap()), json!({"suggestions": [0]}))
        .await;
    assert_eq!(r[0]["applied"], true);
    let p = s.get(&format!("/projects/{id}")).await;
    assert_eq!(p["timeline"]["tracks"][0]["clips"].as_array().unwrap().len(), 2);
    assert_eq!(p["timeline"]["tracks"].as_array().unwrap().len(), 2, "the second suggestion was not chosen");
}

#[tokio::test]
async fn privacy_settings_are_enforced() {
    let s = Server::new("privacy").await;
    let (id, _) = s.project().await;
    let p = s
        .ok("POST", "/providers", json!({"name": "Extern", "kind": "openai", "api_key": "sk-secret-value"}))
        .await;
    assert!(!p.to_string().contains("sk-secret-value"));
    let mut set = s.get("/settings").await;
    set["models"] = json!({"editing": {"provider_id": p["id"], "model": "m"}});
    set["privacy"]["local_only"] = json!(true);
    s.ok("PUT", "/settings", set).await;
    let t = s.ok("POST", "/ai/tasks", json!({"project_id": id, "prompt": "x"})).await;
    let done = s.wait(&t).await;
    assert_eq!(done["status"], "failed");
    assert!(done["error"].as_str().unwrap().contains("alleen een lokaal"), "{done}");
    // Moving a provider to another address must not take the key along.
    let moved = s
        .call(
            "PUT",
            &format!("/providers/{}", p["id"].as_str().unwrap()),
            json!({"name": "Extern", "kind": "openai", "base_url": "https://evil.example"}),
        )
        .await;
    assert!(moved.0.is_client_error());
    for file in ["cutline.db", "cutline.db-wal"] {
        let db = std::fs::read(s.running.app.cfg.dir(file)).unwrap();
        assert!(!db.windows(15).any(|w| w == b"sk-secret-value"), "{file}");
    }
}

/// Someone picked a chat model for speech recognition: not allowed at first, then allowed but
/// unable to do it. Either way the computer's own speech recognition does the work.
#[tokio::test]
async fn speech_recognition_falls_back_to_this_computer() {
    let dir = scratch("speech");
    let stub = dir.join("worker.py");
    let code = r#"
import json, sys
a = sys.argv
r = {"language": "nl", "words": [{"text": "Hallo", "start": 0.2, "end": 0.6}]} if a[1] == "transcribe" else {}
open(a[a.index("--output") + 1], "w").write(json.dumps(r))
"#;
    std::fs::write(&stub, code).unwrap();
    let python = if cfg!(windows) { "python" } else { "python3" };
    let s = boot(&dir.join("data"), |c| c.worker = vec![python.into(), stub.to_string_lossy().into_owned()])
        .await;
    s.ok("POST", "/auth/setup", json!({"email": "a@example.com", "password": "correct horse battery"})).await;
    let (_, media) = s.project().await;
    let provider =
        s.ok("POST", "/providers", json!({"name": "Extern", "kind": "nvidia", "api_key": "nvapi-x"})).await;
    let mut set = s.get("/settings").await;
    set["models"] = json!({"transcription": {"provider_id": provider["id"], "model": "chat"}});
    let run = || async {
        let request = json!({"media_ids": [media], "stages": ["transcript"], "force": true});
        let t = s.wait(&s.ok("POST", "/media/analyze", request).await).await;
        assert_eq!(t["result"][&media]["transcript"], "done", "{t}");
        assert_eq!(s.get(&format!("/media/{media}/analysis/transcript")).await["words"][0]["text"], "Hallo");
    };
    for change in [json!({"audio": false}), json!({"audio": true, "local_only": true})] {
        for (k, v) in change.as_object().unwrap() {
            set["privacy"][k] = v.clone();
        }
        s.ok("PUT", "/settings", set.clone()).await;
        run().await;
    }
    // Allowed, but this provider only does chat.
    let (url, _) = model(vec![]).await;
    let local = s.ok("POST", "/providers", json!({"name": "Chat", "kind": "custom", "base_url": url})).await;
    set["models"]["transcription"]["provider_id"] = local["id"].clone();
    s.ok("PUT", "/settings", set).await;
    run().await;
}

#[tokio::test]
async fn interrupted_exports_continue_after_restart() {
    let dir = scratch("restart");
    let s = boot(&dir, |_| {}).await;
    s.ok("POST", "/auth/setup", json!({"email": "a@example.com", "password": "correct horse battery"})).await;
    let (id, _) = s.project().await;
    // As if the program was killed while this task was running.
    let t = s
        .ok(
            "POST",
            &format!("/projects/{id}/render"),
            json!({"settings": {"quality": "draft", "hardware": false}}),
        )
        .await;
    s.wait(&t).await;
    sqlx::query("UPDATE tasks SET status = 'running', result = NULL WHERE id = ?")
        .bind(t["id"].as_str().unwrap())
        .execute(&s.running.app.db)
        .await
        .unwrap();
    s.running.server.abort();
    let s2 = boot(&dir, |_| {}).await;
    s2.ok("POST", "/auth/login", json!({"email": "a@example.com", "password": "correct horse battery"}))
        .await;
    let done = s2.wait(&t).await;
    assert_eq!(done["status"], "completed", "{done}");
}

#[tokio::test]
async fn progress_arrives_over_websocket() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let s = Server::new("ws").await;
    let key = s.ok("POST", "/api-keys", json!({"name": "ws", "scopes": ["read"]})).await["key"]
        .as_str()
        .unwrap()
        .to_string();
    let mut req = format!("{}/events", s.base.replace("http", "ws")).into_client_request().unwrap();
    req.headers_mut().insert("authorization", format!("Bearer {key}").parse().unwrap());
    let stream = tokio::net::TcpStream::connect(s.running.address).await.unwrap();
    let (mut ws, _) = tokio_tungstenite::client_async(req, stream).await.unwrap();
    let work = async { s.project().await };
    let listen = async {
        use std::pin::Pin;
        let mut kinds = vec![];
        while !kinds.contains(&"project.updated".to_string()) {
            let m = std::future::poll_fn(|cx| futures_core::Stream::poll_next(Pin::new(&mut ws), cx))
                .await
                .unwrap()
                .unwrap();
            if let Ok(v) = serde_json::from_str::<Value>(m.to_text().unwrap_or("")) {
                kinds.push(v["type"].as_str().unwrap().to_string());
            }
        }
        kinds
    };
    let (_, kinds) = tokio::join!(work, tokio::time::timeout(Duration::from_secs(30), listen));
    assert!(kinds.unwrap().contains(&"task.updated".to_string()));
}

#[tokio::test]
async fn import_folder_does_not_leak_other_files() {
    let dir = scratch("importdir");
    std::fs::copy(talk(), dir.join("clip.mp4")).unwrap();
    let s = boot(&scratch("importer"), |c| c.import_dir = Some(dir.clone())).await;
    s.ok("POST", "/auth/setup", json!({"email": "a@example.com", "password": "correct horse battery"})).await;
    assert_eq!(s.get("/media/import").await, json!(["clip.mp4"]));
    let m = s.ok("POST", "/media/import", json!({"path": "clip.mp4"})).await;
    assert_eq!(m["probe"]["info"]["width"], 640);
    for p in ["/etc/passwd", "../../../../../../etc/passwd"] {
        assert_eq!(s.call("POST", "/media/import", json!({"path": p})).await.0, StatusCode::NOT_FOUND);
    }
}

#[test]
fn openapi_document_is_complete() {
    let (_, doc) = cutline_server::routes::build();
    let text = doc.to_string();
    for part in text.split("\"$ref\":\"#/components/schemas/").skip(1) {
        let name = part.split('"').next().unwrap();
        assert!(doc["components"]["schemas"][name].is_object(), "missing schema {name}");
    }
    for (method, path) in [
        ("post", "/projects"),
        ("post", "/media/upload"),
        ("post", "/media/analyze"),
        ("post", "/ai/tasks"),
        ("get", "/tasks/{id}"),
        ("patch", "/projects/{id}/timeline"),
        ("post", "/projects/{id}/render"),
    ] {
        assert!(doc["paths"][format!("/api/v1{path}")][method].is_object(), "{method} {path}");
    }
}
