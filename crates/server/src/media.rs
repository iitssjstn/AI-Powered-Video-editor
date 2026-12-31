use crate::api::{Api, Binary, Empty, Scope};
use crate::auth::Auth;
use crate::error::{bad, missing, Error, Result};
use crate::tasks::{self, Task};
use crate::{new_id, now, projects, App};
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::Json;
use cutline_core::{AudioProcessing, MediaKind, Word};
use cutline_media::{analyze, audio, derive, probe::Probe, proc::Ctl, Source};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as Db;
use std::collections::HashMap;
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;
use tower::ServiceExt;
use uuid::Uuid;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Media {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub path: String,
    pub linked: bool,
    pub size: i64,
    pub probe: Db<Probe>,
    pub status: String,
    pub error: Option<String>,
    pub filmstrip: Option<Db<derive::Filmstrip>>,
    pub created_at: i64,
}

/// What clients see: no storage paths.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MediaView {
    pub id: String,
    pub name: String,
    pub size: i64,
    /// processing, ready or failed.
    pub status: String,
    pub error: Option<String>,
    pub probe: Probe,
    pub filmstrip: Option<derive::Filmstrip>,
    /// Analyses that are available.
    pub analyses: Vec<String>,
    pub created_at: i64,
}

impl Media {
    pub fn uuid(&self) -> Uuid {
        self.id.parse().unwrap_or_default()
    }
    pub fn source(&self, app: &App) -> Source {
        let path =
            if self.linked { PathBuf::from(&self.path) } else { app.cfg.dir("media").join(&self.path) };
        Source { path, probe: self.probe.0.clone() }
    }
    pub fn derived(&self, app: &App, name: &str) -> PathBuf {
        app.cfg.dir("derived").join(&self.id).join(name)
    }
    fn preview_name(&self) -> &'static str {
        if self.probe.info.kind == MediaKind::Image {
            "still.png"
        } else {
            "proxy.mp4"
        }
    }
    async fn view(self, app: &App) -> Result<MediaView> {
        let analyses = sqlx::query_scalar("SELECT kind FROM analyses WHERE media_id = ? ORDER BY kind")
            .bind(&self.id)
            .fetch_all(&app.db)
            .await?;
        Ok(MediaView {
            id: self.id,
            name: self.name,
            size: self.size,
            status: self.status,
            error: self.error,
            probe: self.probe.0,
            filmstrip: self.filmstrip.map(|f| f.0),
            analyses,
            created_at: self.created_at,
        })
    }
}

const COLUMNS: &str = "id, user_id, name, path, linked, size, probe, status, error, filmstrip, created_at";

pub fn safe_name(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || " ._-".contains(c) { c } else { '_' })
        .take(120)
        .collect();
    let s = s.trim().trim_start_matches('.').to_string();
    if s.is_empty() {
        "cutline".into()
    } else {
        s
    }
}

pub async fn by_id(app: &App, user: &str, id: &str) -> Result<Media> {
    sqlx::query_as(&format!("SELECT {COLUMNS} FROM media WHERE id = ? AND user_id = ?"))
        .bind(id)
        .bind(user)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| missing("bestand"))
}

pub async fn of_project(app: &App, project: &str) -> Result<Vec<Media>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM media JOIN project_media ON media_id = id WHERE project_id = ? ORDER BY created_at"
    ))
    .bind(project)
    .fetch_all(&app.db)
    .await?)
}

pub async fn sources(app: &App, project: &str) -> Result<HashMap<Uuid, Source>> {
    Ok(of_project(app, project).await?.into_iter().map(|m| (m.uuid(), m.source(app))).collect())
}

pub async fn link(app: &App, project: &str, media: &str) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO project_media (project_id, media_id) VALUES (?,?)")
        .bind(project)
        .bind(media)
        .execute(&app.db)
        .await?;
    Ok(())
}

// --- analysis results --------------------------------------------------------------------------

pub async fn analysis<T: serde::de::DeserializeOwned>(
    app: &App,
    media: &str,
    kind: &str,
) -> Result<Option<T>> {
    let v: Option<String> = sqlx::query_scalar("SELECT result FROM analyses WHERE media_id = ? AND kind = ?")
        .bind(media)
        .bind(kind)
        .fetch_optional(&app.db)
        .await?;
    Ok(match v {
        Some(v) => Some(serde_json::from_str(&v)?),
        None => None,
    })
}

