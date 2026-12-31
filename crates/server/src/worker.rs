//! Bridge to the optional Python worker (transcription, faces, objects, speakers).

use crate::App;
use anyhow::{anyhow, bail, Context, Result};
use cutline_media::proc::{command, Ctl};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::process::Stdio;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema)]
pub struct Status {
    pub transcribe: bool,
    pub detect: bool,
    pub diarize: bool,
}

pub async fn status(app: &App) -> Status {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        *app.worker.get_or_init(|| {
            run(&app, &["status".into()], &Ctl::default())
                .ok()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default()
        })
    })
    .await
    .unwrap_or_default()
}

/// Whether this Whisper model has been downloaded before.
pub fn has_whisper(app: &App, model: &str) -> bool {
    let name = format!("faster-whisper-{model}");
    std::fs::read_dir(app.cfg.dir("models").join("whisper")).is_ok_and(|d| {
        d.flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(&name) && e.path().join("snapshots").is_dir())
    })
}

/// Runs one worker command and returns its JSON result. Blocking.
pub fn run(app: &App, args: &[String], ctl: &Ctl) -> Result<Value> {
    let Some((program, base)) = app.cfg.worker.split_first() else {
        bail!("het onderdeel voor AI-analyse is niet geïnstalleerd");
    };
    let out = app.cfg.dir("tmp").join(format!("{}.json", crate::new_id()));
    let mut c = command(program.as_ref(), args[0] != "status");
    c.args(base).args(args).arg("--output").arg(&out).arg("--models").arg(app.cfg.dir("models"));
    c.args(["--threads", &app.cfg.threads.to_string()]);
    c.env("CUTLINE_FFMPEG", &app.cfg.ffmpeg).env("PYTHONUNBUFFERED", "1");
    // Provider keys and other secrets are none of the worker's business.
    c.env_remove("CUTLINE_SECRET_KEY");
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().context("het onderdeel voor AI-analyse kon niet worden gestart")?;
    let mut stderr = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    // Watches for cancellation even while the worker prints nothing.
    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(|l| l.ok()) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let status = loop {
        if ctl.check().is_err() {
            let _ = child.kill();
            let _ = child.wait();
            std::fs::remove_file(&out).ok();
            ctl.check()?;
        }
        while let Ok(line) = rx.try_recv() {
            if let Some(p) = line.strip_prefix("progress ").and_then(|p| p.parse().ok()) {
                (ctl.progress)(p);
            }
        }
        if let Some(s) = child.try_wait()? {
            break s;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let errors = errors.join().unwrap_or_default();
    if !status.success() {
        let last = errors.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("unknown error").to_string();
        return Err(anyhow!("{last}"));
    }
    let text = std::fs::read_to_string(&out).context("het onderdeel voor AI-analyse gaf geen resultaat")?;
    std::fs::remove_file(&out).ok();
    Ok(serde_json::from_str(&text)?)
}
