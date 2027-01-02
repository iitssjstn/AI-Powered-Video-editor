//! The editor learns from what someone changes. A stand-in for the language model asks for the
//! same edit every time; a made-up user with a fixed taste corrects whatever is not to their
//! liking. If learning works, there is less and less to correct.

use axum::{extract::State, routing::post, Json, Router};
use cutline_server::{config::Config, start, Running};
use reqwest::{multipart, Client, StatusCode};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("style-{}-{name}", std::process::id()));
    std::fs::remove_dir_all(&d).ok();
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Pauses between the sentences, in seconds.
const PAUSES: [f64; 11] = [1.0, 1.5, 1.05, 2.4, 1.0, 2.3, 1.0, 1.5, 1.05, 2.4, 1.5];
const SENTENCE: f64 = 2.5;

/// Start and end of every sentence.
fn sentences() -> Vec<(f64, f64)> {
    let mut at = 0.0;
    let mut out = vec![];
    for p in PAUSES.iter().chain([&0.6]) {
        out.push((at, at + SENTENCE));
        at += SENTENCE + p;
    }
    out
}
fn length() -> f64 {
    sentences().last().unwrap().1 + 0.6
}

fn recording() -> &'static PathBuf {
    static F: OnceLock<PathBuf> = OnceLock::new();
    F.get_or_init(|| {
        let p = scratch("media").join("verhaal.mp4");
        let loud: Vec<String> = sentences().iter().map(|(a, b)| format!("between(t,{a},{b})")).collect();
        let ok = Command::new("ffmpeg")
            .args(["-y", "-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg(format!("testsrc2=s=320x180:r=30:d={}", length()))
            .args(["-f", "lavfi", "-i", &format!("sine=f=300:r=48000:d={}", length()), "-af"])
            .arg(format!("volume='if({},2,0.0003)':eval=frame", loud.join("+")))
            .args(["-pix_fmt", "yuv420p", "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"])
            .arg(&p)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        p
    })
}

type Seen = Arc<Mutex<Vec<Value>>>;
type Calls = Vec<(&'static str, Value)>;

/// Answers the first message of every assignment with `call` and then says it is done.
async fn model(calls: Calls) -> (String, Seen) {
    let seen: Seen = Default::default();
    let handler = |State((seen, calls)): State<(Seen, Arc<Calls>)>, Json(body): Json<Value>| async move {
        let first = body["messages"].as_array().unwrap().len() == 2;
        seen.lock().unwrap().push(body);
        let tools: Vec<Value> = calls
            .iter()
            .enumerate()
            .map(|(i, (name, input))| json!({"id": format!("c{i}"), "type": "function", "function": {"name": name, "arguments": input.to_string()}}))
            .collect();
        let message =
            if first { json!({"content": null, "tool_calls": tools}) } else { json!({"content": "Klaar."}) };
        Json(
            json!({"choices": [{"message": message, "finish_reason": "stop"}], "usage": {"prompt_tokens": 1, "completion_tokens": 1}}),
        )
    };
    let app = Router::new()
        .route("/v1/chat/completions", post(handler))
        .with_state((seen.clone(), Arc::new(calls)));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await });
    (url, seen)
}

struct Server {
    base: String,
    http: Client,
    _running: Running,
}

