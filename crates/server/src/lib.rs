//! The Cutline server: REST API, storage, background tasks and AI tools.
//! `start` runs everything in one process; the desktop app and `cutline-server` both use it.

pub mod agent;
pub mod api;
pub mod auth;
pub mod config;
pub mod crypto;
pub mod error;
pub mod media;
pub mod own;
pub mod projects;
pub mod routes;
pub mod settings;
pub mod style;
pub mod tasks;
pub mod tools;
pub mod webhooks;
pub mod worker;

use anyhow::{Context, Result};
use config::Config;
use cutline_media::{caps::Capabilities, proc::Tools};
use serde::Serialize;
use serde_json::Value;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::SqlitePool;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tokio::sync::{broadcast, Mutex};

/// Native dialogs, provided by the desktop app.
pub trait Desktop: Send + Sync {
    fn pick_files(&self) -> Vec<PathBuf>;
    fn save_file(&self, suggested: &str) -> Option<PathBuf>;
}

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    #[serde(skip)]
    pub user_id: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub data: Value,
}

pub struct Inner {
    pub db: SqlitePool,
    pub cfg: Config,
    pub ffmpeg: Tools,
    pub vault: crypto::Vault,
    pub events: broadcast::Sender<Event>,
    pub queue: tasks::Queue,
    pub limiter: auth::Limiter,
    pub desktop: Option<Arc<dyn Desktop>>,
    /// One-time login for the desktop window.
    pub desktop_token: std::sync::Mutex<Option<String>>,
    /// Serialises timeline changes so concurrent edits never overwrite each other.
    pub edit_lock: Mutex<()>,
    /// Prevents rendering the same derived file twice at once.
    pub derive_lock: Mutex<()>,
    pub worker: OnceLock<worker::Status>,
    caps: OnceLock<Capabilities>,
}

#[derive(Clone)]
pub struct App(Arc<Inner>);

impl Deref for App {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

impl App {
    pub async fn open(cfg: Config, desktop: Option<Arc<dyn Desktop>>) -> Result<Self> {
        for d in ["", "media", "derived", "renders", "tmp", "models"] {
            std::fs::create_dir_all(cfg.dir(d))
                .with_context(|| format!("map {} kan niet worden gemaakt", cfg.dir(d).display()))?;
        }
        // Leftovers of interrupted uploads.
        for f in std::fs::read_dir(cfg.dir("tmp"))?.flatten() {
            std::fs::remove_file(f.path()).ok();
        }
        let options = SqliteConnectOptions::new()
            .filename(cfg.dir("cutline.db"))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(std::time::Duration::from_secs(15));
        let db = SqlitePoolOptions::new().max_connections(8).connect_with(options).await?;
        sqlx::migrate!().run(&db).await?;
        let ffmpeg = Tools {
            ffmpeg: cfg.ffmpeg.clone(),
            ffprobe: cfg.ffprobe.clone(),
            threads: cfg.threads,
            background: true,
        };
        let desktop_token = desktop.is_some().then(|| crypto::random_token(""));
        Ok(Self(Arc::new(Inner {
            vault: crypto::Vault::open(&cfg.data)?,
            events: broadcast::channel(1024).0,
            queue: tasks::Queue::default(),
            limiter: auth::Limiter::default(),
            desktop_token: std::sync::Mutex::new(desktop_token),
            edit_lock: Mutex::new(()),
            derive_lock: Mutex::new(()),
            worker: OnceLock::new(),
            caps: OnceLock::new(),
            db,
            cfg,
            ffmpeg,
            desktop,
        })))
    }

    pub async fn caps(&self) -> Capabilities {
        let app = self.clone();
        tokio::task::spawn_blocking(move || {
            app.caps.get_or_init(|| Capabilities::detect(&app.ffmpeg)).clone()
        })
        .await
        .expect("capability detection does not panic")
    }

    pub fn emit(&self, user_id: &str, kind: &'static str, data: Value) {
        let _ = self.events.send(Event { user_id: user_id.into(), kind, data });
    }

    pub async fn audit(
        &self,
        user: &str,
        project: Option<&str>,
        task: Option<&str>,
        action: &str,
        detail: &Value,
        ok: bool,
    ) {
        let detail: String = detail.to_string().chars().take(4000).collect();
        let r = sqlx::query("INSERT INTO audit_log (user_id, project_id, task_id, action, detail, ok, created_at) VALUES (?,?,?,?,?,?,?)")
            .bind(user).bind(project).bind(task).bind(action).bind(detail).bind(ok).bind(now())
            .execute(&self.db)
            .await;
        if let Err(e) = r {
            tracing::error!("audit log: {e}");
        }
    }

    /// Address the desktop window should open: logs in without a password, once.
    pub fn desktop_url(&self, port: u16) -> String {
        let token = self.desktop_token.lock().unwrap().clone().unwrap_or_default();
        format!("http://127.0.0.1:{port}/api/v1/auth/desktop?token={token}")
    }
}

pub struct Running {
    pub app: App,
    pub address: std::net::SocketAddr,
    pub server: tokio::task::JoinHandle<std::io::Result<()>>,
}

pub async fn start(cfg: Config, desktop: Option<Arc<dyn Desktop>>) -> Result<Running> {
    let bind = cfg.bind.clone();
    let app = App::open(cfg, desktop).await?;
    tasks::start_workers(&app).await?;
    webhooks::start(&app);
    let router = routes::router(app.clone());
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .with_context(|| format!("adres {bind} is niet beschikbaar"))?;
    let address = listener.local_addr()?;
    let service = router.into_make_service_with_connect_info::<std::net::SocketAddr>();
    let server = tokio::spawn(async move { axum::serve(listener, service).await });
    tracing::info!("listening on http://{address}");
    Ok(Running { app, address, server })
}
