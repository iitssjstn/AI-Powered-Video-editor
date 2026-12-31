use crate::api::{Api, Empty, Scope};
use crate::auth::{rate_limit, Auth};
use crate::error::Result;
use crate::{agent, auth, media, projects, settings, style, tasks, tools, webhooks, worker, App};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{header, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{middleware, Json, Router};
use cutline_core::TextStyle;
use cutline_core::Word;
use cutline_media::caps::Capabilities;
use rust_embed::RustEmbed;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use tokio::sync::broadcast::error::RecvError;

#[derive(RustEmbed)]
#[folder = "../../frontend/dist"]
struct Web;

#[derive(Serialize, JsonSchema)]
struct System {
    version: &'static str,
    capabilities: Capabilities,
    worker: worker::Status,
    desktop: bool,
    import_dir: bool,
}

async fn system(State(app): State<App>, _: Auth) -> Json<System> {
    Json(System {
        version: env!("CARGO_PKG_VERSION"),
        capabilities: app.caps().await,
        worker: worker::status(&app).await,
        desktop: app.desktop.is_some(),
        import_dir: app.cfg.import_dir.is_some(),
    })
}

async fn health(State(app): State<App>) -> Result<&'static str> {
    sqlx::query("SELECT 1").execute(&app.db).await?;
    Ok("ok")
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SpriteRequest {
    text: String,
    style: TextStyle,
    #[serde(default)]
    words: Vec<Word>,
    active: Option<usize>,
    width: u32,
    height: u32,
    #[serde(default = "one")]
    scale: f64,
}
fn one() -> f64 {
    1.0
}

/// Text exactly as the export draws it. The preview uses these images.
async fn sprite(_: Auth, Json(r): Json<SpriteRequest>) -> Result<Response> {
    let ok = r.text.len() <= 5000
        && r.words.len() <= 500
        && (16..=4096).contains(&r.width)
        && (16..=4096).contains(&r.height)
        && (4.0..=1000.0).contains(&r.style.size)
        && (0.0..=60.0).contains(&r.style.outline_width)
        && (0.05..=1.0).contains(&r.style.max_width);
    if !ok {
        return Err(crate::error::bad("ongeldige tekstinstellingen"));
    }
    let png = tokio::task::spawn_blocking(move || {
        cutline_media::text::render(
            &r.text,
            &r.style,
            &r.words,
            r.active,
            r.width,
            r.height,
            r.scale.clamp(0.1, 6.0),
        )
        .to_png()
    })
    .await
    .map_err(anyhow::Error::from)??;
    Ok(([(header::CONTENT_TYPE, "image/png")], png).into_response())
}

async fn events(State(app): State<App>, a: Auth, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |s| stream(app, a.user_id, s))
}

async fn stream(app: App, user: String, mut s: WebSocket) {
    let mut rx = app.events.subscribe();
    let mut ping = tokio::time::interval(std::time::Duration::from_secs(25));
    loop {
        tokio::select! {
            e = rx.recv() => match e {
                Ok(e) if e.user_id == user => {
                    let text = serde_json::to_string(&e).unwrap_or_default();
                    if s.send(Message::Text(text.into())).await.is_err() {
                        return;
                    }
                }
                Ok(_) => {}
                // The client reloads its state when it missed something.
                Err(RecvError::Lagged(_)) => {
                    if s.send(Message::Text(r#"{"type":"resync","data":{}}"#.into())).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Closed) => return,
            },
            m = s.recv() => match m {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                _ => {}
            },
            _ = ping.tick() => if s.send(Message::Ping(Default::default())).await.is_err() { return },
        }
    }
}

#[derive(Serialize, JsonSchema, sqlx::FromRow)]
struct AuditRow {
    id: i64,
    task_id: Option<String>,
    action: String,
    detail: String,
    ok: bool,
    created_at: i64,
}

async fn audit(
    State(app): State<App>,
    a: Auth,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Vec<AuditRow>>> {
    Ok(Json(
        sqlx::query_as("SELECT id, task_id, action, detail, ok, created_at FROM audit_log WHERE user_id = ?1 AND (?2 IS NULL OR project_id = ?2) ORDER BY id DESC LIMIT 500")
            .bind(a.user_id).bind(q.get("project_id"))
            .fetch_all(&app.db)
            .await?,
    ))
}

/// The interface, embedded in the program. Unknown paths are client-side routes.
async fn web(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return crate::error::missing("adres").into_response();
    }
    let (name, file) = match Web::get(path) {
        Some(f) if !path.is_empty() => (path, f),
        _ => match Web::get("index.html") {
            Some(f) => ("index.html", f),
            None => {
                return (
                    StatusCode::NOT_FOUND,
                    "de interface is nog niet gebouwd; voer npm run build uit in frontend/",
                )
                    .into_response()
            }
        },
    };
    let cache = if name.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    ([(header::CONTENT_TYPE, mime.as_ref()), (header::CACHE_CONTROL, cache)], file.data).into_response()
}

pub fn build() -> (Router<App>, Value) {
    let mut api = Api::default();
    for part in [
        auth::routes,
        projects::routes,
        media::routes,
        tasks::routes,
        agent::routes,
        tools::routes,
        settings::routes,
        style::routes,
        webhooks::routes,
    ] {
        api = part(api);
    }
    let t = "Systeem";
    api.add::<Empty, System>(
        "get",
        "/system",
        Scope::Read,
        t,
        "Versie, encoders en beschikbare onderdelen",
        &[],
        get(system),
    )
    .add::<SpriteRequest, crate::api::Binary>(
        "post",
        "/text",
        Scope::Read,
        t,
        "Tekst renderen zoals in de export",
        &[],
        post(sprite),
    )
    .add::<Empty, Empty>(
        "get",
        "/events",
        Scope::Read,
        t,
        "WebSocket met voortgang en wijzigingen",
        &[],
        get(events),
    )
    .add::<Empty, Vec<AuditRow>>(
        "get",
        "/audit",
        Scope::Read,
        t,
        "Logboek van AI-acties",
        &["project_id"],
        get(audit),
    )
    .build()
}

pub fn router(app: App) -> Router {
    let (api, doc) = build();
    let security = [
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "same-origin"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'self'; img-src 'self' blob: data:; media-src 'self' blob:; style-src 'self' 'unsafe-inline'; connect-src 'self' ws: wss:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"),
    ];
    let mut r = Router::new()
        .nest("/api/v1", api.layer(middleware::from_fn_with_state(app.clone(), rate_limit)))
        .route("/api/openapi.json", get(move || async move { Json(doc) }))
        .route("/api/docs", get(|| async { Html(include_str!("docs.html")) }))
        .route(
            "/api/docs.js",
            get(|| async { ([(header::CONTENT_TYPE, "text/javascript")], include_str!("docs.js")) }),
        )
        .route("/api/health", get(health))
        .fallback(web);
    for (k, v) in security {
        r = r.layer(tower_http::set_header::SetResponseHeaderLayer::if_not_present(
            k,
            header::HeaderValue::from_static(v),
        ));
    }
    r.with_state(app)
}
