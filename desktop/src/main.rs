//! Cutline as an ordinary program. The server runs inside this process, listens only on this
//! computer and is shown in a window. Closing the window stops everything.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use cutline_server::{config::Config, start, Desktop};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::webview::{DownloadEvent, NewWindowResponse};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

const MEDIA: [&str; 29] = [
    "mp4", "mov", "mkv", "webm", "avi", "m4v", "mts", "m2ts", "ts", "mxf", "flv", "wmv", "mpg", "mpeg",
    "3gp", "mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "aiff", "jpg", "jpeg", "png", "webp", "gif",
    "bmp",
];

const PORT: u16 = 47321;

struct Dialogs(AppHandle);

impl Desktop for Dialogs {
    fn pick_files(&self) -> Vec<PathBuf> {
        let picked =
            self.0.dialog().file().add_filter("Video, audio en afbeeldingen", &MEDIA).blocking_pick_files();
        picked.unwrap_or_default().into_iter().filter_map(|f| f.into_path().ok()).collect()
    }
    fn save_file(&self, suggested: &str) -> Option<PathBuf> {
        self.0.dialog().file().set_file_name(suggested).blocking_save_file()?.into_path().ok()
    }
}

/// The program supplied with the installer, or the one on the system when there is none.
fn bundled(dir: &Path, folder: &str, name: &str) -> Option<PathBuf> {
    let file = dir.join("bundle").join(folder).join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    file.is_file().then_some(file)
}

fn resource(dir: &Path, name: &str) -> Option<PathBuf> {
    let file = dir.join("bundle").join(name);
    file.is_file().then_some(file)
}

fn config(app: &AppHandle) -> anyhow::Result<Config> {
    let resources = app.path().resource_dir()?;
    let mut c = Config::from_env();
    if std::env::var_os("CUTLINE_DATA").is_none() {
        c.data = app.path().app_local_data_dir()?;
    }
    // A fixed address when possible, so other programs on this computer can use the API.
    let fixed = format!("127.0.0.1:{PORT}");
    c.bind = if std::net::TcpListener::bind(&fixed).is_ok() { fixed } else { "127.0.0.1:0".into() };
    c.local_files = true;
    if let (Some(ffmpeg), Some(ffprobe)) =
        (bundled(&resources, "ffmpeg", "ffmpeg"), bundled(&resources, "ffmpeg", "ffprobe"))
    {
        (c.ffmpeg, c.ffprobe) = (ffmpeg, ffprobe);
    }
    if let Some(worker) = bundled(&resources, "worker", "worker") {
        c.worker = vec![worker.to_string_lossy().into_owned()];
    }
    if let (Some(llama), Some(editor)) =
        (bundled(&resources, "llama", "llama-server"), resource(&resources, "editor/cutline-editor.gguf"))
    {
        (c.llama, c.editor) = (Some(llama), Some(editor));
        c.taste = resource(&resources, "editor/cutline-taste.npz");
    }
    Ok(c)
}

fn open(app: &AppHandle) -> anyhow::Result<()> {
    let cfg = config(app)?;
    std::fs::create_dir_all(&cfg.data)?;
    let log = std::fs::File::create(cfg.data.join("cutline.log"))?;
    tracing_subscriber::fmt()
        .with_env_filter("info,sqlx=warn")
        .with_ansi(false)
        .with_writer(Arc::new(log))
        .init();
    let running = tauri::async_runtime::block_on(start(cfg, Some(Arc::new(Dialogs(app.clone())))))?;
    let port = running.address.port();
    let url = running.app.desktop_url(port).parse()?;
    WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
        .title("Cutline")
        .inner_size(1440.0, 900.0)
        .min_inner_size(1100.0, 680.0)
        .maximized(true)
        // The interface handles dropped files and dragged clips itself.
        .disable_drag_drop_handler()
        // The window only ever shows the program; other addresses are refused.
        .on_navigation(move |u| u.host_str() == Some("127.0.0.1") && u.port() == Some(port))
        .on_new_window(|url, _| {
            // Links such as the API documentation belong in the normal browser.
            let _ = tauri_plugin_opener::open_url(url.as_str(), None::<&str>);
            NewWindowResponse::Deny
        })
        .on_download(|view, event| {
            if let DownloadEvent::Requested { destination, .. } = event {
                if let (Ok(dir), Some(name)) = (view.path().download_dir(), destination.file_name()) {
                    *destination = dir.join(name);
                }
            }
            true
        })
        .build()?;
    app.manage(running);
    Ok(())
}

/// `cutline --check <file>`: starts everything the installer supplied, writes what works to the
/// file and exits. Used to test a finished installation.
fn check(app: &AppHandle, report: &Path) -> anyhow::Result<bool> {
    let mut cfg = config(app)?;
    cfg.data = std::env::temp_dir().join(format!("cutline-check-{}", std::process::id()));
    let (used, data) = (format!("{} {:?}", cfg.ffmpeg.display(), cfg.worker), cfg.data.clone());
    let (llama, editor) = (cfg.llama.clone(), cfg.editor.clone());
    let (caps, worker) = tauri::async_runtime::block_on(async {
        let r = start(cfg, None).await?;
        let caps = r.app.caps().await;
        let worker = cutline_server::worker::run(&r.app, &["selftest".into()], &Default::default());
        anyhow::Ok((caps, worker))
    })?;
    let encoders: Vec<&str> = caps.encoders.iter().filter(|e| e.available).map(|e| e.name.as_str()).collect();
    // Loads everything the own model runs on, without the model itself: that is downloaded later.
    let editor = match (&llama, &editor) {
        (Some(p), Some(_)) => std::process::Command::new(p)
            .arg("--version")
            .output()
            .map(|o| {
                (
                    o.status.success(),
                    String::from_utf8_lossy(&o.stderr).into_owned() + &String::from_utf8_lossy(&o.stdout),
                )
            })
            .unwrap_or_else(|e| (false, e.to_string())),
        _ => (false, "missing".into()),
    };
    let ok = encoders.contains(&"libx264") && worker.is_ok() && editor.0;
    std::fs::write(
        report,
        format!(
            "ok: {ok}\nused: {used}\n{}\nencoders: {encoders:?}\n{worker:?}\nown editor: {editor:?}\n",
            caps.ffmpeg_version
        ),
    )?;
    std::fs::remove_dir_all(data).ok();
    Ok(ok)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let report = (args.get(1).map(String::as_str) == Some("--check"))
        .then(|| PathBuf::from(args.get(2).map_or("check.txt", |a| a)));
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            if let Some(report) = &report {
                let ok = check(app.handle(), report).unwrap_or_else(|e| {
                    std::fs::write(report, format!("ok: false\n{e:#}\n")).ok();
                    false
                });
                std::process::exit(if ok { 0 } else { 1 });
            }
            if let Err(e) = open(app.handle()) {
                app.dialog()
                    .message(format!("Cutline kan niet starten.\n\n{e:#}"))
                    .kind(MessageDialogKind::Error)
                    .title("Cutline")
                    .show(|_| std::process::exit(1));
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("the window could not be opened");
}
