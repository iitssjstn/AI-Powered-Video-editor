//! Persistent background work. Tasks survive restarts: anything that was running is queued
//! again and continues from its cached intermediate results.

use crate::api::{Api, Binary, Empty, Scope};
use crate::auth::Auth;
use crate::error::{bad, conflict, missing, Result};
use crate::media::{self, AnalyzeRequest, Stage, Transcript};
use crate::settings::{self, Purpose};
use crate::{agent, new_id, now, projects, style, tools, webhooks, worker, App};
use axum::extract::{Path, Query, Request, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Json;
use base64::{engine::general_purpose::STANDARD, Engine};
use cutline_ai::{Message, Part};
use cutline_core::{MediaKind, Timeline, Word};
use cutline_media::proc::{Cancelled, Ctl};
use cutline_media::render::{render, ExportSettings, RenderRequest};
use cutline_media::{analyze, audio, derive, highlights, Source};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as Db;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum Kind {
    Import,
    Analyze,
    Ai,
    Tool,
    Render,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Running,
    /// An AI plan or suggestion waits for the user.
    WaitingApproval,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, JsonSchema, sqlx::FromRow)]
pub struct Task {
    pub id: String,
    #[serde(skip)]
    pub user_id: String,
    pub project_id: Option<String>,
    pub media_id: Option<String>,
    pub kind: Kind,
    pub status: Status,
    /// 0-1.
    pub progress: f64,
    pub message: String,
    #[schemars(with = "Value")]
    pub params: Db<Value>,
    #[serde(skip)]
    #[schemars(skip)]
    pub state: Option<Db<Value>>,
    #[schemars(with = "Option<Value>")]
    pub result: Option<Db<Value>>,
    pub error: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

#[derive(Default)]
pub struct Queue {
    wake: Notify,
    cancel: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

/// Given to running work: cancellation, progress and identity.
#[derive(Clone)]
pub struct Handle {
    pub app: App,
    pub task: Arc<Task>,
    pub ctl: Ctl,
    status: Arc<Mutex<(f64, String)>>,
}

impl Handle {
    pub fn message(&self, m: impl Into<String>) {
        self.status.lock().unwrap().1 = m.into();
    }
    pub fn progress(&self, p: f64) {
        self.status.lock().unwrap().0 = p;
    }
    pub fn cancelled(&self) -> bool {
        self.ctl.cancel.load(Ordering::Relaxed)
    }
    /// The same work, but showing how far it is and how long it will still take.
    pub fn timed(&self, what: String) -> Handle {
        let (ctl, status) = (self.ctl.clone(), self.status.clone());
        self.message(what.clone());
        // Counts from the first sign of progress: loading a model says nothing about the speed.
        let first: std::sync::OnceLock<(f64, std::time::Instant)> = Default::default();
        let progress = Arc::new(move |p: f64| {
            (ctl.progress)(p);
            let (from, at) = first.get_or_init(|| (p, std::time::Instant::now()));
            let left = at.elapsed().as_secs_f64() * (1.0 - p) / (p - from).max(1e-6);
            let known = at.elapsed().as_secs_f64() > 8.0 && p - from > 0.02;
            status.lock().unwrap().1 = how_far(&what, p, known.then_some(left));
        });
        Handle { ctl: Ctl { cancel: self.ctl.cancel.clone(), progress }, ..self.clone() }
    }
    /// Runs blocking media work on its own thread.
    pub async fn blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce(Handle) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let h = self.clone();
        tokio::task::spawn_blocking(move || f(h)).await?
    }
}

/// "Spraak uitschrijven: 23%, nog ongeveer 9 min".
fn how_far(what: &str, p: f64, left: Option<f64>) -> String {
    let percent = (p * 100.0).floor().clamp(0.0, 99.0);
    match left {
        _ if percent < 1.0 => what.into(),
        None => format!("{what}: {percent}%"),
        Some(l) if l < 60.0 => format!("{what}: {percent}%, nog minder dan een minuut"),
        Some(l) => format!("{what}: {percent}%, nog ongeveer {} min", (l / 60.0).ceil()),
    }
}

#[test]
fn progress_is_readable() {
    assert_eq!(how_far("Spraak", 0.004, None), "Spraak");
    assert_eq!(how_far("Spraak", 0.02, None), "Spraak: 2%");
    assert_eq!(how_far("Spraak", 0.25, Some(530.0)), "Spraak: 25%, nog ongeveer 9 min");
    assert_eq!(how_far("Spraak", 0.99, Some(2.0)), "Spraak: 99%, nog minder dan een minuut");
}

pub enum Done {
    Completed(Value),
    /// Paused until the user responds; `state` is restored when the task continues.
    Waiting {
        result: Value,
        state: Value,
    },
}

pub async fn load(app: &App, user: &str, id: &str) -> Result<Task> {
    sqlx::query_as("SELECT * FROM tasks WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(user)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| missing("taak"))
}

pub async fn create(
    app: &App,
    user: &str,
    project: Option<&str>,
    media: Option<&str>,
    kind: Kind,
    params: Value,
) -> Result<Task> {
    create_with_state(app, user, project, media, kind, params, None).await
}

pub async fn create_with_state(
    app: &App,
    user: &str,
    project: Option<&str>,
    media: Option<&str>,
    kind: Kind,
    params: Value,
    state: Option<Value>,
) -> Result<Task> {
    let id = new_id();
    sqlx::query("INSERT INTO tasks (id, user_id, project_id, media_id, kind, status, params, state, created_at) VALUES (?,?,?,?,?,'queued',?,?,?)")
        .bind(&id).bind(user).bind(project).bind(media).bind(kind).bind(Db(params)).bind(state.map(Db)).bind(now())
        .execute(&app.db)
        .await?;
    let t = load(app, user, &id).await?;
    app.emit(user, "task.updated", json!(t));
    app.queue.wake.notify_waiters();
    Ok(t)
}

/// Puts a paused, failed or cancelled task back in the queue.
pub async fn requeue(app: &App, id: &str, state: Option<Value>) -> Result<()> {
    sqlx::query("UPDATE tasks SET status = 'queued', error = NULL, finished_at = NULL, state = coalesce(?, state) WHERE id = ?")
        .bind(state.map(Db)).bind(id)
        .execute(&app.db)
        .await?;
    app.queue.wake.notify_waiters();
    Ok(())
}

pub async fn finish(
    app: &App,
    id: &str,
    status: Status,
    result: Option<Value>,
    error: Option<String>,
) -> Result<()> {
    sqlx::query("UPDATE tasks SET status = ?1, result = coalesce(?2, result), error = ?3, progress = CASE WHEN ?1 = 'completed' THEN 1 ELSE progress END, finished_at = ?4 WHERE id = ?5")
        .bind(status).bind(result.map(Db)).bind(error).bind(now()).bind(id)
        .execute(&app.db)
        .await?;
    if let Some(t) =
        sqlx::query_as::<_, Task>("SELECT * FROM tasks WHERE id = ?").bind(id).fetch_optional(&app.db).await?
    {
        app.emit(&t.user_id, "task.updated", json!(t));
        webhooks::task_event(app, &t).await?;
    }
    Ok(())
}

pub async fn start_workers(app: &App) -> Result<()> {
    // AI work is not repeated by itself: its edits up to the interruption are already saved.
    let stopped: Vec<String> =
        sqlx::query_scalar("SELECT id FROM tasks WHERE status = 'running' AND kind IN ('ai','tool')")
            .fetch_all(&app.db)
            .await?;
    for id in stopped {
        finish(
            app,
            &id,
            Status::Failed,
            None,
            Some("onderbroken doordat het programma werd afgesloten; wat al gedaan was, is bewaard".into()),
        )
        .await?;
    }
    sqlx::query("UPDATE tasks SET status = 'queued' WHERE status = 'running'").execute(&app.db).await?;
    let c = &app.cfg;
    // Separate lanes, so a long render never blocks the AI chat or imports.
    let lanes: [(&'static str, usize); 3] =
        [("'import','analyze'", c.media_jobs), ("'ai','tool'", 4), ("'render'", c.render_jobs)];
    for (kinds, n) in lanes {
        for _ in 0..n.max(1) {
            let app = app.clone();
            tokio::spawn(async move {
                loop {
                    let wake = app.queue.wake.notified();
                    match claim(&app, kinds).await {
                        Ok(Some(t)) => run(&app, t).await,
                        Ok(None) => {
                            let _ = tokio::time::timeout(Duration::from_secs(5), wake).await;
                        }
                        Err(e) => {
                            tracing::error!("queue: {e}");
                            tokio::time::sleep(Duration::from_secs(5)).await;
                        }
                    }
                }
            });
        }
    }
    Ok(())
}

async fn claim(app: &App, kinds: &str) -> Result<Option<Task>> {
    Ok(sqlx::query_as(&format!(
        "UPDATE tasks SET status = 'running', started_at = coalesce(started_at, ?) WHERE id =
         (SELECT id FROM tasks WHERE status = 'queued' AND kind IN ({kinds}) ORDER BY created_at LIMIT 1) RETURNING *"
    ))
    .bind(now())
    .fetch_optional(&app.db)
    .await?)
}

async fn run(app: &App, task: Task) {
    let cancel = Arc::new(AtomicBool::new(false));
    app.queue.cancel.lock().unwrap().insert(task.id.clone(), cancel.clone());
    let status = Arc::new(Mutex::new((0.0, String::new())));
    let sink = status.clone();
    let ctl = Ctl { cancel, progress: Arc::new(move |p| sink.lock().unwrap().0 = p) };
    let h = Handle { app: app.clone(), task: Arc::new(task), ctl, status: status.clone() };
    app.emit(&h.task.user_id, "task.updated", json!(*h.task));

    let work = tokio::spawn({
        let h = h.clone();
        async move { execute(&h).await }
    });
    let mut last = (0.0, String::new());
    let mut tick = tokio::time::interval(Duration::from_millis(400));
    let aborter = work.abort_handle();
    tokio::pin!(work);
    let mut cancelled_for = 0;
    let result = loop {
        tokio::select! {
            r = &mut work => break r,
            _ = tick.tick() => {
                let s = status.lock().unwrap().clone();
                if s != last {
                    last = s.clone();
                    let _ = sqlx::query("UPDATE tasks SET progress = ?, message = ? WHERE id = ?").bind(s.0).bind(&s.1).bind(&h.task.id).execute(&app.db).await;
                    let mut t = (*h.task).clone();
                    (t.progress, t.message) = s;
                    app.emit(&h.task.user_id, "task.updated", json!(t));
                }
                if h.cancelled() {
                    // Work normally stops by itself; do not wait forever for a stuck request.
                    cancelled_for += 1;
                    if cancelled_for > 25 {
                        aborter.abort();
                    }
                }
            }
        }
    };
    app.queue.cancel.lock().unwrap().remove(&h.task.id);
    let id = &h.task.id;
    let stored = match result {
        Ok(Ok(Done::Completed(v))) => finish(app, id, Status::Completed, Some(v), None).await,
        Ok(Ok(Done::Waiting { result, state })) => {
            let _ = sqlx::query("UPDATE tasks SET state = ? WHERE id = ?")
                .bind(Db(state))
                .bind(id)
                .execute(&app.db)
                .await;
            finish(app, id, Status::WaitingApproval, Some(result), None).await
        }
        _ if h.cancelled() => finish(app, id, Status::Cancelled, None, None).await,
        Ok(Err(e)) => {
            tracing::warn!("task {id} failed: {e:#}");
            if h.task.kind == Kind::Import {
                let _ = sqlx::query("UPDATE media SET status = 'failed', error = ? WHERE id = ?")
                    .bind(format!("{e:#}"))
                    .bind(&h.task.media_id)
                    .execute(&app.db)
                    .await;
            }
            finish(app, id, Status::Failed, None, Some(format!("{e:#}"))).await
        }
        Err(e) => finish(app, id, Status::Failed, None, Some(format!("onverwachte fout: {e}"))).await,
    };
    if let Err(e) = stored {
        tracing::error!("task {id}: {e}");
    }
}

async fn execute(h: &Handle) -> anyhow::Result<Done> {
    match h.task.kind {
        Kind::Import => import(h).await,
        Kind::Analyze => {
            let r: AnalyzeRequest = serde_json::from_value(h.task.params.0.clone())?;
            Ok(Done::Completed(analyze_all(h, &r).await?))
        }
        Kind::Render => export(h).await,
        Kind::Ai => agent::run(h).await,
        Kind::Tool => tools::run_task(h).await,
    }
}

async fn import(h: &Handle) -> anyhow::Result<Done> {
    let m = media::by_id(&h.app, &h.task.user_id, h.task.media_id.as_deref().unwrap_or("")).await?;
    h.message("Voorbeeldversie maken");
    let id = m.id.clone();
    let (strip, sound) = h.blocking(move |h| media::prepare(&h.app, &m, &h.ctl)).await?;
    if let Some(a) = sound {
        media::save_analysis(&h.app, &id, "audio", "1", &a).await?;
    }
    sqlx::query("UPDATE media SET status = 'ready', error = NULL, filmstrip = ? WHERE id = ?")
        .bind(strip.map(Db))
        .bind(&id)
        .execute(&h.app.db)
        .await?;
    h.app.emit(&h.task.user_id, "media.updated", json!({"media_id": id}));
    Ok(Done::Completed(json!({"media_id": id})))
}

/// Waits until imports of these files are done, since analysis reads the proxy.
async fn wait_ready(h: &Handle, id: &str) -> anyhow::Result<media::Media> {
    loop {
        let m = media::by_id(&h.app, &h.task.user_id, id).await?;
        match m.status.as_str() {
            "ready" => return Ok(m),
            "failed" => {
                anyhow::bail!("'{}' kon niet worden geïmporteerd: {}", m.name, m.error.unwrap_or_default())
            }
            _ => {
                h.message(format!("Wachten op import van {}", m.name));
                h.ctl.check()?;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}

/// Runs the requested stages and reports per stage what happened. A missing optional
/// component makes that stage "unavailable" and does not fail the others.
pub async fn analyze_all(h: &Handle, r: &AnalyzeRequest) -> anyhow::Result<Value> {
    use Stage::*;
    let stages = r.stages.clone().unwrap_or_else(|| vec![Visual, Transcript, Detect, Speakers]);
    let total = (r.media_ids.len() * stages.len()).max(1) as f64;
    let mut out = serde_json::Map::new();
    let mut n = 0.0;
    for id in &r.media_ids {
        let m = wait_ready(h, id).await?;
        let mut report = serde_json::Map::new();
        for s in &stages {
            h.ctl.check()?;
            let part = Handle { ctl: h.ctl.part(n / total, (n + 1.0) / total), ..h.clone() };
            let status = match stage(&part, &m, *s, r).await {
                Ok(s) => json!(s),
                Err(e) if e.is::<Cancelled>() || h.cancelled() => return Err(e),
                Err(e) => json!(format!("niet beschikbaar: {e:#}")),
            };
            report.insert(json!(s).as_str().unwrap_or("").into(), status);
            n += 1.0;
            h.progress(n / total);
        }
        h.app.emit(&h.task.user_id, "media.updated", json!({"media_id": id}));
        out.insert(id.clone(), Value::Object(report));
    }
    Ok(Value::Object(out))
}

async fn stage(h: &Handle, m: &media::Media, s: Stage, r: &AnalyzeRequest) -> anyhow::Result<&'static str> {
    let app = &h.app;
    let user = &h.task.user_id;
    let info = m.probe.info.clone();
    let cached = |kind: &'static str, variant: String| {
        let (app, id, force) = (app.clone(), m.id.clone(), r.force);
        async move { Ok::<_, anyhow::Error>(!force && media::has_analysis(&app, &id, kind, &variant).await?) }
    };
    let proxy = m.derived(app, "proxy.mp4");
    match s {
        Stage::Visual => {
            if info.kind != MediaKind::Video {
                return Ok("not_applicable");
            }
            if cached("visual", "1".into()).await? {
                return Ok("cached");
            }
            let h = &h.timed("Beeld analyseren".into());
            let fps = m.probe.fps;
            let v = h
                .blocking(move |h| analyze::visual(&h.app.ffmpeg, &proxy, info.duration, fps, &h.ctl))
                .await?;
            media::save_analysis(app, &m.id, "visual", "1", &v).await?;
        }
        Stage::Transcript => {
            if !info.has_audio {
                return Ok("not_applicable");
            }
            let prefs = settings::load(app, user).await?;
            let language = r.language.clone().unwrap_or_default();
            if !r.force && media::has_analysis(app, &m.id, "transcript", "manual").await? {
                return Ok("cached");
            }
            h.message(format!("Spraak uitschrijven: {}", m.name));
            // A chosen provider goes first, when the privacy settings allow it. Whatever stands in
            // the way there, speech recognition on this computer still works.
            let external = settings::model(app, user, Purpose::Transcription, false).await.ok().flatten();
            let mut found = None;
            let external = external.filter(|e| e.client.kind.transcribes());
            if let Some(e) = external.filter(|e| e.local || e.privacy.audio) {
                let variant = format!("{}:{language}", e.client.model);
                if cached("transcript", variant.clone()).await? {
                    return Ok("cached");
                }
                match transcribe_remote(h, m, &e, &language).await {
                    Ok(t) => found = Some((variant, t)),
                    Err(_) if h.cancelled() => anyhow::bail!(Cancelled),
                    Err(error) => {
                        tracing::warn!("transcription with {} failed: {error:#}", e.client.model);
                    }
                }
            }
            let (variant, t) = match found {
                Some(x) => x,
                None => {
                    let variant = format!("whisper-{}:{language}", prefs.whisper_model);
                    if cached("transcript", variant.clone()).await? {
                        return Ok("cached");
                    }
                    (variant, transcribe_here(h, m, &prefs.whisper_model, &language).await?)
                }
            };
            media::save_analysis(app, &m.id, "transcript", &variant, &t).await?;
            let repeats = highlights::speech_repeats(&t.words);
            media::save_analysis(app, &m.id, "speech_repeats", &variant, &repeats).await?;
        }
        Stage::Detect => {
            if info.kind != MediaKind::Video {
                return Ok("not_applicable");
            }
            if cached("detect", "1".into()).await? {
                return Ok("cached");
            }
            let h = &h.timed("Personen en objecten zoeken".into());
            let k = 640.0 / info.width.max(info.height) as f64;
            // Long recordings are sampled less often to keep the work bounded.
            let fps = (3600.0 / info.duration).clamp(0.25, 2.0);
            let args = [
                "detect".to_string(),
                "--input".into(),
                proxy.to_string_lossy().into(),
                "--width".into(),
                ((info.width as f64 * k) as u32).max(16).to_string(),
                "--height".into(),
                ((info.height as f64 * k) as u32).max(16).to_string(),
                "--fps".into(),
                format!("{fps:.3}"),
                "--duration".into(),
                info.duration.to_string(),
            ];
            let v = h.blocking(move |h| worker::run(&h.app, &args, &h.ctl)).await?;
            media::save_analysis(app, &m.id, "detect", "1", &v).await?;
        }
        Stage::Speakers => {
            if !info.has_audio {
                return Ok("not_applicable");
            }
            let variant = format!("{}", r.speakers.unwrap_or(0));
            if cached("speakers", variant.clone()).await? {
                return Ok("cached");
            }
            let words = media::words(app, &m.id).await?;
            anyhow::ensure!(!words.is_empty(), "van dit bestand is geen transcript");
            h.message(format!("Sprekers onderscheiden: {}", m.name));
            let file = app.cfg.dir("tmp").join(format!("{}-words.json", new_id()));
            std::fs::write(&file, serde_json::to_vec(&words)?)?;
            let args = [
                "diarize",
                "--input",
                &proxy.to_string_lossy(),
                "--words",
                &file.to_string_lossy(),
                "--speakers",
                &variant,
            ]
            .map(String::from);
            let v = h.blocking(move |h| worker::run(&h.app, &args, &h.ctl)).await;
            std::fs::remove_file(file).ok();
            media::save_analysis(app, &m.id, "speakers", &variant, &v?).await?;
        }
        Stage::Descriptions => {
            if info.kind == MediaKind::Audio {
                return Ok("not_applicable");
            }
            let ai = settings::model(app, user, Purpose::VideoAnalysis, true)
                .await?
                .ok_or_else(|| anyhow::anyhow!("er is geen AI-model gekozen voor videoanalyse"))?;
            anyhow::ensure!(
                ai.local || ai.privacy.frames,
                "beelden naar deze provider sturen staat uit in de privacy-instellingen"
            );
            if cached("descriptions", ai.client.model.clone()).await? {
                return Ok("cached");
            }
            h.message(format!("Scènes beschrijven: {}", m.name));
            let visual: Option<analyze::VisualAnalysis> = media::analysis(app, &m.id, "visual").await?;
            let mut scenes: Vec<(f64, f64)> =
                visual.map(|v| v.scenes.iter().map(|s| (s.start, s.end)).collect()).unwrap_or_default();
            if scenes.is_empty() {
                scenes.push((0.0, info.duration));
            }
            // Long takes get several looks; the total stays limited to control cost.
            let mut spans: Vec<(f64, f64)> = scenes
                .iter()
                .flat_map(|(a, b)| {
                    let n = ((b - a) / 30.0).ceil().max(1.0) as usize;
                    (0..n).map(move |i| {
                        (a + (b - a) * i as f64 / n as f64, a + (b - a) * (i + 1) as f64 / n as f64)
                    })
                })
                .collect();
            if spans.len() > 64 {
                let k = spans.len() as f64 / 64.0;
                spans = (0..64).map(|i| spans[(i as f64 * k) as usize]).collect();
            }
            let mut all = vec![];
            for (i, group) in spans.chunks(8).enumerate() {
                h.ctl.check()?;
                let times: Vec<f64> = group.iter().map(|s| (s.0 + s.1) / 2.0).collect();
                let mut parts = vec![Part::Text { text: format!(
                    "These {} frames come from one recording, in order. Describe each in one short sentence: who or what is visible, what happens, and the framing. Reply with only a JSON array of strings, one per frame.", times.len()) }];
                parts.extend(stills(h, m, times, 512).await?.into_iter().map(|data| Part::Image { data }));
                let v = ask_json(h, &ai, vec![Message::User { parts }]).await?;
                for (s, d) in group.iter().zip(v.as_array().into_iter().flatten()) {
                    all.push(json!({"start": s.0, "end": s.1, "text": d}));
                }
                (h.ctl.progress)((i + 1) as f64 * 8.0 / spans.len() as f64);
            }
            media::save_analysis(app, &m.id, "descriptions", &ai.client.model, &all).await?;
        }
        Stage::Moments => {
            let words = media::words(app, &m.id).await?;
            anyhow::ensure!(!words.is_empty(), "van dit bestand is geen transcript");
            let ai = settings::model(app, user, Purpose::AudioAnalysis, true)
                .await?
                .ok_or_else(|| anyhow::anyhow!("er is geen AI-model gekozen voor audioanalyse"))?;
            anyhow::ensure!(
                ai.local || ai.privacy.transcripts,
                "transcripts naar deze provider sturen staat uit in de privacy-instellingen"
            );
            if cached("moments", ai.client.model.clone()).await? {
                return Ok("cached");
            }
            h.message(format!("Belangrijke momenten zoeken: {}", m.name));
            let lines = tools::transcript_lines(&words, None);
            let mut all = vec![];
            let chunks: Vec<&[String]> = lines.chunks(400).collect();
            for (i, c) in chunks.iter().enumerate() {
                h.ctl.check()?;
                let prompt = format!(
                    "Below is part of a transcript with times in seconds. Select the moments that matter most to a viewer: key statements, funny or emotional parts, questions with strong answers. Reply with only a JSON array of objects {{\"start\":number,\"end\":number,\"title\":string,\"reason\":string,\"score\":0-1}}, at most 12. Use the language of the transcript for the title.\n\n{}",
                    c.join("\n")
                );
                let v = ask_json(h, &ai, vec![Message::user(prompt)]).await?;
                all.extend(
                    v.as_array()
                        .into_iter()
                        .flatten()
                        .filter(|x| {
                            x["start"]
                                .as_f64()
                                .zip(x["end"].as_f64())
                                .is_some_and(|(a, b)| a >= 0.0 && b > a && b <= info.duration + 1.0)
                        })
                        .cloned(),
                );
                (h.ctl.progress)((i + 1) as f64 / chunks.len() as f64);
            }
            media::save_analysis(app, &m.id, "moments", &ai.client.model, &all).await?;
        }
    }
    Ok("done")
}

/// Base64 JPEGs of source moments.
pub async fn stills(h: &Handle, m: &media::Media, times: Vec<f64>, max: u32) -> anyhow::Result<Vec<String>> {
    let proxy = m.derived(&h.app, "proxy.mp4");
    let mut src = m.source(&h.app);
    if m.probe.info.kind == MediaKind::Video && proxy.exists() {
        // The proxy seeks much faster and is already SDR.
        let mut probe = src.probe.clone();
        probe.hdr = false;
        probe.color_matrix = "bt709".into();
        src = Source { path: proxy, probe };
    }
    h.blocking(move |h| {
        times.iter().map(|t| Ok(STANDARD.encode(derive::still_at(&h.app.ffmpeg, &src, *t, max)?))).collect()
    })
    .await
}

/// Asks a model for JSON and retries once with the parse error.
pub async fn ask_json(h: &Handle, ai: &settings::Model, mut messages: Vec<Message>) -> anyhow::Result<Value> {
    for attempt in 0..2 {
        let req = cutline_ai::Request { messages: messages.clone(), max_tokens: 8000, ..Default::default() };
        let r = ai.client.chat(&req).await?;
        settings::record_usage(&h.app, &h.task.user_id, Some(&h.task.id), ai, &r.usage).await;
        let text = &r.text;
        let open = text.find(['[', '{']);
        let close = text.rfind([']', '}']);
        if let (Some(a), Some(b)) = (open, close) {
            if let Some(v) = text.get(a..=b).and_then(|s| serde_json::from_str(s).ok()) {
                return Ok(v);
            }
        }
        if attempt == 0 {
            messages.push(Message::Assistant { text: r.text.clone(), calls: vec![], native: Some(r.native) });
            messages.push(Message::user("That was not valid JSON. Reply again with only the JSON."));
        }
    }
    anyhow::bail!("het AI-model gaf geen bruikbaar antwoord")
}

/// Speech to text on this computer.
async fn transcribe_here(
    h: &Handle,
    m: &media::Media,
    model: &str,
    language: &str,
) -> anyhow::Result<Transcript> {
    let proxy = m.derived(&h.app, "proxy.mp4");
    let input = proxy.to_string_lossy();
    let args = ["transcribe", "--input", &input, "--model", model, "--language", language].map(String::from);
    let h = h.timed("Spraak uitschrijven op deze computer".into());
    if !worker::has_whisper(&h.app, model) {
        h.message(format!("Spraakmodel “{model}” downloaden (eenmalig)"));
    }
    let v = h.blocking(move |h| worker::run(&h.app, &args, &h.ctl)).await?;
    let word = |w: &Value| {
        Some(Word { text: w["text"].as_str()?.into(), start: w["start"].as_f64()?, end: w["end"].as_f64()? })
    };
    Ok(Transcript {
        language: v["language"].as_str().unwrap_or("").into(),
        model: model.into(),
        words: v["words"].as_array().into_iter().flatten().filter_map(word).collect(),
    })
}

async fn transcribe_remote(
    h: &Handle,
    m: &media::Media,
    ai: &settings::Model,
    language: &str,
) -> anyhow::Result<Transcript> {
    const PART: f64 = 1500.0;
    let total = m.probe.info.duration;
    let sound: Option<analyze::AudioAnalysis> = media::analysis(&h.app, &m.id, "audio").await?;
    let mut out = Transcript { model: ai.client.model.clone(), ..Default::default() };
    let mut from = 0.0;
    while from < total - 0.1 {
        h.ctl.check()?;
        // Cut in a pause, so no word is lost at a boundary.
        let ideal = from + PART;
        let to = if ideal >= total {
            total
        } else {
            let near = sound
                .iter()
                .flat_map(|a| &a.silences)
                .map(|s| (s.start + s.end) / 2.0)
                .filter(|t| (t - ideal).abs() < 60.0);
            near.min_by(|a, b| (a - ideal).abs().total_cmp(&(b - ideal).abs())).unwrap_or(ideal)
        };
        let proxy = m.derived(&h.app, "proxy.mp4");
        let mp3 = h
            .blocking(move |h| {
                let mut c = h.app.ffmpeg.command();
                c.args(["-ss", &from.to_string(), "-t", &(to - from).to_string(), "-i"]).arg(proxy);
                c.args([
                    "-vn",
                    "-ac",
                    "1",
                    "-ar",
                    "16000",
                    "-c:a",
                    "libmp3lame",
                    "-b:a",
                    "64k",
                    "-f",
                    "mp3",
                    "pipe:1",
                ]);
                let mut b = vec![];
                h.app.ffmpeg.stream(
                    c,
                    1 << 16,
                    &Ctl { cancel: h.ctl.cancel.clone(), ..Default::default() },
                    |x| b.extend_from_slice(x),
                )?;
                Ok(b)
            })
            .await?;
        let (lang, words) = ai.client.transcribe(mp3, Some(language).filter(|l| !l.is_empty())).await?;
        out.language = lang;
        out.words.extend(words.into_iter().map(|(text, a, b)| Word {
            text,
            start: a + from,
            end: b.max(a) + from,
        }));
        from = to;
        (h.ctl.progress)(from / total);
    }
    Ok(out)
}

// --- export ------------------------------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderBody {
    #[serde(default)]
    pub settings: ExportSettings,
}

pub async fn start_render(app: &App, user: &str, project: &str, s: ExportSettings) -> Result<Task> {
    s.validate().map_err(|e| bad(e.to_string()))?;
    let p = projects::load(app, user, project).await?;
    if p.duration <= 0.0 {
        return Err(bad("de tijdlijn is leeg"));
    }
    // The export shows the project as it is now, even when editing continues.
    let state = json!({"timeline": p.timeline, "revision": p.revision});
    create_with_state(
        app,
        user,
        Some(project),
        None,
        Kind::Render,
        json!({"settings": s, "name": p.name}),
        Some(state),
    )
    .await
}

/// Makes sure every cleaned-up audio variant used on the timeline exists.
pub async fn processed_for(app: &App, project: &str, t: &Timeline) -> Result<audio::Processed> {
    let list = media::of_project(app, project).await?;
    let mut out = audio::Processed::new();
    for (_, c) in t.clips() {
        let p = &c.audio.processing;
        let Some(m) = c.media_id().and_then(|id| list.iter().find(|m| m.uuid() == id)) else { continue };
        if p.is_active() && !c.audio.muted && m.probe.info.has_audio {
            let key = (m.uuid(), audio::processing_key(p));
            if let std::collections::hash_map::Entry::Vacant(e) = out.entry(key) {
                e.insert(media::processed_audio(app, m, p).await?);
            }
        }
    }
    Ok(out)
}

/// Frees the disk space of an export, finished or not.
pub fn remove_files(app: &App, id: &str) {
    std::fs::remove_dir_all(render_dir(app, id)).ok();
}

fn render_dir(app: &App, id: &str) -> PathBuf {
    app.cfg.dir("renders").join(id)
}

async fn export(h: &Handle) -> anyhow::Result<Done> {
    let settings: ExportSettings = serde_json::from_value(h.task.params["settings"].clone())?;
    let state =
        h.task.state.as_ref().ok_or_else(|| anyhow::anyhow!("de gegevens van deze export ontbreken"))?;
    let timeline: Timeline = serde_json::from_value(state["timeline"].clone())?;
    let project = h.task.project_id.clone().unwrap_or_default();
    h.message("Audio voorbereiden");
    let processed = processed_for(&h.app, &project, &timeline).await?;
    let sources = media::sources(&h.app, &project).await?;
    let caps = h.app.caps().await;
    let dir = render_dir(&h.app, &h.task.id);
    let file = format!("export.{}", settings.container.extension());
    h.message("Renderen");
    let out = dir.join(&file);
    let report = h
        .blocking(move |h| {
            std::fs::create_dir_all(&dir)?;
            let work = dir.join("work");
            let r = render(
                &RenderRequest {
                    tools: &h.app.ffmpeg,
                    caps: &caps,
                    timeline: &timeline,
                    sources: &sources,
                    processed: &processed,
                    settings: &settings,
                    work: &work,
                    out: &out,
                    parallel: h.app.cfg.render_parallel,
                },
                &h.ctl,
            )?;
            std::fs::remove_dir_all(work).ok();
            Ok(r)
        })
        .await?;
    Ok(Done::Completed(json!({"file": file, "report": report})))
}

fn output(app: &App, t: &Task) -> Result<(PathBuf, String)> {
    let file = t
        .result
        .as_ref()
        .and_then(|r| r["file"].as_str())
        .filter(|_| t.kind == Kind::Render)
        .ok_or_else(|| missing("export"))?;
    let ext = file.rsplit('.').next().unwrap_or("mp4");
    let name = format!("{}.{ext}", media::safe_name(t.params["name"].as_str().unwrap_or("export")));
    Ok((render_dir(app, &t.id).join(file), name))
}

// --- routes ------------------------------------------------------------------------------------

/// Exporting a video, or fetching one the AI exported, means the user is happy with it.
fn approved(app: &App, a: &Auth, t: &Task) {
    let revision = t.state.as_ref().and_then(|s| s["revision"].as_i64());
    if let (false, Some(project), Some(revision)) = (a.via_key, &t.project_id, revision) {
        style::learn_later(app, &a.user_id, project, revision, t.created_at);
    }
}

async fn post_render(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Json(b): Json<RenderBody>,
) -> Result<Json<Task>> {
    let t = start_render(&app, &a.user_id, &id, b.settings).await?;
    approved(&app, &a, &t);
    Ok(Json(t))
}
async fn list(
    State(app): State<App>,
    a: Auth,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Vec<Task>>> {
    Ok(Json(
        sqlx::query_as("SELECT * FROM tasks WHERE user_id = ?1 AND (?2 IS NULL OR project_id = ?2) AND (?3 IS NULL OR status = ?3) ORDER BY created_at DESC LIMIT 100")
            .bind(&a.user_id).bind(q.get("project_id")).bind(q.get("status"))
            .fetch_all(&app.db)
            .await?,
    ))
}
async fn one(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Task>> {
    Ok(Json(load(&app, &a.user_id, &id).await?))
}
async fn cancel(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Task>> {
    let t = load(&app, &a.user_id, &id).await?;
    let running = app.queue.cancel.lock().unwrap().get(&id).cloned();
    match (t.status, running) {
        (Status::Running, Some(flag)) => flag.store(true, Ordering::SeqCst),
        (Status::Queued | Status::WaitingApproval, _) => {
            finish(&app, &id, Status::Cancelled, None, None).await?
        }
        _ => return Err(conflict("deze taak is niet actief")),
    }
    Ok(Json(load(&app, &a.user_id, &id).await?))
}
async fn remove(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Value>> {
    let t = load(&app, &a.user_id, &id).await?;
    if matches!(t.status, Status::Queued | Status::Running) {
        return Err(conflict("stop deze taak eerst"));
    }
    sqlx::query("DELETE FROM tasks WHERE id = ?").bind(&id).execute(&app.db).await?;
    remove_files(&app, &id);
    app.emit(&a.user_id, "task.removed", json!({"id": id}));
    Ok(Json(json!({})))
}
async fn resume(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Task>> {
    let t = load(&app, &a.user_id, &id).await?;
    if !matches!(t.status, Status::Cancelled | Status::Failed) || matches!(t.kind, Kind::Ai | Kind::Tool) {
        return Err(conflict("alleen gestopte imports, analyses en exports kunnen verder gaan"));
    }
    requeue(&app, &id, None).await?;
    Ok(Json(load(&app, &a.user_id, &id).await?))
}
async fn download(State(app): State<App>, a: Auth, Path(id): Path<String>, req: Request) -> Result<Response> {
    let t = load(&app, &a.user_id, &id).await?;
    let (path, name) = output(&app, &t)?;
    approved(&app, &a, &t);
    media::serve(path, req, Some(name)).await
}
/// Saves an export through the system's dialog. Desktop app only.
async fn save(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Value>> {
    let d = app
        .desktop
        .clone()
        .filter(|_| !a.via_key)
        .ok_or_else(|| bad("dit kan alleen in het geïnstalleerde programma"))?;
    let t = load(&app, &a.user_id, &id).await?;
    let (path, name) = output(&app, &t)?;
    let saved = tokio::task::spawn_blocking(move || -> std::io::Result<bool> {
        match d.save_file(&name) {
            Some(to) => std::fs::copy(path, to).map(|_| true),
            None => Ok(false),
        }
    })
    .await
    .map_err(anyhow::Error::from)??;
    if saved {
        approved(&app, &a, &t);
    }
    Ok(Json(json!({"saved": saved})))
}
async fn task_usage(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
) -> Result<Json<Vec<settings::UsageRow>>> {
    Ok(Json(settings::usage(&app, &a.user_id, Some(&id)).await?))
}

pub fn routes(api: Api) -> Api {
    use Scope::*;
    let t = "Taken";
    api.add::<RenderBody, Task>(
        "post",
        "/projects/{id}/render",
        Render,
        "Export",
        "Exporteren",
        &[],
        post(post_render),
    )
    .add::<Empty, Vec<Task>>("get", "/tasks", Read, t, "Taken tonen", &["project_id", "status"], get(list))
    .add::<Empty, Task>("get", "/tasks/{id}", Read, t, "Status en resultaat", &[], get(one))
    .add::<Empty, Empty>(
        "delete",
        "/tasks/{id}",
        Write,
        t,
        "Taak verwijderen, met het geëxporteerde bestand",
        &[],
        axum::routing::delete(remove),
    )
    .add::<Empty, Task>("post", "/tasks/{id}/cancel", Write, t, "Annuleren", &[], post(cancel))
    .add::<Empty, Task>(
        "post",
        "/tasks/{id}/resume",
        Write,
        t,
        "Hervatten; afgeronde delen worden hergebruikt",
        &[],
        post(resume),
    )
    .add::<Empty, Vec<settings::UsageRow>>(
        "get",
        "/tasks/{id}/usage",
        Read,
        t,
        "Tokenverbruik en geschatte kosten van een opdracht",
        &[],
        get(task_usage),
    )
    .add::<Empty, Binary>(
        "get",
        "/tasks/{id}/download",
        Read,
        "Export",
        "Geëxporteerd bestand downloaden",
        &[],
        get(download),
    )
    .add::<Empty, Empty>(
        "post",
        "/tasks/{id}/save",
        Write,
        "Export",
        "Export opslaan via het systeemvenster (desktop)",
        &[],
        post(save),
    )
}