impl Server {
    async fn new(name: &str) -> Self {
        Self::with(name, Config::default()).await
    }
    async fn with(name: &str, cfg: Config) -> Self {
        let cfg = Config { data: scratch(name), bind: "127.0.0.1:0".into(), threads: 2, ..cfg };
        let running = start(cfg, None).await.unwrap();
        let s = Self {
            base: format!("http://{}/api/v1", running.address),
            http: Client::builder().no_proxy().cookie_store(true).build().unwrap(),
            _running: running,
        };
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
    async fn wait(&self, task: &Value) -> Value {
        for _ in 0..600 {
            let t = self.get(&format!("/tasks/{}", task["id"].as_str().unwrap())).await;
            if !["queued", "running"].contains(&t["status"].as_str().unwrap()) {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("task did not finish");
    }
    /// The recording with its transcript, ready to use.
    async fn media(&self) -> String {
        let part = multipart::Part::bytes(std::fs::read(recording()).unwrap()).file_name("verhaal.mp4");
        let form = multipart::Form::new().part("file", part);
        let r = self.http.post(format!("{}/media/upload", self.base)).multipart(form).send().await.unwrap();
        let id = r.json::<Value>().await.unwrap()[0]["id"].as_str().unwrap().to_string();
        while self.get(&format!("/media/{id}")).await["status"] != "ready" {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let words: Vec<Value> = sentences()
            .iter()
            .enumerate()
            .flat_map(|(i, (a, _))| {
                let a = *a;
                (0..5).map(move |k| {
                    let from = a + 0.05 + k as f64 * 0.49;
                    let text = if k == 4 { format!("zin{i}.") } else { format!("woord{k}") };
                    json!({"text": text, "start": from, "end": from + 0.44})
                })
            })
            .collect();
        self.ok(
            "PUT",
            &format!("/media/{id}/transcript"),
            json!({"language": "nl", "model": "test", "words": words}),
        )
        .await;
        id
    }
    async fn project(&self, name: &str, media: &str) -> String {
        let p = self.ok("POST", "/projects", json!({"name": name, "width": 320, "height": 180})).await;
        let id = p["id"].as_str().unwrap().to_string();
        self.ok("POST", &format!("/projects/{id}/media"), json!({"media_id": media})).await;
        id
    }
    async fn use_model(&self, url: &str) {
        let p =
            self.ok("POST", "/providers", json!({"name": "Test", "kind": "custom", "base_url": url})).await;
        let mut s = self.get("/settings").await;
        s["models"] = json!({"editing": {"provider_id": p["id"], "model": "m"}});
        self.ok("PUT", "/settings", s).await;
    }
    async fn assign(&self, project: &str, prompt: &str) -> Value {
        let t = self.ok("POST", "/ai/tasks", json!({"project_id": project, "prompt": prompt})).await;
        let t = self.wait(&t).await;
        assert_eq!(t["status"], "completed", "{t}");
        t
    }
    async fn edit(&self, project: &str, commands: Vec<Value>) {
        if !commands.is_empty() {
            self.ok("PATCH", &format!("/projects/{project}/timeline"), json!({"commands": commands})).await;
        }
    }
    /// Exports, which is when the editor learns, and waits until it has.
    async fn export(&self, project: &str) -> Value {
        let p = self.get(&format!("/projects/{project}")).await;
        let t = self.ok("POST", &format!("/projects/{project}/render"), json!({})).await;
        self.call("POST", &format!("/tasks/{}/cancel", t["id"].as_str().unwrap()), json!({})).await;
        // Stopping takes a moment, and until then the project is in use.
        self.wait(&t).await;
        for _ in 0..200 {
            let style = self.get("/style").await;
            let done = style["videos"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["project_id"] == p["id"] && !v["kept"].is_null());
            if done {
                return style;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("nothing was learned");
    }
    async fn clips(&self, project: &str, kind: &str) -> Vec<Value> {
        let p = self.get(&format!("/projects/{project}")).await;
        let tracks = p["timeline"]["tracks"].as_array().unwrap().clone();
        tracks
            .iter()
            .filter(|t| t["kind"] == kind)
            .flat_map(|t| t["clips"].as_array().unwrap().clone())
            .collect()
    }
}

fn texts(rules: &Value) -> Vec<&str> {
    rules.as_array().unwrap().iter().map(|r| r["text"].as_str().unwrap()).collect()
}

/// Someone who likes half a second of quiet after a sentence and short pauses left in, dislikes
/// shaking pictures and whips, and wants green words in Anton at the top.
async fn correct(s: &Server, project: &str) -> usize {
    let num = |v: &Value| v.as_f64().unwrap();
    let mut list: Vec<Value> = vec![];
    let clips = s.clips(project, "video").await;
    let source =
        |c: &Value| (num(&c["content"]["source_in"]), num(&c["content"]["source_in"]) + num(&c["duration"]));
    for (c, next) in clips.iter().zip(clips.iter().skip(1)).rev() {
        let (_, out) = source(c);
        let again = source(next).0;
        let end = num(&c["start"]) + num(&c["duration"]);
        // The sentence before the cut, and how long the pause after it was.
        let (i, (_, said)) = sentences().into_iter().enumerate().rfind(|(_, s)| s.1 <= out + 0.05).unwrap();
        let longer = if PAUSES[i] < 1.2 { again - out } else { (0.5 - (out - said)).max(0.0) };
        if longer > 0.05 {
            list.push(json!({"type": "trim_clip", "clip_id": c["id"], "end": end + longer, "ripple": true}));
        }
    }
    for c in &clips {
        if !c["keyframes"]["shake"].is_null() {
            list.push(
                json!({"type": "set_keyframes", "clip_id": c["id"], "property": "shake", "keyframes": []}),
            );
        }
        if c["transition_in"]["kind"] == "whip" {
            list.push(json!({"type": "set_transition", "clip_id": c["id"], "transition": null}));
        }
    }
    let titles = s.clips(project, "subtitle").await;
    let mine = json!({"font": "Anton", "highlight_color": "#00ff66"});
    let good = |c: &Value| c["content"]["style"]["font"] == "Anton" && num(&c["transform"]["y"]) < 0.0;
    if !titles.iter().all(good) {
        let ids: Vec<&Value> = titles.iter().map(|c| &c["id"]).collect();
        list.push(json!({"type": "update_clips", "clip_ids": ids, "patch": {"style": mine, "transform": {"y": -0.3}}}));
    }
    let n = list.len();
    s.edit(project, list).await;
    n
}

#[tokio::test]
async fn there_is_less_and_less_to_correct() {
    let s = Server::new("learn").await;
    let media = s.media().await;
    let edit = json!({"segments": [{"media_id": media, "start": 0.0, "end": length()}],
        "remove_silences": true, "auto_effects": "wild", "captions": "karaoke"});
    let (url, seen) = model(vec![("edit_video", edit)]).await;
    s.use_model(&url).await;
    let (mut work, mut kept, mut changed): (Vec<usize>, Vec<f64>, Vec<String>) = Default::default();
    let mut style = Value::Null;
    for n in 1..=5 {
        let p = s.project(&format!("Video {n}"), &media).await;
        s.assign(&p, "Maak er een strakke video van").await;
        work.push(correct(&s, &p).await);
        style = s.export(&p).await;
        kept.push(style["videos"][0]["kept"].as_f64().unwrap());
        let (rules, changes) = (texts(&style["rules"]), &style["videos"][0]["changes"]);
        println!("video {n}: {} corrections, {:.0}% kept", work[n - 1], kept[n - 1] * 100.0);
        println!(
            "  changed {changes}
  rules {rules:?}"
        );
        changed.push(changes.to_string());
    }
    assert!(work[0] >= 10, "the first video needs work: {work:?}");
    assert!(work[4] <= 1, "the last one hardly any: {work:?}");
    assert!(kept[0] < 0.8 && kept[4] >= 0.95 && kept[4] > kept[1], "{kept:?}");
    let rules = texts(&style["rules"]);
    for want in ["Geen schudeffecten.", "Geen zwiep-overgangen."] {
        assert!(rules.contains(&want), "{want} is not in {rules:?}");
    }
    assert!(
        changed[0].contains("6 van de 6 knippen later gezet")
            && changed[0].contains("5 van de 11 pauzes teruggezet"),
        "{changed:?}"
    );
    assert!(rules.iter().any(|r| r.contains("ruimte voor de knip")), "{rules:?}");
    assert!(rules.iter().any(|r| r.contains("alleen pauzes weg")), "{rules:?}");
    assert!(rules.iter().any(|r| r.contains("Anton, actief woord groen, bovenaan")), "{rules:?}");

    // The model is told as well, before the assignment itself.
    let seen = seen.lock().unwrap();
    let first = |i: usize| seen[i * 2]["messages"][1]["content"].as_str().unwrap().to_string();
    assert!(!first(0).contains("<style>"));
    let last = first(4);
    assert!(last.contains("in karaokestijl. (captions: karaoke)"), "{last}");
    let (rules, task) = (last.find("Geen schudeffecten.").unwrap(), last.find("<instruction>").unwrap());
    assert!(last.contains("<style>") && rules < task);
    assert!(
        first(1).contains("knippen later gezet"),
        "what was changed is known after one video: {}",
        first(1)
    );
}

#[tokio::test]
async fn the_user_stays_in_charge() {
    let s = Server::new("charge").await;
    let media = s.media().await;
    let p = s.project("Eerste", &media).await;
    let track = s.get(&format!("/projects/{p}")).await["timeline"]["tracks"][0]["id"].clone();
    s.edit(&p, vec![json!({"type": "add_media", "track_id": track, "media_id": media})]).await;

    // Rules in the user's own words.
    let style = s.ok("POST", "/style/rules", json!({"text": "  Begin altijd   met een grap "})).await;
    assert_eq!(texts(&style["rules"]), ["Begin altijd met een grap"]);
    let same = s.ok("POST", "/style/rules", json!({"text": "begin altijd met een grap!"})).await;
    assert_eq!(same["rules"].as_array().unwrap().len(), 1, "the same wish is one rule");
    let own = style["rules"][0]["id"].as_str().unwrap();
    s.ok("PUT", &format!("/style/rules/{own}"), json!({"text": "Begin met een vraag"})).await;
    assert_eq!(
        s.call("POST", "/style/rules", json!({"text": "x".repeat(300)})).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // Said in an assignment: kept, followed at once and shown in the chat.
    let (url, seen) =
        model(vec![("remember", json!({"rule": "Nooit muziek onder de intro", "replaces": 1}))]).await;
    s.use_model(&url).await;
    let t = s
        .assign(&p, "Knip de stiltes eruit. Onthoud dat ik geen lange intro\u{2019}s wil. Duur 0.5 minuut")
        .await;
    let first = seen.lock().unwrap()[0]["messages"][1]["content"].as_str().unwrap().to_string();
    assert!(
        first.contains("1. Begin met een vraag")
            && first.contains("2. Onthoud dat ik geen lange intro\u{2019}s wil."),
        "{first}"
    );
    let style = s.get("/style").await;
    assert_eq!(
        texts(&style["rules"]),
        ["Onthoud dat ik geen lange intro\u{2019}s wil.", "Nooit muziek onder de intro"]
    );
    assert_eq!(style["rules"][1]["origin"], "told");
    let chat = s.get(&format!("/projects/{p}/messages")).await;
    let labels: Vec<&Value> = chat
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["kind"] == "tool")
        .map(|m| &m["content"]["label"])
        .collect();
    assert_eq!(
        labels,
        [
            "Onthouden: Onthoud dat ik geen lange intro\u{2019}s wil.",
            "Onthouden: Nooit muziek onder de intro"
        ]
    );
    assert_eq!(t["result"]["style"].as_array().unwrap().len(), 2);

    // A complaint is enough for a rule, and changes what the tools do.
    let quick = |input: Value| {
        let (s, p) = (&s, &p);
        async move { s.wait(&s.ok("POST", &format!("/projects/{p}/tools/remove_silences"), input).await).await }
    };
    let undo = || async { s.ok("POST", &format!("/projects/{p}/undo"), json!({})).await };
    let t = quick(json!({})).await;
    let many = s.clips(&p, "video").await.len();
    assert_eq!(many, 12);
    let id = t["id"].as_str().unwrap();
    let rating = json!({"good": false, "reasons": ["too_many_cuts", "cut_off"], "note": "Meer van de grappige stukken"});
    let style = s.ok("POST", &format!("/tasks/{id}/rating"), rating).await;
    let rules = texts(&style["rules"]);
    for want in [
        "Haal alleen pauzes weg die langer duren dan 1,2 seconde.",
        "Laat na een zin 0,4 seconde ruimte voor de knip.",
        "Knip minder: laat goede stukken heel.",
        "Meer van de grappige stukken",
    ] {
        assert!(rules.contains(&want), "{want} is not in {rules:?}");
    }
    assert_eq!(
        (&style["videos"][0]["good"], &style["videos"][0]["reasons"][0]),
        (&json!(false), &json!("too_many_cuts"))
    );
    assert_eq!(s.get(&format!("/tasks/{id}")).await["result"]["rating"], "bad");
    undo().await;
    quick(json!({})).await;
    assert_eq!(s.clips(&p, "video").await.len(), PAUSES.iter().filter(|x| **x >= 1.2).count() + 1);
    undo().await;
    // An explicit choice still goes first.
    quick(json!({"min_seconds": 0.8})).await;
    assert_eq!(s.clips(&p, "video").await.len(), many);
    undo().await;

    // The number can be changed, the rule switched off, and forgotten.
    let style = s.ok("PUT", "/style/rules/pause", json!({"value": 1.9})).await;
    let rule = style["rules"].as_array().unwrap().iter().find(|r| r["id"] == "pause").unwrap().clone();
    assert_eq!((&rule["origin"], &rule["value"]), (&json!("own"), &json!(1.9)));
    quick(json!({})).await;
    assert_eq!(s.clips(&p, "video").await.len(), PAUSES.iter().filter(|x| **x >= 1.9).count() + 1);
    undo().await;
    assert_eq!(
        s.call("PUT", "/style/rules/pause", json!({"value": 99.0})).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    s.ok("PUT", "/style/rules/pause", json!({"enabled": false})).await;
    quick(json!({})).await;
    // The complaint that there were too many cuts still stands.
    assert_eq!(s.clips(&p, "video").await.len(), PAUSES.iter().filter(|x| **x >= 1.2).count() + 1);
    undo().await;
    let style = s.ok("DELETE", "/style/rules/pause", Value::Null).await;
    assert!(!texts(&style["rules"]).iter().any(|r| r.contains("alleen pauzes weg")));
    assert_eq!(s.call("DELETE", "/style/rules/pause", Value::Null).await.0, StatusCode::NOT_FOUND);

    let style = s.ok("DELETE", "/style", Value::Null).await;
    assert_eq!((&style["rules"], &style["videos"]), (&json!([]), &json!([])));
}

#[tokio::test]
async fn one_correction_is_noticed_and_two_make_a_rule() {
    let s = Server::new("noticed").await;
    let media = s.media().await;
    let edit = json!({"segments": [{"media_id": media, "start": 0.0, "end": length()}], "zoom": true, "remove_silences": true});
    let (url, seen) = model(vec![("edit_video", edit)]).await;
    s.use_model(&url).await;
    let without_zoom = |name: &'static str| {
        let (s, media) = (&s, &media);
        async move {
            let p = s.project(name, media).await;
            s.assign(&p, "Maak een video").await;
            let ids: Vec<Value> = s.clips(&p, "video").await.iter().map(|c| c["id"].clone()).collect();
            s.edit(&p, vec![json!({"type": "update_clips", "clip_ids": ids, "patch": {"transform": {"scale": 1.0, "x": 0.0, "y": 0.0}}})]).await;
            (s.export(&p).await, p)
        }
    };
    let (style, p) = without_zoom("Een").await;
    assert_eq!((texts(&style["rules"]), texts(&style["noticed"])), (vec![], vec!["Niet inzoomen op clips."]));
    assert_eq!(style["videos"][0]["changes"], json!(["Zoom weggehaald bij 6 van de 6 clips"]));

    // Exporting the same version again is not a second video.
    let again = s.export(&p).await;
    assert_eq!((again["videos"].as_array().unwrap().len(), again["rules"].as_array().unwrap().len()), (1, 0));

    // Not yet certain, but the user can confirm it, or say that it means nothing.
    let sure = s.ok("PUT", "/style/rules/zoom", json!({"enabled": true})).await;
    assert_eq!((texts(&sure["rules"]), texts(&sure["noticed"])), (vec!["Niet inzoomen op clips."], vec![]));
    let gone = s.ok("DELETE", "/style/rules/zoom", Value::Null).await;
    assert_eq!((&gone["rules"], &gone["noticed"]), (&json!([]), &json!([])));

    let (style, _) = without_zoom("Twee").await;
    assert_eq!(texts(&style["noticed"]), ["Niet inzoomen op clips."], "forgotten, so it starts again");
    let (style, _) = without_zoom("Drie").await;
    assert_eq!(texts(&style["rules"]), ["Niet inzoomen op clips."]);
    assert_eq!((&style["rules"][0]["times"], &style["rules"][0]["origin"]), (&json!(2), &json!("learned")));

    // The model still asks to zoom in, but the rule holds. Unless the user asks for it.
    let zoomed = |prompt: &'static str| {
        let (s, media) = (&s, &media);
        async move {
            let p = s.project("Vier", media).await;
            s.assign(&p, prompt).await;
            let scale = |c: &Value| c["transform"]["scale"].as_f64().unwrap() > 1.03;
            s.clips(&p, "video").await.iter().any(scale)
        }
    };
    let last = || seen.lock().unwrap().last().unwrap()["messages"].to_string();
    assert!(!zoomed("Maak een video").await);
    assert!(last().contains("Overgeslagen (inzoomen)"));
    assert!(zoomed("Maak een video en zoom af en toe in").await);

    // What this user always wants is not forgotten either: the model hears it in the result.
    s.ok("DELETE", "/style", Value::Null).await;
    let captioned = s.project("Vijf", &media).await;
    s.assign(&captioned, "Maak een video").await;
    for _ in 0..2 {
        s.wait(
            &s.ok("POST", &format!("/projects/{captioned}/tools/add_captions"), json!({"style": "bold"}))
                .await,
        )
        .await;
    }
    s.export(&captioned).await;
    s.ok("PUT", "/style/rules/captions@wide", json!({"enabled": true})).await;
    let p = s.project("Zes", &media).await;
    s.assign(&p, "Maak een video").await;
    assert!(last().contains("Nog niet gedaan") && last().contains("add_captions, bold"), "{}", last());

    // Switched off means nothing is kept any more, but the rules that are there still count.
    let mut settings = s.get("/settings").await;
    settings["learning"] = json!(false);
    s.ok("PUT", "/settings", settings).await;
    let p = s.project("Zeven", &media).await;
    s.assign(&p, "Maak een video").await;
    s.ok("POST", &format!("/projects/{p}/render"), json!({})).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let style = s.get("/style").await;
    assert_eq!((&style["learning"], style["videos"].as_array().unwrap().len()), (&json!(false), 1));
}

#[tokio::test]
async fn corrected_videos_are_kept_as_examples() {
    let s = Server::new("examples").await;
    let media = s.media().await;
    let edit =
        json!({"segments": [{"media_id": media, "start": 0.0, "end": length()}], "remove_silences": true});
    let (url, _) = model(vec![("edit_video", edit)]).await;
    s.use_model(&url).await;
    let correct = |name: &'static str| {
        let (s, media) = (&s, &media);
        async move {
            let p = s.project(name, media).await;
            let t = s.assign(&p, "Maak een video").await;
            let made = s.clips(&p, "video").await;
            s.edit(&p, vec![json!({"type": "remove_clips", "clip_ids": [made[2]["id"]], "ripple": true})])
                .await;
            (p, made, t["id"].as_str().unwrap().to_string())
        }
    };
    let (p, made, task) = correct("Een").await;
    assert_eq!(s.get("/style").await["examples"]["count"], 0, "not before the user is done");
    s.export(&p).await;
    let style = s.export(&p).await;
    assert_eq!(style["examples"]["count"], 1, "the same version again is the same example");
    assert!(style["examples"]["bytes"].as_i64().unwrap() > 1000);
    s.ok("POST", &format!("/tasks/{task}/rating"), json!({"good": true})).await;

    // It stays when the project and the recording are gone.
    s.ok("DELETE", &format!("/projects/{p}"), Value::Null).await;
    s.ok("DELETE", &format!("/media/{media}"), Value::Null).await;
    let file = s.get("/style/examples").await;
    let one = &file["examples"][0];
    let clips = |v: &str| one["video"][v]["tracks"][0]["clips"].as_array().unwrap().clone();
    assert_eq!((clips("made").len(), clips("final").len()), (made.len(), made.len() - 1));
    assert!(!clips("final").iter().any(|c| c["id"] == made[2]["id"]));
    let recording = &one["video"]["recordings"][0];
    assert_eq!(recording["id"], json!(media));
    assert_eq!(recording["words"].as_array().unwrap().len(), sentences().len() * 5);
    assert!(!recording["audio"]["loudness"].as_array().unwrap().is_empty());
    assert_eq!(one["about"]["good"], true);
    assert!(one["about"]["kept"].as_f64().unwrap() < 1.0);

    // The user can throw them away, and switch it off without losing the rules.
    let style = s.ok("DELETE", "/style/examples", Value::Null).await;
    assert_eq!((&style["examples"]["count"], style["videos"].as_array().unwrap().len()), (&json!(0), 1));
    let mut settings = s.get("/settings").await;
    assert_eq!(settings["examples"], true);
    settings["examples"] = json!(false);
    s.ok("PUT", "/settings", settings).await;
    let media = s.media().await;
    let p = s.project("Twee", &media).await;
    let (url, _) = model(vec![(
        "edit_video",
        json!({"segments": [{"media_id": media, "start": 0.0, "end": length()}], "remove_silences": true}),
    )])
    .await;
    s.use_model(&url).await;
    s.assign(&p, "Maak een video").await;
    let style = s.export(&p).await;
    assert_eq!((&style["examples"]["count"], style["videos"].as_array().unwrap().len()), (&json!(0), 2));
}

#[tokio::test]
async fn refused_suggestions_say_something_too() {
    let s = Server::new("refused").await;
    let media = s.media().await;
    let (url, _) = model(vec![
        ("remove_silences", json!({})),
        ("auto_zoom", json!({})),
        ("auto_effects", json!({"style": "wild"})),
    ])
    .await;
    s.use_model(&url).await;
    let suggested = |chosen: Value| {
        let (s, media) = (&s, &media);
        async move {
            let p = s.project("Voorstellen", media).await;
            let track = s.get(&format!("/projects/{p}")).await["timeline"]["tracks"][0]["id"].clone();
            s.edit(&p, vec![json!({"type": "add_media", "track_id": track, "media_id": media})]).await;
            let task = json!({"project_id": p, "prompt": "Wat kan beter?", "mode": "assistant"});
            let t = s.wait(&s.ok("POST", "/ai/tasks", task).await).await;
            assert_eq!(t["result"]["suggestions"].as_array().unwrap().len(), 3, "{t}");
            let path = format!("/ai/tasks/{}/apply", t["id"].as_str().unwrap());
            (p, s.ok("POST", &path, json!({"suggestions": chosen})).await)
        }
    };
    // Suggestions that build on each other can be applied together.
    let (p, done) = suggested(json!([0, 1, 2])).await;
    assert!(done.as_array().unwrap().iter().all(|r| r["applied"] == true), "{done}");
    assert!(s.clips(&p, "video").await.iter().any(|c| c["transform"]["scale"] != 1.0));

    let (p, _) = suggested(json!([0])).await;
    let clips = s.clips(&p, "video").await;
    assert!(
        clips.len() > 8 && clips.iter().all(|c| c["transform"]["scale"] == 1.0),
        "only the first was applied"
    );
    let versions = s.get(&format!("/projects/{p}/revisions")).await;
    let labels: Vec<&str> =
        versions.as_array().unwrap().iter().map(|r| r["label"].as_str().unwrap()).collect();
    assert!(labels.contains(&"Niet toegepast: Ingezoomd op afwisselende clips"), "{labels:?}");
    let style = s.export(&p).await;
    let refused = [
        "Geen effecten, tenzij erom is gevraagd.",
        "Harde knippen, geen overgangen.",
        "Niet inzoomen op clips.",
    ];
    assert_eq!(texts(&style["noticed"]), refused);
    // Undo goes back to before the suggestions, not to one that was never chosen.
    s.ok("POST", &format!("/projects/{p}/undo"), json!({})).await;
    assert_eq!(s.clips(&p, "video").await.len(), 1);
}

/// Cutline's own model, played by a script that answers like it.
#[cfg(unix)]
#[tokio::test]
async fn the_own_model_cleans_up_without_any_provider() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("own-model");
    let program = dir.join("llama-server");
    std::fs::write(
        &program,
        r#"#!/usr/bin/env python3
import http.server, json, sys
port = int(sys.argv[sys.argv.index("--port") + 1])
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def reply(self, d):
        b = json.dumps(d).encode(); self.send_response(200); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_GET(self): self.reply({})
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        rules, q = body["messages"][0]["content"], body["messages"][1]["content"]
        trained = body["lora"][0]["scale"] == 1
        if "response_format" in body:
            assert not trained
            a = {"about": "the funny parts", "captions": "bold" if "ondertitel" in q else None, "vertical": None, "effects": None, "zoom": None, "remove_silences": None}
            return self.reply({"choices": [{"message": {"content": json.dumps(a)}}]})
        if "highlight video" in rules:
            assert not trained and "the funny parts" in rules
            a = " ".join(l.split()[0] + ":" + ("9" if any(f"zin{i}." in l for i in (5, 6, 7, 8)) else "1") for l in q.splitlines())
            return self.reply({"choices": [{"message": {"content": a}}]})
        assert trained
        gone = [l.split()[0] for l in q.splitlines() if "zin1." in l or "zin2." in l or "zin7." in l]
        self.reply({"choices": [{"message": {"content": ", ".join(gone) or "none"}}]})
http.server.HTTPServer(("127.0.0.1", port), H).serve_forever()
"#,
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let lesson = dir.join("lesson.gguf");
    std::fs::write(&lesson, "x").unwrap();
    let cfg = Config {
        llama: Some(program),
        editor: Some(lesson.clone()),
        editor_base: Some(lesson),
        ..Default::default()
    };
    let s = Server::with("own", cfg).await;
    let media = s.media().await;
    let p = s.project("Stream", &media).await;
    let run = || async {
        s.wait(&s.ok("POST", &format!("/projects/{p}/tools/clean_recording"), json!({})).await).await
    };
    // The timeline is still empty: the whole recording is used.
    let t = run().await;
    assert_eq!(t["status"], "completed", "{t}");
    let text = t["result"]["text"].as_str().unwrap();
    assert!(
        text.contains("2 stukken weggehaald") && text.contains("zin2.") && text.contains("zin7."),
        "{text}"
    );
    let num = |v: &Value| v.as_f64().unwrap();
    let parts: Vec<(f64, f64)> = s
        .clips(&p, "video")
        .await
        .iter()
        .map(|c| (num(&c["content"]["source_in"]), num(&c["content"]["source_in"]) + num(&c["duration"])))
        .collect();
    assert_eq!(parts.len(), 3, "{parts:?}");
    for (i, (from, to)) in sentences().into_iter().enumerate() {
        let whole = parts.iter().any(|x| x.0 <= from + 0.06 && x.1 >= to - 0.06);
        let touched = parts.iter().any(|x| x.0 < to - 0.1 && x.1 > from + 0.1);
        assert_eq!(
            (whole, touched),
            if [1, 2, 7].contains(&i) { (false, false) } else { (true, true) },
            "{i}"
        );
    }
    // Everything can be undone at once, and nothing is left to do the second time.
    let again = run().await;
    assert!(again["result"]["text"].as_str().unwrap().contains("niets om weg te halen"), "{again}");
    assert_eq!(s.get("/providers").await, json!([]));

    // Asked in the chat, with a length: the best part, without the slip in it.
    let p = s.project("Opdracht", &media).await;
    let ask = |prompt: &'static str, profile: Value| {
        let (s, p) = (&s, &p);
        async move {
            let task = json!({"project_id": p, "prompt": prompt, "local": true, "profile_id": profile});
            s.wait(&s.ok("POST", "/ai/tasks", task).await).await
        }
    };
    let t = ask(
        "Maak hier een video van 14 seconden van met de grappige stukken, met ondertiteling",
        Value::Null,
    )
    .await;
    assert_eq!(t["status"], "completed", "{t}");
    let length = s.clips(&p, "video").await.iter().map(|c| num(&c["duration"])).sum::<f64>();
    assert!((7.0..18.0).contains(&length), "{length}");
    for c in s.clips(&p, "video").await {
        let from = num(&c["content"]["source_in"]);
        let (good, slip) = (sentences()[5].0 - 1.5..sentences()[8].1 + 1.5, sentences()[7]);
        assert!(good.contains(&from) && good.contains(&(from + num(&c["duration"]))), "{c}");
        assert!(from + num(&c["duration"]) <= slip.0 + 0.1 || from >= slip.1 - 0.1, "the slip is gone: {c}");
    }
    assert!(!s.clips(&p, "subtitle").await.is_empty());
    let chat = s.get(&format!("/projects/{p}/messages")).await;
    let last = chat.as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["kind"], "assistant");
    assert!(last["content"]["text"].as_str().unwrap().contains("De video is klaar"), "{last}");
    // The profile gives the shape and a length; without any length only the noise goes.
    let t = ask("Maak er iets moois van", json!("tiktok")).await;
    assert_eq!(t["status"], "completed", "{t}");
    let settings = s.get(&format!("/projects/{p}")).await["timeline"]["settings"].clone();
    assert_eq!((&settings["width"], &settings["height"]), (&json!(1080), &json!(1920)));
    let t = ask("Maak er iets moois van", Value::Null).await;
    assert!(t["result"]["text"].as_str().unwrap().contains("hoelang de video moet worden"), "{t}");

    // An installation without it says so, and another AI never gets to see it.
    let plain = Server::new("without-own").await;
    let media = plain.media().await;
    let p = plain.project("Leeg", &media).await;
    let t =
        plain.wait(&plain.ok("POST", &format!("/projects/{p}/tools/clean_recording"), json!({})).await).await;
    assert!(t["error"].as_str().unwrap().contains("niet in deze installatie"), "{t}");
    let (url, seen) = model(vec![]).await;
    plain.use_model(&url).await;
    plain.assign(&p, "Kijk even").await;
    assert!(!seen.lock().unwrap()[0].to_string().contains("clean_recording"));
}
