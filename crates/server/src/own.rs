//! Cutline's own editor: a small language model that was taught to clean up recordings. It reads
//! what is said, with times, and answers which lines have to go. It runs on this computer with
//! llama.cpp, without any provider.

use crate::config::Config;
use anyhow::{anyhow, bail, Context, Result};
use cutline_core::Word;
use cutline_media::proc::{command, Ctl};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

/// The model it was trained on top of, made smaller. Downloaded once.
const BASE: &str = "https://huggingface.co/ggml-org/Qwen3.5-4B-GGUF/resolve/8d43d974efc48399cb58957ad49c8b26bf5a109c/Qwen3.5-4B-Q4_K_M.gguf";
const BASE_SIZE: u64 = 3_032_091_584;
const BASE_SHA: &str = "217002fa8008ef4fc6d548353a3aebef055a96e6ff8e0e2c0953ef8254a89c14";

/// Exactly the words it was trained with; another text makes it worse.
const SYSTEM: &str = "You are a video editor. You get the transcript of a raw recording as numbered lines with start time and length. Remove what does not belong in the finished video: failed takes, false starts, repeats (keep the last good take), talk that is not meant for the viewer, parts from something else and useless silence. Keep everything else, including natural pauses. Answer with only the numbers to remove, such as: 3-5, 9. If nothing has to go: none.";

/// A silence this long is a line of its own.
const SILENCE: f64 = 1.0;
/// It practised on pieces of about this many lines.
const WINDOW: usize = 70;
/// Lines at the edge of a piece are judged again with more around them.
const MARGIN: usize = 8;

/// A sentence, or a silence when there is no text.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub start: f64,
    pub end: f64,
    pub text: Option<String>,
}

/// Divides a transcript into lines like the ones it practised on.
pub fn lines(words: &[Word], from: f64, to: f64) -> Vec<Line> {
    let mut out: Vec<Line> = vec![];
    let mut at = from;
    let silence = |out: &mut Vec<Line>, a: f64, b: f64| {
        if b - a >= SILENCE {
            out.push(Line { start: a, end: b, text: None });
        }
    };
    let mut current: Option<Line> = None;
    for w in words.iter().filter(|w| (from..to).contains(&((w.start + w.end) / 2.0))) {
        let text = w.text.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(l) = current.take_if(|l| {
            let said = l.text.as_deref().unwrap_or("");
            w.start - l.end >= 0.7 || l.end - l.start > 11.0 || said.ends_with(['.', '?', '!', '…'])
        }) {
            at = l.end;
            out.push(l);
        }
        match &mut current {
            Some(l) => {
                l.end = l.end.max(w.end);
                l.text.get_or_insert_default().push_str(&format!(" {text}"));
            }
            None => {
                silence(&mut out, at, w.start);
                current = Some(Line { start: w.start, end: w.end, text: Some(text.into()) });
            }
        }
    }
    if let Some(l) = current {
        at = l.end;
        out.push(l);
    }
    silence(&mut out, at, to);
    out
}

/// The lines as the model sees them, with times that start at zero.
fn show(lines: &[Line]) -> String {
    let mut at = 0.0;
    let row = |(n, l): (usize, &Line)| {
        let length = (l.end - l.start).max(0.2);
        let text = l.text.as_deref().unwrap_or("(silence)");
        let s = format!("{} [{}:{:02} {length:.1}s] {text}", n + 1, at as u64 / 60, at as u64 % 60);
        at += length;
        s
    };
    lines.iter().enumerate().map(row).collect::<Vec<_>>().join("\n")
}

/// Which lines go, from an answer such as "3-5, 9" or "none".
fn read(answer: &str, n: usize) -> Vec<bool> {
    let mut gone = vec![false; n];
    for part in answer.split([',', '\n', ';']) {
        let mut ends = part.split('-').map(|x| x.trim().parse::<usize>());
        let Some(Ok(a)) = ends.next() else { continue };
        let b = ends.next().and_then(|x| x.ok()).unwrap_or(a);
        if a >= 1 && a <= b && b <= n {
            gone[a - 1..b].fill(true);
        }
    }
    gone
}