pub async fn has_analysis(app: &App, media: &str, kind: &str, variant: &str) -> Result<bool> {
    Ok(sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM analyses WHERE media_id = ? AND kind = ? AND variant = ?",
    )
    .bind(media)
    .bind(kind)
    .bind(variant)
    .fetch_one(&app.db)
    .await?
        > 0)
}

pub async fn save_analysis(
    app: &App,
    media: &str,
    kind: &str,
    variant: &str,
    result: &impl Serialize,
) -> Result<()> {
    sqlx::query(
        "INSERT OR REPLACE INTO analyses (media_id, kind, variant, result, created_at) VALUES (?,?,?,?,?)",
    )
    .bind(media)
    .bind(kind)
    .bind(variant)
    .bind(serde_json::to_string(result)?)
    .bind(now())
    .execute(&app.db)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Transcript {
    pub language: String,
    pub model: String,
    pub words: Vec<Word>,
}

pub async fn words(app: &App, media: &str) -> Result<Vec<Word>> {
    Ok(analysis::<Transcript>(app, media, "transcript").await?.unwrap_or_default().words)
}

// --- import ------------------------------------------------------------------------------------

/// A readable file that is not in the library yet.
struct Found {
    name: String,
    path: String,
    /// Used where it is, instead of copied into the media folder.
    linked: bool,
    size: u64,
    hash: String,
    probe: Probe,
}

async fn register(app: &App, user: &str, f: Found) -> Result<Media> {
    let id = new_id();
    sqlx::query("INSERT INTO media (id, user_id, name, path, linked, size, hash, probe, status, created_at) VALUES (?,?,?,?,?,?,?,?,'processing',?)")
        .bind(&id).bind(user).bind(f.name.chars().take(250).collect::<String>()).bind(f.path).bind(f.linked).bind(f.size as i64).bind(f.hash).bind(Db(f.probe)).bind(now())
        .execute(&app.db)
        .await?;
    std::fs::create_dir_all(app.cfg.dir("derived").join(&id))?;
    tasks::create(app, user, None, Some(&id), tasks::Kind::Import, json!({})).await?;
    by_id(app, user, &id).await
}

async fn duplicate(app: &App, user: &str, hash: &str) -> Result<Option<Media>> {
    Ok(sqlx::query_as(&format!("SELECT {COLUMNS} FROM media WHERE user_id = ? AND hash = ?"))
        .bind(user)
        .bind(hash)
        .fetch_optional(&app.db)
        .await?)
}

async fn probe(app: &App, path: PathBuf) -> Result<Probe> {
    let tools = app.ffmpeg.clone();
    tokio::task::spawn_blocking(move || cutline_media::probe::probe(&tools, &path))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(|e| bad(e.to_string()))
}

/// Removes the temporary file unless it was moved into place.
struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

async fn upload(
    State(app): State<App>,
    a: Auth,
    Query(q): Query<HashMap<String, String>>,
    mut form: Multipart,
) -> Result<Json<Vec<MediaView>>> {
    let project = q.get("project_id");
    if let Some(p) = project {
        projects::check_owner(&app, &a.user_id, p).await?;
    }
    let invalid =
        |e: axum::extract::multipart::MultipartError| bad(format!("uploaden is mislukt: {}", e.body_text()));
    let mut out = vec![];
    while let Some(mut field) = form.next_field().await.map_err(invalid)? {
        let Some(name) = field.file_name().map(String::from) else { continue };
        let name = name.rsplit(['/', '\\']).next().unwrap_or("media").to_string();
        let ext: String = name
            .rsplit_once('.')
            .map_or("", |e| e.1)
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(5)
            .collect();
        let file_name = format!("{}.{}", new_id(), if ext.is_empty() { "bin" } else { &ext }.to_lowercase());
        let tmp = TempFile(app.cfg.dir("tmp").join(&file_name));
        let mut file = tokio::io::BufWriter::with_capacity(1 << 20, tokio::fs::File::create(&tmp.0).await?);
        let (mut size, mut hash) = (0u64, Sha256::new());
        while let Some(chunk) = field.chunk().await.map_err(invalid)? {
            size += chunk.len() as u64;
            if size > app.cfg.max_upload_bytes {
                return Err(Error::Status(
                    axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                    "het bestand is te groot".into(),
                ));
            }
            hash.update(&chunk);
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        drop(file);
        let hash = hex::encode(hash.finalize());
        let m = match duplicate(&app, &a.user_id, &hash).await? {
            Some(m) => m,
            None => {
                let p = probe(&app, tmp.0.clone()).await?;
                tokio::fs::rename(&tmp.0, app.cfg.dir("media").join(&file_name)).await?;
                register(
                    &app,
                    &a.user_id,
                    Found { name, path: file_name, linked: false, size, hash, probe: p },
                )
                .await?
            }
        };
        if let Some(p) = project {
            link(&app, p, &m.id).await?;
        }
        out.push(m.view(&app).await?);
    }
    if out.is_empty() {
        return Err(bad("er is geen bestand meegestuurd"));
    }
    Ok(Json(out))
}

#[derive(Deserialize, JsonSchema)]
pub struct ImportRequest {
    /// Path of a file in the import folder (or any path in the desktop app).
    pub path: String,
    pub project_id: Option<String>,
}

/// Uses a file where it is, without copying it.
pub async fn import_path(app: &App, user: &str, path: &str, project: Option<&str>) -> Result<Media> {
    let full = match (&app.cfg.import_dir, app.cfg.local_files) {
        (_, true) => PathBuf::from(path).canonicalize(),
        (Some(dir), _) => {
            let dir = dir.canonicalize()?;
            dir.join(path).canonicalize().and_then(|p| {
                if p.starts_with(&dir) {
                    Ok(p)
                } else {
                    Err(std::io::ErrorKind::NotFound.into())
                }
            })
        }
        _ => return Err(bad("bestanden openen via een pad staat uit op deze server")),
    }
    .map_err(|_| missing("bestand"))?;
    if !full.is_file() {
        return Err(missing("bestand"));
    }
    if let Some(p) = project {
        projects::check_owner(app, user, p).await?;
    }
    let size = full.metadata()?.len();
    // Hashing 100 GB would take minutes; size plus samples identifies a recording well enough.
    let sample = full.clone();
    let hash = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
        use std::io::{Read, Seek, SeekFrom};
        const PART: u64 = 4 << 20;
        let mut f = std::fs::File::open(sample)?;
        let mut h = Sha256::new();
        h.update(size.to_le_bytes());
        for at in [0, size / 2, size.saturating_sub(PART)] {
            f.seek(SeekFrom::Start(at))?;
            let mut buf = vec![];
            (&mut f).take(PART).read_to_end(&mut buf)?;
            h.update(&buf);
        }
        Ok(format!("sample:{}", hex::encode(h.finalize())))
    })
    .await
    .map_err(anyhow::Error::from)??;
    let m = match duplicate(app, user, &hash).await? {
        Some(m) => {
            // The file may have been moved since.
            sqlx::query("UPDATE media SET path = ? WHERE id = ?")
                .bind(full.to_string_lossy())
                .bind(&m.id)
                .execute(&app.db)
                .await?;
            m
        }
        None => {
            let p = probe(app, full.clone()).await?;
            let name = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            register(
                app,
                user,
                Found { name, path: full.to_string_lossy().into_owned(), linked: true, size, hash, probe: p },
            )
            .await?
        }
    };
    if let Some(p) = project {
        link(app, p, &m.id).await?;
    }
    Ok(m)
}

