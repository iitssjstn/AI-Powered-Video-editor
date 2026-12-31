//! Export. Video is rendered in independent chunks: they run in parallel, and finished chunks
//! survive a restart so an interrupted render resumes where it stopped.

use crate::audio::{mixdown, Processed};
use crate::caps::{Capabilities, Encoder, VideoCodec, VAAPI_DEVICE};
use crate::proc::{Cancelled, Ctl, Tools};
use crate::video::FrameRenderer;
use crate::Source;
use anyhow::{anyhow, bail, Context, Result};
use cutline_core::{captions, Timeline, TrackKind};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::Mutex;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    Mp4,
    Mkv,
    Webm,
    Mov,
    Mp3,
    Wav,
    Flac,
    M4a,
    Ogg,
}

impl Container {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::Webm => "webm",
            Self::Mov => "mov",
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::M4a => "m4a",
            Self::Ogg => "ogg",
        }
    }
    pub fn is_audio(self) -> bool {
        !matches!(self, Self::Mp4 | Self::Mkv | Self::Webm | Self::Mov)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    Draft,
    Good,
    High,
    Best,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleMode {
    /// Draw them into the picture.
    Burn,
    /// Add them as a selectable subtitle stream.
    Embed,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ExportSettings {
    pub container: Container,
    pub video_codec: VideoCodec,
    /// Short side in pixels (1080, 1440, 2160, ...). Defaults to the project size.
    pub resolution: Option<u32>,
    /// Frame rate as numerator/denominator. Defaults to the project frame rate.
    pub fps_num: Option<u32>,
    pub fps_den: Option<u32>,
    pub quality: Quality,
    /// Overrides `quality` with a target bitrate.
    pub video_bitrate_kbps: Option<u32>,
    pub audio_bitrate_kbps: u32,
    pub hardware: bool,
    pub subtitles: SubtitleMode,
    /// Normalise the final mix, for example -14 for YouTube.
    pub loudness_lufs: Option<f64>,
    /// Export only this part of the timeline (seconds).
    pub start: Option<f64>,
    pub end: Option<f64>,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            container: Container::Mp4,
            video_codec: VideoCodec::H264,
            resolution: None,
            fps_num: None,
            fps_den: None,
            quality: Quality::High,
            video_bitrate_kbps: None,
            audio_bitrate_kbps: 192,
            hardware: true,
            subtitles: SubtitleMode::Burn,
            loudness_lufs: None,
            start: None,
            end: None,
        }
    }
}

impl ExportSettings {
    pub fn validate(&self) -> Result<()> {
        if self.container == Container::Webm
            && matches!(self.video_codec, VideoCodec::H264 | VideoCodec::H265)
        {
            bail!("WebM ondersteunt alleen VP9 en AV1");
        }
        if self.container == Container::Mov && self.video_codec == VideoCodec::Vp9 {
            bail!("MOV ondersteunt geen VP9");
        }
        if self.resolution.is_some_and(|r| !(144..=4320).contains(&r)) {
            bail!("de resolutie moet tussen 144 en 4320 liggen");
        }
        if self.video_bitrate_kbps.is_some_and(|b| !(100..=400_000).contains(&b)) {
            bail!("de videobitrate moet tussen 100 en 400000 kbit/s liggen");
        }
        if !(32..=512).contains(&self.audio_bitrate_kbps) {
            bail!("de audiobitrate moet tussen 32 en 512 kbit/s liggen");
        }
        if self.loudness_lufs.is_some_and(|l| !(-40.0..=-5.0).contains(&l)) {
            bail!("het volume moet tussen -40 en -5 LUFS liggen");
        }
        if let (Some(n), Some(d)) = (self.fps_num, self.fps_den.or(Some(1))) {
            if n == 0 || d == 0 || !(1.0..=240.0).contains(&(n as f64 / d as f64)) {
                bail!("de beeldsnelheid moet tussen 1 en 240 liggen");
            }
        }
        Ok(())
    }

    pub fn dimensions(&self, tl: &Timeline) -> (u32, u32) {
        let (w, h) = (tl.settings.width, tl.settings.height);
        let Some(r) = self.resolution else { return (w, h) };
        let k = r as f64 / w.min(h) as f64;
        let even = |v: u32| (((v as f64 * k) / 2.0).round() as u32 * 2).max(2);
        (even(w), even(h))
    }

    pub fn fps(&self, tl: &Timeline) -> (u32, u32) {
        match self.fps_num {
            Some(n) => (n, self.fps_den.unwrap_or(1)),
            None => (tl.settings.fps_num, tl.settings.fps_den),
        }
    }
}

