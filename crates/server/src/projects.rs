use crate::api::{Api, Binary, Empty, Scope};
use crate::auth::Auth;
use crate::error::{bad, conflict, missing, Result};
use crate::{media, new_id, now, App};
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::Json;
use cutline_core::{apply_all, captions, command::Cue, taste::Taste, Catalog, Command, Timeline};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as Db;
use std::collections::HashMap;

/// Unnamed revisions kept per project; named versions are never pruned.
const HISTORY: i64 = 500;
/// Names of versions in which a video is put together from scratch.
pub const BUILT: [&str; 2] = ["Montage samengesteld", "Samengesteld"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum Actor {
    User,
    Ai,
    Api,
}

#[derive(Debug, Serialize, JsonSchema, sqlx::FromRow)]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub revision: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub revision: i64,
    pub timeline: Timeline,
    pub duration: f64,
    pub can_undo: bool,
    pub can_redo: bool,
    pub updated_at: i64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewProject {
    pub name: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps_num: Option<u32>,
    pub fps_den: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditRequest {
    pub commands: Vec<Command>,
    /// Refuse the edit when the project has changed since this revision.
    pub base_revision: Option<i64>,
    /// Text for the version history.
    pub label: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema, sqlx::FromRow)]
pub struct Revision {
    pub id: i64,
    pub parent: Option<i64>,
    pub label: String,
    pub actor: Actor,
    pub named: bool,
    pub created_at: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: String,
    name: String,
    revision: i64,
    redo: Db<Vec<i64>>,
    updated_at: i64,
}

async fn row(app: &App, user: &str, id: &str) -> Result<Row> {
    sqlx::query_as("SELECT id, name, revision, redo, updated_at FROM projects WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(user)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| missing("project"))
}

pub async fn check_owner(app: &App, user: &str, id: &str) -> Result<()> {
    row(app, user, id).await.map(|_| ())
}

pub async fn revision(app: &App, project: &str, id: i64) -> Result<(Timeline, Option<i64>)> {
    let r: Option<(Db<Timeline>, Option<i64>)> =
        sqlx::query_as("SELECT timeline, parent FROM revisions WHERE id = ? AND project_id = ?")
            .bind(id)
            .bind(project)
            .fetch_optional(&app.db)
            .await?;
    let (t, p) = r.ok_or_else(|| missing("versie"))?;
    Ok((t.0, p))
}

async fn exists(app: &App, id: Option<i64>) -> Result<bool> {
    let Some(id) = id else { return Ok(false) };
    Ok(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM revisions WHERE id = ?")
        .bind(id)
        .fetch_one(&app.db)
        .await?
        > 0)
}

pub async fn load(app: &App, user: &str, id: &str) -> Result<Project> {
    let r = row(app, user, id).await?;
    let (timeline, parent) = revision(app, id, r.revision).await?;
    Ok(Project {
        duration: timeline.duration(),
        can_undo: exists(app, parent).await?,
        can_redo: !r.redo.is_empty(),
        id: r.id,
        name: r.name,
        revision: r.revision,
        timeline,
        updated_at: r.updated_at,
    })
}

pub async fn catalog(app: &App, project: &str) -> Result<Catalog> {
    Ok(media::of_project(app, project)
        .await?
        .into_iter()
        .filter_map(|m| Some((m.id.parse().ok()?, m.probe.0.info)))
        .collect())
}

pub async fn create(app: &App, user: &str, n: NewProject) -> Result<Project> {
    let name = n.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(bad("de naam moet 1 tot 200 tekens lang zijn"));
    }
    let t = Timeline::new(
        n.width.unwrap_or(1920),
        n.height.unwrap_or(1080),
        n.fps_num.unwrap_or(30),
        n.fps_den.unwrap_or(1),
    );
    cutline_core::validate(&t, &Catalog::new())?;
    let id = new_id();
    let mut tx = app.db.begin().await?;
    sqlx::query("INSERT INTO projects (id, user_id, name, created_at, updated_at) VALUES (?,?,?,?,?)")
        .bind(&id)
        .bind(user)
        .bind(name)
        .bind(now())
        .bind(now())
        .execute(&mut *tx)
        .await?;
    let rev = insert_revision(&mut tx, &id, None, "Nieuw project", Actor::User, &t).await?;
    sqlx::query("UPDATE projects SET revision = ? WHERE id = ?")
        .bind(rev)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    load(app, user, &id).await
}

async fn insert_revision(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    project: &str,
    parent: Option<i64>,
    label: &str,
    actor: Actor,
    t: &Timeline,
) -> Result<i64> {
    Ok(sqlx::query(
        "INSERT INTO revisions (project_id, parent, label, actor, timeline, created_at) VALUES (?,?,?,?,?,?)",
    )
    .bind(project)
    .bind(parent)
    .bind(label.chars().take(200).collect::<String>())
    .bind(actor)
    .bind(Db(t))
    .bind(now())
    .execute(&mut **tx)
    .await?
    .last_insert_rowid())
}

/// Applies commands and stores the result as a new revision. Every timeline change, by user,
/// AI or API, goes through here.
pub async fn edit(app: &App, user: &str, id: &str, actor: Actor, req: EditRequest) -> Result<Project> {
    let _guard = app.edit_lock.lock().await;
    let r = row(app, user, id).await?;
    if req.base_revision.is_some_and(|b| b != r.revision) {
        return Err(conflict("het project is intussen gewijzigd; laad de laatste versie"));
    }
    if req.commands.is_empty() {
        return Err(bad("er zijn geen wijzigingen opgegeven"));
    }
    let (timeline, _) = revision(app, id, r.revision).await?;
    let next = apply_all(&timeline, &req.commands, &catalog(app, id).await?)?;
    if next == timeline {
        return load(app, user, id).await;
    }
    let label = req.label.unwrap_or_else(|| describe(&req.commands));
    store(app, user, &r, &next, &label, actor).await
}

async fn store(app: &App, user: &str, r: &Row, t: &Timeline, label: &str, actor: Actor) -> Result<Project> {
    let mut tx = app.db.begin().await?;
    let rev = insert_revision(&mut tx, &r.id, Some(r.revision), label, actor, t).await?;
    sqlx::query("UPDATE projects SET revision = ?, redo = '[]', updated_at = ? WHERE id = ?")
        .bind(rev)
        .bind(now())
        .bind(&r.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM revisions WHERE project_id = ?1 AND named = 0 AND id != ?2 AND id <= (SELECT id FROM revisions WHERE project_id = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?3)")
        .bind(&r.id).bind(rev).bind(HISTORY)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    changed(app, user, &r.id, rev, actor, label);
    load(app, user, &r.id).await
}

/// Keeps a suggestion that was not chosen as a version next to the current one. The project does
/// not change, but the user can still go back to it, and it says something about their taste.
pub async fn shelve(
    app: &App,
    user: &str,
    id: &str,
    commands: &[Command],
    label: &str,
) -> Result<Option<i64>> {
    let _guard = app.edit_lock.lock().await;
    let r = row(app, user, id).await?;
    let (timeline, _) = revision(app, id, r.revision).await?;
    // It may build on another suggestion that was not chosen either.
    let Ok(next) = apply_all(&timeline, commands, &catalog(app, id).await?) else { return Ok(None) };
    let mut tx = app.db.begin().await?;
    let rev = insert_revision(&mut tx, id, Some(r.revision), label, Actor::Ai, &next).await?;
    tx.commit().await?;
    Ok(Some(rev))
}

/// Notes which task made an automatic version and the habits it followed, to learn from later.
pub async fn sign(app: &App, revision: i64, task: &str, taste: &Taste) -> Result<()> {
    sqlx::query(
        "UPDATE revisions SET task_id = ?, taste = ? WHERE id = ? AND actor = 'ai' AND task_id IS NULL",
    )
    .bind(task)
    .bind(Db(taste))
    .bind(revision)
    .execute(&app.db)
    .await?;
    Ok(())
}

fn changed(app: &App, user: &str, id: &str, revision: i64, actor: Actor, label: &str) {
    let data = json!({"project_id": id, "revision": revision, "actor": actor, "label": label});
    app.emit(user, "project.updated", data);
}

fn describe(c: &[Command]) -> String {
    let name = |c: &Command| match c {
        Command::AddTrack { .. } => "Track toegevoegd",
        Command::RemoveTrack { .. } => "Track verwijderd",
        Command::UpdateTrack { .. } | Command::MoveTrack { .. } => "Track aangepast",
        Command::AddMedia { .. } | Command::AddClip { .. } => "Clip toegevoegd",
        Command::RemoveClips { .. } => "Clip verwijderd",
        Command::MoveClip { .. } => "Clip verplaatst",
        Command::TrimClip { .. } => "Clip getrimd",
        Command::Split { .. } => "Clip gesplitst",
        Command::MergeClips { .. } => "Clips samengevoegd",
        Command::SetSpeed { .. } => "Snelheid aangepast",
        Command::UpdateClips { .. } => "Clip aangepast",
        Command::SetKeyframes { .. } => "Keyframes aangepast",
        Command::ApplyEffect { .. } => "Effect toegepast",
        Command::SetTransition { .. } => "Overgang aangepast",
        Command::DetachAudio { .. } => "Geluid gesplitst",
        Command::SetLink { linked: true, .. } => "Clips gekoppeld",
        Command::SetLink { .. } => "Clips ontkoppeld",
        Command::DeleteRanges { .. } => "Bereik verwijderd",
        Command::SetSettings { .. } => "Projectinstellingen",
        Command::AddCaptions { .. } => "Ondertiteling toegevoegd",
        Command::AddMarker { .. } | Command::RemoveMarker { .. } => "Marker aangepast",
        Command::ReplaceTimeline { .. } => "Tijdlijn vervangen",
    };
    match c {
        [one] => name(one).into(),
        _ => format!("{} (+{})", c.first().map_or("Wijziging", name), c.len().saturating_sub(1)),
    }
}

async fn step(app: &App, user: &str, id: &str, redo: bool) -> Result<Project> {
    let _guard = app.edit_lock.lock().await;
    let mut r = row(app, user, id).await?;
    let (_, parent) = revision(app, id, r.revision).await?;
    let target = if redo {
        r.redo.pop().ok_or_else(|| conflict("er is niets om opnieuw uit te voeren"))?
    } else {
        let p = parent.ok_or_else(|| conflict("er is niets om ongedaan te maken"))?;
        if !exists(app, parent).await? {
            return Err(conflict("er is niets om ongedaan te maken"));
        }
        r.redo.push(r.revision);
        p
    };
    sqlx::query("UPDATE projects SET revision = ?, redo = ?, updated_at = ? WHERE id = ?")
        .bind(target)
        .bind(&r.redo)
        .bind(now())
        .bind(id)
        .execute(&app.db)
        .await?;
    changed(app, user, id, target, Actor::User, "");
    load(app, user, id).await
}

async fn list(State(app): State<App>, a: Auth) -> Result<Json<Vec<ProjectSummary>>> {
    Ok(Json(
        sqlx::query_as("SELECT id, name, revision, created_at, updated_at FROM projects WHERE user_id = ? ORDER BY updated_at DESC")
            .bind(a.user_id)
            .fetch_all(&app.db)
            .await?,
    ))
}
async fn post_project(State(app): State<App>, a: Auth, Json(n): Json<NewProject>) -> Result<Json<Project>> {
    Ok(Json(create(&app, &a.user_id, n).await?))
}
async fn get_project(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Project>> {
    Ok(Json(load(&app, &a.user_id, &id).await?))
}

#[derive(Deserialize, JsonSchema)]
pub struct Rename {
    pub name: String,
}
async fn rename(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Json(p): Json<Rename>,
) -> Result<Json<Project>> {
    check_owner(&app, &a.user_id, &id).await?;
    let name: String = p.name.trim().chars().take(200).collect();
    if name.is_empty() {
        return Err(bad("vul een naam in"));
    }
    sqlx::query("UPDATE projects SET name = ? WHERE id = ?").bind(name).bind(&id).execute(&app.db).await?;
    Ok(Json(load(&app, &a.user_id, &id).await?))
}
async fn remove(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Value>> {
    check_owner(&app, &a.user_id, &id).await?;
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tasks WHERE project_id = ? AND status IN ('queued','running')",
    )
    .bind(&id)
    .fetch_one(&app.db)
    .await?;
    if active > 0 {
        return Err(conflict("stop eerst de lopende taken van dit project"));
    }
    let exports: Vec<String> =
        sqlx::query_scalar("SELECT id FROM tasks WHERE project_id = ? AND kind = 'render'")
            .bind(&id)
            .fetch_all(&app.db)
            .await?;
    sqlx::query("DELETE FROM projects WHERE id = ?").bind(&id).execute(&app.db).await?;
    for t in exports {
        crate::tasks::remove_files(&app, &t);
    }
    Ok(Json(json!({})))
}
async fn duplicate(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Project>> {
    let src = load(&app, &a.user_id, &id).await?;
    let name = format!("{} (kopie)", src.name);
    Ok(Json(create_from(&app, &a.user_id, &id, &name, src.timeline, Actor::User).await?))
}

/// New project that shares the media of an existing one.
pub async fn create_from(
    app: &App,
    user: &str,
    source: &str,
    name: &str,
    t: Timeline,
    actor: Actor,
) -> Result<Project> {
    let s = &t.settings;
    let n = NewProject {
        name: name.chars().take(200).collect(),
        width: Some(s.width),
        height: Some(s.height),
        fps_num: Some(s.fps_num),
        fps_den: Some(s.fps_den),
    };
    let p = create(app, user, n).await?;
    sqlx::query("INSERT INTO project_media (project_id, media_id) SELECT ?, media_id FROM project_media WHERE project_id = ?")
        .bind(&p.id).bind(source)
        .execute(&app.db)
        .await?;
    let e = EditRequest {
        commands: vec![Command::ReplaceTimeline { timeline: Box::new(t) }],
        base_revision: None,
        label: Some(BUILT[1].into()),
    };
    edit(app, user, &p.id, actor, e).await
}

async fn get_timeline(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Timeline>> {
    Ok(Json(load(&app, &a.user_id, &id).await?.timeline))
}
async fn patch_timeline(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Json(req): Json<EditRequest>,
) -> Result<Json<Project>> {
    let actor = if a.via_key { Actor::Api } else { Actor::User };
    Ok(Json(edit(&app, &a.user_id, &id, actor, req).await?))
}
async fn undo(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Project>> {
    Ok(Json(step(&app, &a.user_id, &id, false).await?))
}
async fn redo(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Project>> {
    Ok(Json(step(&app, &a.user_id, &id, true).await?))
}
async fn revisions(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Vec<Revision>>> {
    check_owner(&app, &a.user_id, &id).await?;
    Ok(Json(
        sqlx::query_as("SELECT id, parent, label, actor, named, created_at FROM revisions WHERE project_id = ? ORDER BY id DESC LIMIT 300")
            .bind(id)
            .fetch_all(&app.db)
            .await?,
    ))
}

async fn revision_timeline(
    State(app): State<App>,
    a: Auth,
    Path((id, rev)): Path<(String, i64)>,
) -> Result<Json<Timeline>> {
    check_owner(&app, &a.user_id, &id).await?;
    Ok(Json(revision(&app, &id, rev).await?.0))
}

#[derive(Deserialize, JsonSchema)]
pub struct VersionName {
    pub label: String,
}
async fn name_version(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Json(v): Json<VersionName>,
) -> Result<Json<Value>> {
    let r = row(&app, &a.user_id, &id).await?;
    sqlx::query("UPDATE revisions SET named = 1, label = ? WHERE id = ?")
        .bind(v.label.chars().take(200).collect::<String>())
        .bind(r.revision)
        .execute(&app.db)
        .await?;
    Ok(Json(json!({"revision": r.revision})))
}
async fn restore(
    State(app): State<App>,
    a: Auth,
    Path((id, rev)): Path<(String, i64)>,
) -> Result<Json<Project>> {
    let _guard = app.edit_lock.lock().await;
    let r = row(&app, &a.user_id, &id).await?;
    let (t, _) = revision(&app, &id, rev).await?;
    cutline_core::validate(&t, &catalog(&app, &id).await?)?;
    Ok(Json(store(&app, &a.user_id, &r, &t, &format!("Versie {rev} hersteld"), Actor::User).await?))
}

async fn subtitles(
    State(app): State<App>,
    a: Auth,
    Path((id, format)): Path<(String, String)>,
) -> Result<Response> {
    let p = load(&app, &a.user_id, &id).await?;
    let cues = captions::timeline_cues(&p.timeline);
    let (body, mime) = match format.as_str() {
        "srt" => (captions::to_srt(&cues), "application/x-subrip"),
        "vtt" => (captions::to_vtt(&cues), "text/vtt"),
        _ => return Err(bad("kies srt of vtt")),
    };
    let disposition = format!("attachment; filename=\"{}.{format}\"", media::safe_name(&p.name));
    Ok(([(header::CONTENT_TYPE, mime.to_string()), (header::CONTENT_DISPOSITION, disposition)], body)
        .into_response())
}

#[derive(Deserialize, JsonSchema)]
pub struct SubtitleImport {
    /// Contents of an SRT or VTT file.
    pub text: String,
}
async fn import_subtitles(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Json(s): Json<SubtitleImport>,
) -> Result<Json<Project>> {
    let cues: Vec<Cue> = captions::parse_subtitles(&s.text);
    if cues.is_empty() {
        return Err(bad("in dit bestand staan geen ondertitels"));
    }
    let c = Command::AddCaptions { track_id: None, cues, style: None, y: None, replace: false };
    let e = EditRequest {
        commands: vec![c],
        base_revision: None,
        label: Some("Ondertiteling geïmporteerd".into()),
    };
    Ok(Json(edit(&app, &a.user_id, &id, Actor::User, e).await?))
}

/// The exact picture the export would contain at `t`.
async fn frame(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response> {
    let p = load(&app, &a.user_id, &id).await?;
    let num = |k: &str| q.get(k).and_then(|v| v.parse::<f64>().ok());
    let png = render_frame(&app, &id, p.timeline, num("t").unwrap_or(0.0), num("height").map(|h| h as u32))
        .await?
        .to_png()?;
    Ok(([(header::CONTENT_TYPE, "image/png")], png).into_response())
}

pub async fn render_frame(
    app: &App,
    project: &str,
    t: Timeline,
    time: f64,
    height: Option<u32>,
) -> Result<cutline_media::compose::Sprite> {
    let sources = media::sources(app, project).await?;
    let tools = app.ffmpeg.clone();
    let s = &t.settings;
    let h = height.unwrap_or(s.height).clamp(64, 4320) & !1;
    let w = ((h as f64 * s.width as f64 / s.height as f64 / 2.0).round() as u32 * 2).max(2);
    let fps = (s.fps_num, s.fps_den);
    let n = s.frame(time.clamp(0.0, 1e6));
    let r = tokio::task::spawn_blocking(move || {
        cutline_media::video::FrameRenderer::new(&tools, &t, &sources, w, h, fps).frame(n)
    });
    Ok(r.await.map_err(anyhow::Error::from)??)
}

pub fn routes(api: Api) -> Api {
    use Scope::*;
    let (t, tl) = ("Projecten", "Tijdlijn");
    api.add::<Empty, Vec<ProjectSummary>>("get", "/projects", Read, t, "Projecten tonen", &[], get(list))
        .add::<NewProject, Project>("post", "/projects", Write, t, "Project maken", &[], post(post_project))
        .add::<Empty, Project>("get", "/projects/{id}", Read, t, "Project openen", &[], get(get_project))
        .add::<Rename, Project>("patch", "/projects/{id}", Write, t, "Naam wijzigen", &[], patch(rename))
        .add::<Empty, Empty>(
            "delete",
            "/projects/{id}",
            Write,
            t,
            "Project verwijderen",
            &[],
            axum::routing::delete(remove),
        )
        .add::<Empty, Project>(
            "post",
            "/projects/{id}/duplicate",
            Write,
            t,
            "Project kopiëren",
            &[],
            post(duplicate),
        )
        .add::<Empty, Timeline>(
            "get",
            "/projects/{id}/timeline",
            Read,
            tl,
            "Tijdlijn ophalen",
            &[],
            get(get_timeline),
        )
        .add::<EditRequest, Project>(
            "patch",
            "/projects/{id}/timeline",
            Write,
            tl,
            "Editing commands uitvoeren (alles of niets)",
            &[],
            patch(patch_timeline),
        )
        .add::<Empty, Project>("post", "/projects/{id}/undo", Write, tl, "Ongedaan maken", &[], post(undo))
        .add::<Empty, Project>("post", "/projects/{id}/redo", Write, tl, "Opnieuw uitvoeren", &[], post(redo))
        .add::<Empty, Vec<Revision>>(
            "get",
            "/projects/{id}/revisions",
            Read,
            tl,
            "Versiegeschiedenis",
            &[],
            get(revisions),
        )
        .add::<VersionName, Empty>(
            "post",
            "/projects/{id}/revisions",
            Write,
            tl,
            "Huidige versie een naam geven",
            &[],
            post(name_version),
        )
        .add::<Empty, Timeline>(
            "get",
            "/projects/{id}/revisions/{revision}/timeline",
            Read,
            tl,
            "Tijdlijn van een eerdere versie",
            &[],
            get(revision_timeline),
        )
        .add::<Empty, Project>(
            "post",
            "/projects/{id}/revisions/{revision}/restore",
            Write,
            tl,
            "Versie herstellen",
            &[],
            post(restore),
        )
        .add::<Empty, Binary>(
            "get",
            "/projects/{id}/frame",
            Read,
            tl,
            "Exact exportbeeld op een tijdstip (PNG)",
            &["t", "height"],
            get(frame),
        )
        .add::<SubtitleImport, Project>(
            "post",
            "/projects/{id}/subtitles",
            Write,
            "Ondertiteling",
            "SRT of VTT importeren",
            &[],
            post(import_subtitles),
        )
        .add::<Empty, Binary>(
            "get",
            "/projects/{id}/subtitles/{format}",
            Read,
            "Ondertiteling",
            "SRT of VTT downloaden",
            &[],
            get(subtitles),
        )
}