async fn import(State(app): State<App>, a: Auth, Json(r): Json<ImportRequest>) -> Result<Json<MediaView>> {
    let m = import_path(&app, &a.user_id, &r.path, r.project_id.as_deref()).await?;
    Ok(Json(m.view(&app).await?))
}

async fn import_list(State(app): State<App>, _: Auth) -> Result<Json<Vec<String>>> {
    let mut out = vec![];
    if let Some(dir) = &app.cfg.import_dir {
        let mut stack = vec![dir.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d)?.flatten() {
                let p = e.path();
                match e.file_type() {
                    Ok(t) if t.is_dir() => stack.push(p),
                    Ok(t) if t.is_file() && out.len() < 2000 => {
                        out.extend(p.strip_prefix(dir).ok().map(|p| p.to_string_lossy().into_owned()))
                    }
                    _ => {}
                }
            }
        }
        out.sort();
    }
    Ok(Json(out))
}

#[derive(Deserialize, JsonSchema)]
pub struct PickRequest {
    pub project_id: Option<String>,
}

/// Opens the system's file dialog. Desktop app only.
async fn pick(State(app): State<App>, a: Auth, Json(r): Json<PickRequest>) -> Result<Json<Vec<MediaView>>> {
    let d = app
        .desktop
        .clone()
        .filter(|_| !a.via_key)
        .ok_or_else(|| bad("dit kan alleen in het geïnstalleerde programma"))?;
    let files = tokio::task::spawn_blocking(move || d.pick_files()).await.map_err(anyhow::Error::from)?;
    let mut out = vec![];
    for f in files {
        out.push(
            import_path(&app, &a.user_id, &f.to_string_lossy(), r.project_id.as_deref())
                .await?
                .view(&app)
                .await?,
        );
    }
    Ok(Json(out))
}