fn encoder_args(e: &Encoder, s: &ExportSettings) -> Vec<String> {
    let q = match s.quality {
        Quality::Draft => 0,
        Quality::Good => 1,
        Quality::High => 2,
        Quality::Best => 3,
    };
    let pick = |v: [u32; 4]| v[q].to_string();
    let mut a: Vec<String> = vec!["-c:v".into(), e.name.clone()];
    let mut push = |v: &[&str]| a.extend(v.iter().map(|s| s.to_string()));
    match e.name.as_str() {
        "libx264" => push(&["-preset", if q == 0 { "veryfast" } else { "medium" }]),
        "libx265" => {
            push(&["-preset", if q == 0 { "ultrafast" } else { "fast" }, "-x265-params", "log-level=error"])
        }
        "libsvtav1" => push(&["-preset", if q == 3 { "6" } else { "8" }]),
        "libaom-av1" => push(&["-cpu-used", "6", "-row-mt", "1"]),
        "libvpx-vp9" => {
            push(&["-deadline", "good", "-cpu-used", if q == 0 { "8" } else { "4" }, "-row-mt", "1"])
        }
        n if n.ends_with("_nvenc") => push(&["-preset", "p5"]),
        _ => {}
    }
    if let Some(kbps) = s.video_bitrate_kbps {
        push(&["-b:v", &format!("{kbps}k")]);
        if e.name != "libsvtav1" {
            push(&["-maxrate", &format!("{}k", kbps * 3 / 2), "-bufsize", &format!("{}k", kbps * 2)]);
        }
    } else {
        let hw = pick([32, 27, 22, 18]);
        match e.name.as_str() {
            "libx264" => push(&["-crf", &pick([28, 23, 19, 15])]),
            "libx265" => push(&["-crf", &pick([30, 26, 22, 18])]),
            "libsvtav1" | "libaom-av1" => push(&["-crf", &pick([45, 36, 28, 22])]),
            "libvpx-vp9" => push(&["-crf", &pick([42, 34, 28, 20]), "-b:v", "0"]),
            n if n.ends_with("_nvenc") => push(&["-rc", "vbr", "-cq", &hw, "-b:v", "0"]),
            n if n.ends_with("_qsv") => push(&["-global_quality", &hw]),
            n if n.ends_with("_vaapi") => push(&["-qp", &hw]),
            n if n.ends_with("_amf") => push(&["-rc", "cqp", "-qp_i", &hw, "-qp_p", &hw]),
            n if n.ends_with("_videotoolbox") => push(&["-q:v", &pick([40, 55, 65, 80])]),
            _ => {}
        }
    }
    if e.codec == VideoCodec::H265 {
        push(&["-tag:v", "hvc1"]);
    }
    a
}

pub struct RenderRequest<'a> {
    pub tools: &'a Tools,
    pub caps: &'a Capabilities,
    pub timeline: &'a Timeline,
    pub sources: &'a HashMap<Uuid, Source>,
    pub processed: &'a Processed,
    pub settings: &'a ExportSettings,
    /// Private directory for chunks; reused when the same render is resumed.
    pub work: &'a Path,
    pub out: &'a Path,
    pub parallel: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderReport {
    pub encoder: Option<String>,
    pub width: u32,
    pub height: u32,
    pub duration: f64,
    pub bytes: u64,
    /// Chunks reused from an earlier, interrupted attempt.
    pub resumed_chunks: usize,
}

const CHUNK_SECONDS: f64 = 8.0;

