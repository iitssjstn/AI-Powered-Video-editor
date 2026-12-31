//! Running FFmpeg with cancellation, progress and readable errors.

use anyhow::{anyhow, bail, Context, Result};
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Demuxers accepted for user files. Playlist formats are left out on purpose: they can make
/// FFmpeg open other files or URLs.
const FORMATS: &str = "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpegts,mpeg,mpegvideo,flv,asf,mxf,\
ogg,wav,w64,mp3,aac,flac,aiff,caf,amr,ac3,eac3,h264,hevc,ivf,gif,\
image2,png_pipe,jpeg_pipe,webp_pipe,bmp_pipe,tiff_pipe";

#[derive(Debug, Clone)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    /// Threads per FFmpeg process; 0 lets FFmpeg decide.
    pub threads: usize,
    /// Run at low priority so the editor stays responsive.
    pub background: bool,
}

impl Default for Tools {
    fn default() -> Self {
        Self { ffmpeg: "ffmpeg".into(), ffprobe: "ffprobe".into(), threads: 0, background: true }
    }
}

/// Handle through which a long operation reports progress and learns about cancellation.
#[derive(Clone)]
pub struct Ctl {
    pub cancel: Arc<AtomicBool>,
    pub progress: Arc<dyn Fn(f64) + Send + Sync>,
}

impl Default for Ctl {
    fn default() -> Self {
        Self { cancel: Arc::default(), progress: Arc::new(|_| {}) }
    }
}

#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("geannuleerd")
    }
}
impl std::error::Error for Cancelled {}

impl Ctl {
    pub fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            bail!(Cancelled);
        }
        Ok(())
    }
    /// A child handle whose 0-1 progress maps to `from..to` of this one.
    pub fn part(&self, from: f64, to: f64) -> Ctl {
        let parent = self.progress.clone();
        Ctl {
            cancel: self.cancel.clone(),
            progress: Arc::new(move |p| parent(from + (to - from) * p.clamp(0.0, 1.0))),
        }
    }
}

/// Input options that keep FFmpeg confined to the given local file.
pub fn safe_input() -> [&'static str; 4] {
    ["-protocol_whitelist", "file,pipe", "-format_whitelist", FORMATS]
}

/// Child process that is killed when dropped and keeps the tail of its stderr.
pub struct Process {
    pub child: Child,
    stderr: Arc<Mutex<Vec<String>>>,
    reader: Option<JoinHandle<()>>,
}

impl Process {
    pub fn wait(&mut self) -> Result<()> {
        let status = self.child.wait()?;
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
        if !status.success() {
            return Err(anyhow!("FFmpeg gaf een fout ({status}): {}", self.stderr_tail()));
        }
        Ok(())
    }
    pub fn stderr_tail(&self) -> String {
        self.stderr.lock().unwrap().join(" | ")
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A command that never opens a console window. `background` lowers its priority.
pub fn command(program: &std::path::Path, background: bool) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        let mut c = Command::new(program);
        c.creation_flags(CREATE_NO_WINDOW | if background { BELOW_NORMAL_PRIORITY_CLASS } else { 0 });
        c
    }
    #[cfg(not(windows))]
    if background {
        let mut c = Command::new("nice");
        c.args(["-n", "10"]).arg(program);
        c
    } else {
        Command::new(program)
    }
}

impl Tools {
    pub fn command(&self) -> Command {
        let mut c = command(&self.ffmpeg, self.background);
        c.args(["-hide_banner", "-nostdin", "-y", "-loglevel", "error"]);
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        c
    }

    pub fn thread_args(&self) -> [String; 2] {
        ["-threads".into(), self.threads.to_string()]
    }

    pub fn spawn(&self, mut cmd: Command) -> Result<Process> {
        let mut child = cmd.spawn().context("FFmpeg kon niet worden gestart")?;
        let stderr = Arc::new(Mutex::new(Vec::<String>::new()));
        let reader = child.stderr.take().map(|pipe| {
            let sink = stderr.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(|l| l.ok()) {
                    let mut s = sink.lock().unwrap();
                    if s.len() >= 8 {
                        s.remove(0);
                    }
                    s.push(line.chars().take(400).collect());
                }
            })
        });
        Ok(Process { child, stderr, reader })
    }

    /// Runs to completion. `duration` (seconds of output) turns `-progress` into 0-1 values.
    pub fn run(&self, mut cmd: Command, duration: f64, ctl: &Ctl) -> Result<()> {
        cmd.args(["-progress", "pipe:1"]).stdout(Stdio::piped());
        let mut p = self.spawn(cmd)?;
        let out = p.child.stdout.take().unwrap();
        for line in BufReader::new(out).lines().map_while(|l| l.ok()) {
            ctl.check()?;
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) {
                if duration > 0.0 {
                    (ctl.progress)((us / 1e6 / duration).clamp(0.0, 1.0));
                }
            }
        }
        p.wait()
    }

    /// Runs and feeds stdout to `sink` in blocks of exactly `block` bytes (last may be short).
    pub fn stream(
        &self,
        mut cmd: Command,
        block: usize,
        ctl: &Ctl,
        mut sink: impl FnMut(&[u8]),
    ) -> Result<()> {
        cmd.stdout(Stdio::piped());
        let mut p = self.spawn(cmd)?;
        let mut out = p.child.stdout.take().unwrap();
        let mut buf = vec![0u8; block];
        loop {
            ctl.check()?;
            let n = read_full(&mut out, &mut buf)?;
            if n > 0 {
                sink(&buf[..n]);
            }
            if n < block {
                break;
            }
        }
        p.wait()
    }

    /// Runs and returns stderr at info level, for filters that print measurements.
    pub fn measure(&self, args: &[&str]) -> Result<String> {
        let out = command(&self.ffmpeg, self.background)
            .args(["-hide_banner", "-nostdin", "-loglevel", "info", "-nostats"])
            .args(args)
            .stdin(Stdio::null())
            .output()?;
        let text = String::from_utf8_lossy(&out.stderr).into_owned();
        if !out.status.success() {
            let tail: Vec<&str> = text.lines().rev().take(4).collect();
            bail!("FFmpeg gaf een fout: {}", tail.join(" | "));
        }
        Ok(text)
    }
}

pub fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}