// --- background work ---------------------------------------------------------------------------

/// Proxy, thumbnails, waveform and loudness for a newly imported file. Blocking.
pub fn prepare(
    app: &App,
    m: &Media,
    ctl: &Ctl,
) -> anyhow::Result<(Option<derive::Filmstrip>, Option<analyze::AudioAnalysis>)> {
    let (t, src) = (&app.ffmpeg, m.source(app));
    let info = &src.probe.info;
    let dir = app.cfg.dir("derived").join(&m.id);
    std::fs::create_dir_all(&dir)?;
    if info.kind == MediaKind::Image {
        derive::still(t, &src, 2560, &dir.join("still.png"))?;
        return Ok((None, None));
    }
    let proxy = dir.join("proxy.mp4");
    if !proxy.exists() {
        let tmp = dir.join("proxy.partial");
        derive::proxy(t, &src, app.cfg.proxy_height, &tmp, &ctl.part(0.0, 0.8))?;
        std::fs::rename(tmp, &proxy)?;
    }
    let strip = match info.kind {
        MediaKind::Video => Some(derive::filmstrip(
            t,
            &proxy,
            info.width,
            info.height,
            info.duration,
            &dir.join("filmstrip.jpg"),
            &ctl.part(0.8, 0.9),
        )?),
        _ => None,
    };
    let sound = if info.has_audio {
        let (a, wave) = analyze::audio(t, &proxy, info.duration, &ctl.part(0.9, 1.0))?;
        std::fs::write(dir.join("waveform.bin"), wave)?;
        Some(a)
    } else {
        None
    };
    Ok((strip, sound))
}

/// Cleaned-up copy of a source's sound; made on first use, then cached.
pub async fn processed_audio(app: &App, m: &Media, p: &AudioProcessing) -> Result<PathBuf> {
    if !m.probe.info.has_audio {
        return Err(bad("dit bestand heeft geen geluid"));
    }
    let path = m.derived(app, &format!("audio-{}.flac", audio::processing_key(p)));
    if path.exists() {
        return Ok(path);
    }
    let _guard = app.derive_lock.lock().await;
    if path.exists() {
        return Ok(path);
    }
    let (tools, src, p, out) = (app.ffmpeg.clone(), m.source(app), p.clone(), path.clone());
    tokio::task::spawn_blocking(move || {
        let tmp = out.with_extension("partial");
        audio::process_source(&tools, &src, &p, &tmp, &Ctl::default())?;
        std::fs::rename(tmp, &out).map_err(anyhow::Error::from)
    })
    .await
    .map_err(anyhow::Error::from)??;
    Ok(path)
}

// --- routes ------------------------------------------------------------------------------------

async fn views(app: &App, list: Vec<Media>) -> Result<Json<Vec<MediaView>>> {
    let mut out = vec![];
    for m in list {
        out.push(m.view(app).await?);
    }
    Ok(Json(out))
}
async fn list(State(app): State<App>, a: Auth) -> Result<Json<Vec<MediaView>>> {
    let l =
        sqlx::query_as(&format!("SELECT {COLUMNS} FROM media WHERE user_id = ? ORDER BY created_at DESC"))
            .bind(a.user_id)
            .fetch_all(&app.db)
            .await?;
    views(&app, l).await
}
async fn project_list(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
) -> Result<Json<Vec<MediaView>>> {
    projects::check_owner(&app, &a.user_id, &id).await?;
    views(&app, of_project(&app, &id).await?).await
}