pub fn render(req: &RenderRequest, ctl: &Ctl) -> Result<RenderReport> {
    let s = req.settings;
    s.validate()?;
    let mut tl = req.timeline.clone();
    let start = s.start.unwrap_or(0.0).max(0.0);
    let end = s.end.unwrap_or(f64::MAX).min(tl.duration());
    if end - start < 1e-3 {
        bail!("in dit bereik valt niets te exporteren");
    }
    if s.subtitles != SubtitleMode::Burn {
        for t in tl.tracks.iter_mut().filter(|t| t.kind == TrackKind::Subtitle) {
            t.hidden = true;
        }
    }
    std::fs::create_dir_all(req.work)?;
    let (w, h) = s.dimensions(&tl);
    let mut report = RenderReport {
        encoder: None,
        width: 0,
        height: 0,
        duration: end - start,
        bytes: 0,
        resumed_chunks: 0,
    };

    let audio = req.work.join("mix.mka");
    if !audio.exists() {
        let tmp = req.work.join("mix.partial.mka");
        let share = if s.container.is_audio() { 0.9 } else { 0.08 };
        mixdown(
            req.tools,
            &tl,
            req.sources,
            req.processed,
            (start, end),
            s.loudness_lufs,
            &tmp,
            &ctl.part(0.0, share),
        )?;
        std::fs::rename(&tmp, &audio)?;
    }

    if s.container.is_audio() {
        let mut c = req.tools.command();
        c.arg("-i").arg(&audio);
        let rate = format!("{}k", s.audio_bitrate_kbps);
        match s.container {
            Container::Mp3 => c.args(["-c:a", "libmp3lame", "-b:a", &rate]),
            Container::Wav => c.args(["-c:a", "pcm_s24le", "-rf64", "auto"]),
            Container::Flac => c.args(["-c:a", "flac"]),
            Container::Ogg => c.args(["-c:a", "libopus", "-b:a", &rate]),
            _ => c.args(["-c:a", "aac", "-b:a", &rate]),
        };
        c.arg(req.out);
        req.tools.run(c, end - start, &ctl.part(0.9, 1.0))?;
    } else {
        let encoder = req
            .caps
            .pick(s.video_codec, s.hardware)
            .ok_or_else(|| anyhow!("op dit systeem werkt geen encoder voor {:?}", s.video_codec))?;
        let mut used = encoder;
        let mut result = video_chunks(req, &tl, encoder, (w, h), (start, end), &ctl.part(0.08, 0.97));
        if let Err(e) = &result {
            // GPUs run out of sessions or reject a resolution; the CPU encoder always works.
            if encoder.hardware != "cpu" && !e.is::<Cancelled>() {
                tracing::warn!("{} failed, using software encoding: {e:#}", encoder.name);
                used = req
                    .caps
                    .pick(s.video_codec, false)
                    .context("er is geen encoder voor de processor beschikbaar")?;
                result = video_chunks(req, &tl, used, (w, h), (start, end), &ctl.part(0.08, 0.97));
            }
        }
        let (list, resumed) = result?;
        report.resumed_chunks = resumed;
        report.encoder = Some(used.name.clone());
        (report.width, report.height) = (w, h);
        mux(req, &list, &audio, (start, end), &ctl.part(0.97, 1.0))?;
    }
    report.bytes = std::fs::metadata(req.out)?.len();
    (ctl.progress)(1.0);
    Ok(report)
}

fn video_chunks(
    req: &RenderRequest,
    tl: &Timeline,
    encoder: &Encoder,
    size: (u32, u32),
    (start, end): (f64, f64),
    ctl: &Ctl,
) -> Result<(std::path::PathBuf, usize)> {
    let fps = req.settings.fps(tl);
    let rate = fps.0 as f64 / fps.1 as f64;
    let (first, last) = ((start * rate).round() as i64, (end * rate).round().max(start * rate + 1.0) as i64);
    let per = ((CHUNK_SECONDS * rate).round() as i64).max(1);
    let count = ((last - first + per - 1) / per) as usize;
    let dir = req.work.join(&encoder.name);
    std::fs::create_dir_all(&dir)?;
    let name = |i: usize| format!("{i:06}.mp4");
    let next = AtomicUsize::new(0);
    let frames = AtomicI64::new(0);
    let resumed = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let failure: Mutex<Option<anyhow::Error>> = Mutex::new(None);

    std::thread::scope(|scope| {
        for _ in 0..req.parallel.clamp(1, count.max(1)) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                if i >= count || stop.load(Ordering::SeqCst) {
                    return;
                }
                let from = first + i as i64 * per;
                let to = (from + per).min(last);
                let done = dir.join(name(i));
                if done.exists() {
                    resumed.fetch_add(1, Ordering::SeqCst);
                    let n = frames.fetch_add(to - from, Ordering::SeqCst) + to - from;
                    (ctl.progress)(n as f64 / (last - first) as f64);
                    continue;
                }
                let tmp = dir.join(format!("{i:06}.partial.mp4"));
                let tick = || {
                    if stop.load(Ordering::SeqCst) {
                        bail!(Cancelled);
                    }
                    ctl.check()?;
                    let n = frames.fetch_add(1, Ordering::SeqCst) + 1;
                    (ctl.progress)(n as f64 / (last - first) as f64);
                    Ok(())
                };
                let r = encode_chunk(req, tl, encoder, size, fps, (from, to), &tmp, tick)
                    .and_then(|_| Ok(std::fs::rename(&tmp, &done)?));
                if let Err(e) = r {
                    stop.store(true, Ordering::SeqCst);
                    let mut f = failure.lock().unwrap();
                    if f.as_ref().is_none_or(|old| old.is::<Cancelled>()) {
                        *f = Some(e);
                    }
                    return;
                }
            });
        }
    });
    if let Some(e) = failure.into_inner().unwrap() {
        return Err(e);
    }
    let list = dir.join("list.txt");
    let body: String = (0..count).map(|i| format!("file '{}'\n", name(i))).collect();
    std::fs::write(&list, format!("ffconcat version 1.0\n{body}"))?;
    Ok((list, resumed.load(Ordering::SeqCst)))
}

