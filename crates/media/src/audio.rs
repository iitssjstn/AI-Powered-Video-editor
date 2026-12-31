//! Streaming audio mixdown using the same gain curves as the preview.

use crate::proc::{read_full, safe_input, Ctl, Process, Tools};
use crate::Source;
use anyhow::{anyhow, Result};
use cutline_core::{eval, eval::db_to_gain, AudioProcessing, Clip, Content, Timeline};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Stdio};
use uuid::Uuid;

pub const RATE: usize = 48_000;
/// Samples per mix block; gains are interpolated within a block (5 ms).
const BLOCK: usize = 240;

/// Filter chain for source-level clean-up (without loudness normalisation).
pub fn processing_filter(p: &AudioProcessing) -> Vec<String> {
    let mut f = vec![];
    if p.denoise > 0.0 {
        f.push("highpass=f=60".into());
        f.push(format!("afftdn=nr={:.1}:nf=-35:tn=1", 6.0 + p.denoise * 30.0));
    }
    if p.voice_enhance {
        f.push("highpass=f=85".into());
        f.push("equalizer=f=250:t=q:w=1:g=-2".into());
        f.push("equalizer=f=3500:t=q:w=1:g=3".into());
        f.push("acompressor=threshold=-21dB:ratio=3:attack=8:release=180:makeup=2".into());
    }
    f
}

pub fn measure_loudness(tools: &Tools, path: &Path, prefix: &str) -> Result<f64> {
    let filter = format!("{prefix}{}ebur128=framelog=quiet", if prefix.is_empty() { "" } else { "," });
    let mut args: Vec<&str> = safe_input().to_vec();
    let p = path.to_string_lossy();
    args.extend(["-i", &p, "-map", "0:a:0", "-af", &filter, "-f", "null", "-"]);
    let text = tools.measure(&args)?;
    text.lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix("I:")?.trim().strip_suffix("LUFS")?.trim().parse().ok())
        .ok_or_else(|| anyhow!("het volume kon niet worden gemeten"))
}

/// Renders a cleaned-up copy of a source's audio track. The original is only read.
pub fn process_source(tools: &Tools, src: &Source, p: &AudioProcessing, out: &Path, ctl: &Ctl) -> Result<()> {
    let mut chain = vec![src.probe.to_stereo().to_string()];
    chain.extend(processing_filter(p));
    if p.normalize {
        let lufs = measure_loudness(tools, &src.path, &chain.join(","))?;
        if lufs > -70.0 {
            chain.push(format!("volume={:.2}dB", (-16.0 - lufs).clamp(-30.0, 30.0)));
        }
    }
    chain.push("alimiter=limit=0.89:level=false".into());
    let mut c = tools.command();
    c.args(safe_input()).arg("-i").arg(&src.path);
    c.args([
        "-map",
        "0:a:0",
        "-vn",
        "-af",
        &chain.join(","),
        "-ar",
        "48000",
        "-c:a",
        "flac",
        "-sample_fmt",
        "s16",
        "-f",
        "flac",
    ]);
    c.arg(out);
    tools.run(c, src.probe.info.duration, ctl)
}