#[derive(Deserialize, JsonSchema)]
pub struct LinkRequest {
    pub media_id: String,
}
async fn project_add(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Json(l): Json<LinkRequest>,
) -> Result<Json<Value>> {
    projects::check_owner(&app, &a.user_id, &id).await?;
    by_id(&app, &a.user_id, &l.media_id).await?;
    link(&app, &id, &l.media_id).await?;
    Ok(Json(json!({})))
}
async fn project_remove(
    State(app): State<App>,
    a: Auth,
    Path((id, media)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let p = projects::load(&app, &a.user_id, &id).await?;
    if p.timeline.media_ids().iter().any(|m| m.to_string() == media) {
        return Err(crate::error::conflict("dit bestand wordt nog op de tijdlijn gebruikt"));
    }
    sqlx::query("DELETE FROM project_media WHERE project_id = ? AND media_id = ?")
        .bind(id)
        .bind(media)
        .execute(&app.db)
        .await?;
    Ok(Json(json!({})))
}
async fn one(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<MediaView>> {
    Ok(Json(by_id(&app, &a.user_id, &id).await?.view(&app).await?))
}
async fn remove(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Value>> {
    let m = by_id(&app, &a.user_id, &id).await?;
    let used: i64 = sqlx::query_scalar("SELECT count(*) FROM project_media WHERE media_id = ?")
        .bind(&id)
        .fetch_one(&app.db)
        .await?;
    if used > 0 {
        return Err(crate::error::conflict("dit bestand hoort nog bij een project"));
    }
    sqlx::query("DELETE FROM media WHERE id = ?").bind(&id).execute(&app.db).await?;
    std::fs::remove_dir_all(app.cfg.dir("derived").join(&m.id)).ok();
    // Files used in place belong to the user and stay where they are.
    if !m.linked {
        std::fs::remove_file(m.source(&app).path).ok();
    }
    Ok(Json(json!({})))
}

pub async fn serve(path: PathBuf, req: Request, download: Option<String>) -> Result<Response> {
    if !path.exists() {
        return Err(missing("bestand"));
    }
    let r = tower_http::services::ServeFile::new(path)
        .oneshot(req)
        .await
        .map_err(|e| Error::Internal(anyhow::anyhow!("{e}")))?;
    let mut r = r.map(axum::body::Body::new);
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("private, max-age=3600"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    if let Some(name) = download {
        if let Ok(v) = format!("attachment; filename=\"{}\"", safe_name(&name)).parse() {
            h.insert(header::CONTENT_DISPOSITION, v);
        }
    }
    Ok(r)
}

async fn file(
    State(app): State<App>,
    a: Auth,
    Path((id, part)): Path<(String, String)>,
    req: Request,
) -> Result<Response> {
    let m = by_id(&app, &a.user_id, &id).await?;
    match part.as_str() {
        "preview" => serve(m.derived(&app, m.preview_name()), req, None).await,
        "filmstrip" => serve(m.derived(&app, "filmstrip.jpg"), req, None).await,
        "waveform" => serve(m.derived(&app, "waveform.bin"), req, None).await,
        "original" => serve(m.source(&app).path, req, Some(m.name.clone())).await,
        _ => Err(missing("bestand")),
    }
}

async fn processed(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
    req: Request,
) -> Result<Response> {
    let m = by_id(&app, &a.user_id, &id).await?;
    let flag = |k: &str| q.get(k).is_some_and(|v| v == "true");
    // Two decimals keep the number of cached variants small.
    let denoise = q
        .get("denoise")
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let p = AudioProcessing { denoise, voice_enhance: flag("voice_enhance"), normalize: flag("normalize") };
    serve(processed_audio(&app, &m, &p).await?, req, None).await
}

async fn get_analysis(
    State(app): State<App>,
    a: Auth,
    Path((id, kind)): Path<(String, String)>,
) -> Result<Response> {
    by_id(&app, &a.user_id, &id).await?;
    let v: Value = analysis(&app, &id, &kind).await?.ok_or_else(|| missing("analysis"))?;
    Ok(Json(v).into_response())
}

async fn put_transcript(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Json(mut t): Json<Transcript>,
) -> Result<Json<Value>> {
    by_id(&app, &a.user_id, &id).await?;
    if t.words.iter().any(|w| !w.start.is_finite() || !w.end.is_finite() || w.end < w.start) {
        return Err(bad("de tijden van de woorden kloppen niet"));
    }
    t.words.sort_by(|a, b| a.start.total_cmp(&b.start));
    save_analysis(&app, &id, "transcript", "manual", &t).await?;
    Ok(Json(json!({})))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Scenes, movement, picture quality, repeated shots. Local.
    Visual,
    /// Speech to text with word timing. Local, or a provider when configured.
    Transcript,
    /// Faces and objects. Local.
    Detect,
    /// Who speaks when. Local.
    Speakers,
    /// A language model describes the scenes from still frames.
    Descriptions,
    /// A language model picks the important moments from the transcript.
    Moments,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnalyzeRequest {
    pub media_ids: Vec<String>,
    /// Defaults to all local stages.
    pub stages: Option<Vec<Stage>>,
    /// Language code such as nl or en; detected automatically when omitted.
    pub language: Option<String>,
    /// Number of speakers, when known.
    pub speakers: Option<u32>,
    /// Analyse again even when results exist.
    #[serde(default)]
    pub force: bool,
}

async fn analyze_media(State(app): State<App>, a: Auth, Json(r): Json<AnalyzeRequest>) -> Result<Json<Task>> {
    if r.media_ids.is_empty() || r.media_ids.len() > 200 {
        return Err(bad("geef 1 tot 200 bestanden op"));
    }
    if r.language
        .as_ref()
        .is_some_and(|l| l.len() > 5 || !l.chars().all(|c| c.is_ascii_alphabetic() || c == '-'))
    {
        return Err(bad("ongeldige taalcode"));
    }
    for m in &r.media_ids {
        by_id(&app, &a.user_id, m).await?;
    }
    let one = (r.media_ids.len() == 1).then(|| r.media_ids[0].clone());
    Ok(Json(tasks::create(&app, &a.user_id, None, one.as_deref(), tasks::Kind::Analyze, json!(r)).await?))
}

pub fn routes(api: Api) -> Api {
    use Scope::*;
    let t = "Media";
    api.add::<Empty, Vec<MediaView>>("get", "/media", Read, t, "Alle media tonen", &[], get(list))
        .add::<Binary, Vec<MediaView>>(
            "post",
            "/media/upload",
            Write,
            t,
            "Bestand uploaden",
            &["project_id"],
            post(upload).layer(DefaultBodyLimit::disable()),
        )
        .add::<ImportRequest, MediaView>(
            "post",
            "/media/import",
            Write,
            t,
            "Bestand op de server gebruiken zonder kopie",
            &[],
            post(import),
        )
        .add::<Empty, Vec<String>>(
            "get",
            "/media/import",
            Read,
            t,
            "Bestanden in de importmap",
            &[],
            get(import_list),
        )
        .add::<PickRequest, Vec<MediaView>>(
            "post",
            "/media/pick",
            Write,
            t,
            "Bestandsvenster openen (desktop)",
            &[],
            post(pick),
        )
        .add::<AnalyzeRequest, Task>(
            "post",
            "/media/analyze",
            Write,
            "Analyse",
            "Analyse starten",
            &[],
            post(analyze_media),
        )
        .add::<Empty, MediaView>("get", "/media/{id}", Read, t, "Gegevens van een bestand", &[], get(one))
        .add::<Empty, Empty>("delete", "/media/{id}", Write, t, "Bestand verwijderen", &[], delete(remove))
        .add::<Empty, Binary>(
            "get",
            "/media/{id}/files/{part}",
            Read,
            t,
            "preview, filmstrip, waveform of original",
            &[],
            get(file),
        )
        .add::<Empty, Binary>(
            "get",
            "/media/{id}/audio",
            Read,
            t,
            "Bewerkte audio",
            &["denoise", "voice_enhance", "normalize"],
            get(processed),
        )
        .add::<Empty, Value>(
            "get",
            "/media/{id}/analysis/{kind}",
            Read,
            "Analyse",
            "Resultaat: audio, visual, transcript, detect, speakers, descriptions of moments",
            &[],
            get(get_analysis),
        )
        .add::<Transcript, Empty>(
            "put",
            "/media/{id}/transcript",
            Write,
            "Analyse",
            "Transcript vervangen of corrigeren",
            &[],
            axum::routing::put(put_transcript),
        )
        .add::<Empty, Vec<MediaView>>(
            "get",
            "/projects/{id}/media",
            Read,
            t,
            "Media van een project",
            &[],
            get(project_list),
        )
        .add::<LinkRequest, Empty>(
            "post",
            "/projects/{id}/media",
            Write,
            t,
            "Media aan project toevoegen",
            &[],
            post(project_add),
        )
        .add::<Empty, Empty>(
            "delete",
            "/projects/{id}/media/{media}",
            Write,
            t,
            "Media uit project halen",
            &[],
            delete(project_remove),
        )
}