/// Pieces of a long recording, and the part of each whose verdict counts.
fn windows(n: usize) -> Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let mut out = vec![];
    let mut from = 0;
    while from < n {
        let to = if n - from <= WINDOW + MARGIN { n } else { from + WINDOW };
        let counts = if from == 0 { 0 } else { from + MARGIN }..if to == n { n } else { to - MARGIN };
        out.push((from..to, counts));
        if to == n {
            break;
        }
        from = to - 2 * MARGIN;
    }
    out
}

fn base(cfg: &Config) -> PathBuf {
    cfg.dir("models").join("editor").join("qwen3.5-4b-q4.gguf")
}

pub fn installed(cfg: &Config) -> bool {
    cfg.llama.is_some() && cfg.editor.is_some()
}
pub fn downloaded(cfg: &Config) -> bool {
    cfg.editor_base.is_some() || base(cfg).is_file()
}

/// Downloads the model, or continues where an earlier download stopped.
pub async fn download(cfg: &Config, ctl: &Ctl) -> Result<()> {
    if downloaded(cfg) {
        return Ok(());
    }
    let file = base(cfg);
    let part = file.with_extension("part");
    tokio::fs::create_dir_all(file.parent().context("no folder")?).await?;
    let mut done = tokio::fs::metadata(&part).await.map_or(0, |m| m.len());
    if done > BASE_SIZE {
        tokio::fs::remove_file(&part).await?;
        done = 0;
    }
    if done < BASE_SIZE {
        let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).build()?;
        let mut r = http
            .get(BASE)
            .header("range", format!("bytes={done}-"))
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .context("het model kon niet worden gedownload; controleer je internetverbinding")?;
        if r.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            done = 0;
        }
        let mut out = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(done > 0)
            .truncate(done == 0)
            .open(&part)
            .await?;
        let broken = "de download is onderbroken; probeer het opnieuw, dan gaat hij verder";
        while let Some(c) =
            tokio::time::timeout(Duration::from_secs(60), r.chunk()).await.context(broken)?.context(broken)?
        {
            ctl.check()?;
            out.write_all(&c).await.context("het model kon niet worden opgeslagen; is de schijf vol?")?;
            done += c.len() as u64;
            (ctl.progress)(done as f64 / BASE_SIZE as f64 * 0.98);
        }
        out.flush().await?;
    }
    let check = part.clone();
    let sha = tokio::task::spawn_blocking(move || -> Result<String> {
        let mut h = Sha256::new();
        std::io::copy(&mut std::fs::File::open(check)?, &mut h)?;
        Ok(hex::encode(h.finalize()))
    })
    .await??;
    if sha != BASE_SHA {
        tokio::fs::remove_file(&part).await.ok();
        bail!("het gedownloade model is beschadigd; probeer het opnieuw");
    }
    tokio::fs::rename(&part, &file).await?;
    Ok(())
}

/// The running model. Stops when it is dropped, which also frees the graphics card.
pub struct Editor {
    child: Child,
    url: String,
    http: reqwest::Client,
}