fn tempo(speed: f64) -> String {
    // atempo handles 0.5-100; chain it for slower speeds.
    let mut s = speed;
    let mut f = vec![];
    while s < 0.5 {
        f.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    f.push(format!("atempo={s:.6}"));
    f.join(",")
}

struct Voice {
    out: ChildStdout,
    _process: Process,
}

impl Voice {
    fn open(tools: &Tools, src: &Source, file: Option<&PathBuf>, clip: &Clip, from: f64) -> Result<Self> {
        let speed = clip.speed();
        let mut c = tools.command();
        c.args(["-ss", &format!("{:.6}", from.max(0.0))]).args(safe_input());
        c.arg("-i").arg(file.unwrap_or(&src.path));
        let mut f = vec![if file.is_some() { "aresample=48000" } else { src.probe.to_stereo() }.to_string()];
        // Audio may start later than the video in the container; keep it in sync.
        f.push("aresample=async=1:first_pts=0".into());
        if (speed - 1.0).abs() > 1e-6 {
            f.push(tempo(speed));
        }
        c.args([
            "-map",
            "0:a:0",
            "-vn",
            "-af",
            &f.join(","),
            "-f",
            "f32le",
            "-ac",
            "2",
            "-ar",
            "48000",
            "pipe:1",
        ]);
        c.stdout(Stdio::piped());
        let mut process = tools.spawn(c)?;
        Ok(Self { out: process.child.stdout.take().unwrap(), _process: process })
    }
}

/// Where processed copies of source audio live, keyed by media and processing settings.
pub type Processed = HashMap<(Uuid, String), PathBuf>;

pub fn processing_key(p: &AudioProcessing) -> String {
    format!("d{:.2}v{}n{}", p.denoise, p.voice_enhance as u8, p.normalize as u8)
}

#[allow(clippy::too_many_arguments)]
/// Mixes the timeline between `start` and `end` seconds and hands out interleaved f32 blocks.
pub fn mix(
    tools: &Tools,
    tl: &Timeline,
    sources: &HashMap<Uuid, Source>,
    processed: &Processed,
    start: f64,
    end: f64,
    ctl: &Ctl,
    mut sink: impl FnMut(&[f32]) -> Result<()>,
) -> Result<()> {
    struct Item<'a> {
        track: &'a cutline_core::Track,
        index: usize,
        from: f64,
        to: f64,
        voice: Option<Voice>,
    }
    let mut items: Vec<Item> = vec![];
    for track in &tl.tracks {
        if !eval::track_audible(tl, track) {
            continue;
        }
        for (index, c) in track.clips.iter().enumerate() {
            let has_audio =
                c.media_id().and_then(|m| sources.get(&m)).is_some_and(|s| s.probe.info.has_audio);
            let to = c.end() + eval::audio_tail(tl, track, index);
            if has_audio && !c.audio.muted && to > start && c.start < end {
                items.push(Item { track, index, from: c.start, to, voice: None });
            }
        }
    }
    let total = ((end - start) * RATE as f64).round() as usize;
    let master = db_to_gain(tl.master_volume_db);
    let mut buf = vec![0f32; BLOCK * 2];
    let mut raw = vec![0u8; BLOCK * 8];
    let mut done = 0;
    while done < total {
        if done % (RATE / BLOCK * BLOCK) == 0 {
            ctl.check()?;
            (ctl.progress)(done as f64 / total as f64);
        }
        let n = BLOCK.min(total - done);
        buf.fill(0.0);
        let t0 = start + done as f64 / RATE as f64;
        let t1 = t0 + n as f64 / RATE as f64;
        items.retain(|i| i.to > t0);
        for item in items.iter_mut().filter(|i| i.from < t1) {
            let clip = &item.track.clips[item.index];
            // Sample-accurate start inside the block.
            let offset = (((item.from - t0) * RATE as f64).round().max(0.0) as usize).min(n);
            if offset == n {
                continue;
            }
            if item.voice.is_none() {
                let Content::Media { media_id, source_in, speed } = &clip.content else { continue };
                let src = &sources[media_id];
                let file = processed.get(&(*media_id, processing_key(&clip.audio.processing)));
                let at = source_in + (t0 + offset as f64 / RATE as f64 - clip.start) * speed;
                item.voice = Some(Voice::open(tools, src, file, clip, at)?);
            }
            let bytes = &mut raw[..(n - offset) * 8];
            let got = read_full(&mut item.voice.as_mut().unwrap().out, bytes)?;
            let gain = |t: f64| {
                let g = eval::clip_gain(tl, item.track, item.index, t)
                    * db_to_gain(item.track.volume_db)
                    * master;
                let a = eval::pan_matrix(clip.prop("pan", t - clip.start));
                let b = eval::pan_matrix(item.track.pan);
                // Clip pan followed by track pan.
                [
                    g * (b[0] * a[0] + b[1] * a[2]),
                    g * (b[0] * a[1] + b[1] * a[3]),
                    g * (b[2] * a[0] + b[3] * a[2]),
                    g * (b[2] * a[1] + b[3] * a[3]),
                ]
            };
            let (g0, g1) = (gain(t0.max(item.from)), gain(t1.min(item.to) - 1e-5));
            for (i, s) in bytes[..got / 8 * 8].as_chunks::<8>().0.iter().enumerate() {
                let k = i as f64 / (n - offset) as f64;
                let g = |j: usize| (g0[j] + (g1[j] - g0[j]) * k) as f32;
                let l = f32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                let r = f32::from_le_bytes([s[4], s[5], s[6], s[7]]);
                buf[(offset + i) * 2] += l * g(0) + r * g(1);
                buf[(offset + i) * 2 + 1] += l * g(2) + r * g(3);
            }
        }
        sink(&buf[..n * 2])?;
        done += n;
    }
    Ok(())
}

/// Mixes to a lossless intermediate, optionally normalised to `lufs`, with a peak limiter.
#[allow(clippy::too_many_arguments)]
pub fn mixdown(
    tools: &Tools,
    tl: &Timeline,
    sources: &HashMap<Uuid, Source>,
    processed: &Processed,
    (start, end): (f64, f64),
    lufs: Option<f64>,
    out: &Path,
    ctl: &Ctl,
) -> Result<()> {
    let raw = out.with_extension("raw.mka");
    let encode = |filter: &str, target: &Path, piped: bool| {
        let mut c = tools.command();
        if piped {
            c.args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i", "pipe:0"]).stdin(Stdio::piped());
        } else {
            c.arg("-i").arg(&raw);
        }
        c.args(["-af", filter, "-c:a", "pcm_f32le", "-f", "matroska"]).arg(target);
        c
    };
    const LIMIT: &str = "alimiter=limit=0.97:level=false:attack=2:release=60";
    let first = if lufs.is_some() { (&raw as &Path, "anull") } else { (out, LIMIT) };
    let mut enc = tools.spawn(encode(first.1, first.0, true))?;
    let mut stdin = std::io::BufWriter::with_capacity(1 << 18, enc.child.stdin.take().unwrap());
    let result = mix(tools, tl, sources, processed, start, end, &ctl.part(0.0, 0.9), |b| {
        for v in b {
            stdin.write_all(&v.to_le_bytes())?;
        }
        Ok(())
    });
    drop(stdin);
    result?;
    enc.wait()?;
    if let Some(target) = lufs {
        let now = measure_loudness(tools, &raw, "")?;
        let gain = if now > -70.0 { (target - now).clamp(-40.0, 40.0) } else { 0.0 };
        tools.run(
            encode(&format!("volume={gain:.2}dB,{LIMIT}"), out, false),
            end - start,
            &ctl.part(0.9, 1.0),
        )?;
        std::fs::remove_file(&raw).ok();
    }
    Ok(())
}