#[allow(clippy::too_many_arguments)]
fn encode_chunk(
    req: &RenderRequest,
    tl: &Timeline,
    encoder: &Encoder,
    (w, h): (u32, u32),
    fps: (u32, u32),
    (from, to): (i64, i64),
    out: &Path,
    tick: impl Fn() -> Result<()>,
) -> Result<()> {
    let mut c = req.tools.command();
    let vaapi = encoder.hardware == "vaapi";
    if vaapi {
        c.args(["-vaapi_device", VAAPI_DEVICE]);
    }
    let rate = format!("{}/{}", fps.0, fps.1);
    c.args(["-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{w}x{h}"), "-r", &rate, "-i", "pipe:0"]);
    let format = if vaapi { "format=nv12,hwupload" } else { "format=yuv420p" };
    c.args([
        "-vf",
        &format!("scale=out_color_matrix=bt709:out_range=tv:flags=accurate_rnd,{format},setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv"),
    ]);
    c.args(encoder_args(encoder, req.settings));
    c.args([
        "-colorspace",
        "bt709",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
        "-color_range",
        "tv",
    ]);
    c.args(req.tools.thread_args());
    let timescale = (fps.0 as u64 * 512).min(1_000_000_000).to_string();
    c.args(["-video_track_timescale", &timescale, "-f", "mp4"]).arg(out).stdin(Stdio::piped());
    let mut enc = req.tools.spawn(c)?;
    let mut stdin = enc.child.stdin.take().unwrap();
    let mut renderer = FrameRenderer::new(req.tools, tl, req.sources, w, h, fps);

    // Compositing and feeding the encoder overlap by a few frames.
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(3);
    let feeder = std::thread::spawn(move || {
        for f in rx {
            if stdin.write_all(&f).is_err() {
                return;
            }
        }
    });
    let mut result = Ok(());
    for n in from..to {
        result = tick().and_then(|_| renderer.frame(n)).and_then(|f| {
            tx.send(f.data).map_err(|_| anyhow!("de encoder is gestopt: {}", enc.stderr_tail()))
        });
        if result.is_err() {
            break;
        }
    }
    drop(tx);
    if result.is_err() {
        let _ = enc.child.kill();
    }
    let _ = feeder.join();
    result?;
    enc.wait()
}

fn mux(req: &RenderRequest, list: &Path, audio: &Path, (start, end): (f64, f64), ctl: &Ctl) -> Result<()> {
    let s = req.settings;
    let mut c = req.tools.command();
    c.args(["-f", "concat", "-safe", "0", "-i"]).arg(list).arg("-i").arg(audio);
    let mut subs = false;
    if s.subtitles == SubtitleMode::Embed {
        let mut cues = captions::timeline_cues(req.timeline);
        cues.retain(|c| c.end > start && c.start < end);
        for c in &mut cues {
            c.start = (c.start - start).max(0.0);
            c.end -= start;
        }
        if !cues.is_empty() {
            let srt = req.work.join("subs.srt");
            std::fs::write(&srt, captions::to_srt(&cues))?;
            c.arg("-i").arg(srt);
            subs = true;
        }
    }
    c.args(["-map", "0:v:0", "-map", "1:a:0"]);
    if subs {
        c.args(["-map", "2:s:0"]);
        c.args([
            "-c:s",
            match s.container {
                Container::Mkv => "srt",
                Container::Webm => "webvtt",
                _ => "mov_text",
            },
        ]);
    }
    c.args(["-c:v", "copy", "-c:a", if s.container == Container::Webm { "libopus" } else { "aac" }]);
    c.args(["-b:a", &format!("{}k", s.audio_bitrate_kbps), "-t", &format!("{:.6}", end - start)]);
    if matches!(s.container, Container::Mp4 | Container::Mov) {
        c.args(["-movflags", "+faststart"]);
    }
    c.arg(req.out);
    req.tools.run(c, end - start, ctl)
}