impl Drop for Editor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Editor {
    pub async fn start(cfg: &Config, ctl: &Ctl) -> Result<Self> {
        let (Some(program), Some(lesson)) = (&cfg.llama, &cfg.editor) else {
            bail!("je eigen AI is niet meegeïnstalleerd");
        };
        let model = cfg.editor_base.clone().unwrap_or_else(|| base(cfg));
        let port = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let log = cfg.dir("tmp").join("editor.log");
        let mut c = command(program, true);
        c.arg("-m").arg(model).arg("--lora").arg(lesson);
        c.args(["--host", "127.0.0.1", "--port", &port.to_string(), "-c", "6144", "-np", "1", "--jinja"]);
        c.args(["-ngl", "99", "-t", &cfg.threads.to_string()]);
        c.env_remove("CUTLINE_SECRET_KEY");
        let out = std::fs::File::create(&log)?;
        c.stdin(Stdio::null()).stderr(out.try_clone()?).stdout(out);
        let child = c.spawn().context("je eigen AI kon niet worden gestart")?;
        let http = reqwest::Client::builder().no_proxy().build()?;
        let mut e = Self { child, url: format!("http://127.0.0.1:{port}"), http };
        let begin = Instant::now();
        loop {
            ctl.check()?;
            if let Some(s) = e.child.try_wait()? {
                bail!("je eigen AI stopte meteen ({s}); {}", last_line(&log));
            }
            let health = e.http.get(format!("{}/health", e.url)).timeout(Duration::from_secs(2)).send().await;
            if health.is_ok_and(|r| r.status().is_success()) {
                return Ok(e);
            }
            if begin.elapsed() > Duration::from_secs(300) {
                bail!("je eigen AI kwam niet op gang; {}", last_line(&log));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    async fn ask(&self, lines: &[Line], ctl: &Ctl) -> Result<Vec<bool>> {
        let body = json!({
            "messages": [{"role": "system", "content": SYSTEM}, {"role": "user", "content": show(lines)}],
            "temperature": 0,
            "max_tokens": 300,
            "chat_template_kwargs": {"enable_thinking": false},
        });
        let call = async {
            let r = self.http.post(format!("{}/v1/chat/completions", self.url)).json(&body).send().await?;
            r.error_for_status()?.json::<Value>().await
        };
        let stop = async {
            while ctl.check().is_ok() {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        };
        let r = tokio::select! {
            r = call => r.context("je eigen AI gaf geen antwoord")?,
            _ = stop => { ctl.check()?; unreachable!() }
        };
        let text = r["choices"][0]["message"]["content"].as_str().ok_or_else(|| anyhow!("leeg antwoord"))?;
        Ok(read(text, lines.len()))
    }

    /// Judges all lines; `true` means it has to go.
    pub async fn judge(&self, lines: &[Line], ctl: &Ctl) -> Result<Vec<bool>> {
        let mut gone = vec![false; lines.len()];
        let parts = windows(lines.len());
        for (i, (seen, counts)) in parts.iter().enumerate() {
            ctl.check()?;
            let verdict = self.ask(&lines[seen.clone()], ctl).await?;
            for k in counts.clone() {
                gone[k] = verdict[k - seen.start];
            }
            (ctl.progress)((i + 1) as f64 / parts.len() as f64);
        }
        // Quiet between two things that go has nothing left to be a pause in.
        for k in 1..lines.len().saturating_sub(1) {
            gone[k] |= lines[k].text.is_none() && gone[k - 1] && gone[k + 1];
        }
        Ok(gone)
    }
}

fn last_line(log: &Path) -> String {
    let text = std::fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("geen melding").chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, start: f64, end: f64) -> Word {
        Word { text: text.into(), start, end }
    }

    #[test]
    fn a_transcript_becomes_lines_as_in_the_training() {
        let words = [
            word("Hallo", 2.0, 2.4),
            word("allemaal.", 2.5, 3.0),
            word("Vandaag", 3.1, 3.5),
            word("eh", 3.6, 3.8),
            word("wacht.", 5.5, 6.0),
        ];
        let l = lines(&words, 0.0, 66.0);
        assert_eq!(
            show(&l),
            "1 [0:00 2.0s] (silence)\n2 [0:02 1.0s] Hallo allemaal.\n3 [0:03 0.7s] Vandaag eh\n4 [0:03 1.7s] (silence)\n5 [0:05 0.5s] wacht.\n6 [0:05 60.0s] (silence)"
        );
        // Only the part that is used counts.
        assert_eq!(lines(&words, 3.05, 4.0).len(), 1);
        assert!(lines(&[], 0.0, 0.5).is_empty());
    }

    #[test]
    fn answers_are_read_strictly() {
        let gone =
            |s: &str| read(s, 6).iter().enumerate().filter(|x| *x.1).map(|x| x.0 + 1).collect::<Vec<_>>();
        assert_eq!(gone("2-3, 6"), [2, 3, 6]);
        for nothing in ["none", "", "5-2", "0-2", "4-99", "the whole thing"] {
            assert!(gone(nothing).is_empty(), "{nothing}");
        }
    }

    #[test]
    fn every_line_of_a_long_stream_is_judged_once() {
        for n in [1, 69, 78, 79, 150, 2000] {
            let mut times = vec![0; n];
            for (seen, counts) in windows(n) {
                assert!(
                    seen.len() <= WINDOW + MARGIN && seen.start <= counts.start && counts.end <= seen.end
                );
                counts.for_each(|k| times[k] += 1);
            }
            assert!(times.iter().all(|t| *t == 1), "{n}: {times:?}");
        }
    }
}
