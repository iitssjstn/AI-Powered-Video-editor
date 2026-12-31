//! Local signal analysis: scenes, motion, picture quality, loudness, silences, repetitions.

use crate::proc::{safe_input, Ctl, Tools};
use anyhow::Result;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Span {
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Scene {
    pub start: f64,
    pub end: f64,
    /// Mean luma 0-1.
    pub brightness: f64,
    /// Relative edge energy; compare within one source.
    pub sharpness: f64,
    /// Mean change between frames, 0-1.
    pub motion: f64,
    /// Perceptual hash of the middle of the scene.
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Issue {
    /// black, dark, overexposed, blurry or frozen.
    pub kind: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Repeat {
    pub first: Span,
    pub again: Span,
    /// visual or speech.
    pub kind: String,
    pub similarity: f64,
}

pub const VISUAL_STEP: f64 = 0.5;
pub const LOUDNESS_RATE: f64 = 20.0;
pub const WAVEFORM_RATE: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VisualAnalysis {
    pub scenes: Vec<Scene>,
    pub issues: Vec<Issue>,
    pub repeats: Vec<Repeat>,
    /// Motion per half second, 0-1.
    pub motion: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AudioAnalysis {
    pub integrated_lufs: Option<f64>,
    pub noise_floor_db: f64,
    pub speech_level_db: f64,
    pub silence_threshold_db: f64,
    pub silences: Vec<Span>,
    /// Moments much louder than their surroundings.
    pub peaks: Vec<Peak>,
    /// RMS level in dB, 20 values per second.
    pub loudness: Vec<i8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Peak {
    pub time: f64,
    pub above_db: f64,
}

const W: usize = 160;
const H: usize = 90;

struct FrameStat {
    diff: f32,
    hist: f32,
    luma: f32,
    sharp: f32,
}

/// One decode pass over the picture.
pub fn visual(tools: &Tools, file: &Path, duration: f64, fps: f64, ctl: &Ctl) -> Result<VisualAnalysis> {
    let rate = fps.clamp(1.0, 30.0);
    let mut c = tools.command();
    c.args(tools.thread_args()).args(safe_input()).arg("-i").arg(file);
    c.args([
        "-map",
        "0:v:0",
        "-an",
        "-vf",
        &format!("fps={rate}:start_time=0,scale={W}:{H}:flags=area,format=rgb24"),
    ]);
    c.args(["-f", "rawvideo", "pipe:1"]);

    let mut stats: Vec<FrameStat> = vec![];
    let mut hashes: Vec<u64> = vec![];
    let mut prev: Vec<f32> = vec![];
    let mut prev_hist = [0f32; 512];
    let total = (duration * rate).max(1.0);
    tools.stream(c, W * H * 3, ctl, |rgb| {
        if rgb.len() < W * H * 3 {
            return;
        }
        let mut hist = [0f32; 512];
        let luma: Vec<f32> = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| {
                hist[(p[0] as usize >> 5) << 6 | (p[1] as usize >> 5) << 3 | p[2] as usize >> 5] += 1.0;
                (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0
            })
            .collect();
        let n = (W * H) as f32;
        let first = prev.is_empty();
        let diff =
            if first { 0.0 } else { luma.iter().zip(&prev).map(|(a, b)| (a - b).abs()).sum::<f32>() / n };
        let hd = if first {
            0.0
        } else {
            hist.iter().zip(&prev_hist).map(|(a, b)| (a - b).abs()).sum::<f32>() / (2.0 * n)
        };
        let mut sharp = 0.0;
        for y in 1..H - 1 {
            for x in 1..W - 1 {
                let i = y * W + x;
                let l = 4.0 * luma[i] - luma[i - 1] - luma[i + 1] - luma[i - W] - luma[i + W];
                sharp += l * l;
            }
        }
        if stats.len().is_multiple_of((rate / 2.0).round().max(1.0) as usize) {
            hashes.push(dhash(&luma));
        }
        stats.push(FrameStat { diff, hist: hd, luma: luma.iter().sum::<f32>() / n, sharp: sharp / n });
        prev = luma;
        prev_hist = hist;
        (ctl.progress)(stats.len() as f64 / total);
    })?;
    let hash_step = (rate / 2.0).round().max(1.0) as usize;
    Ok(summarize_visual(&stats, &hashes, hash_step, rate, duration))
}

fn dhash(luma: &[f32]) -> u64 {
    let mut h = 0u64;
    let cell = |cx: usize, cy: usize| {
        let (x0, y0) = (cx * W / 9, cy * H / 8);
        let mut s = 0.0;
        for y in y0..y0 + H / 8 {
            for x in x0..x0 + W / 9 {
                s += luma[y * W + x];
            }
        }
        s
    };
    for y in 0..8 {
        for x in 0..8 {
            h = h << 1 | (cell(x, y) > cell(x + 1, y)) as u64;
        }
    }
    h
}

fn summarize_visual(
    stats: &[FrameStat],
    hashes: &[u64],
    hash_step: usize,
    rate: f64,
    duration: f64,
) -> VisualAnalysis {
    let n = stats.len();
    let time = |i: usize| (i as f64 / rate).min(duration);
    // A cut is a colour change that stands out from its neighbourhood, so fast motion and
    // flicker do not count.
    let mut cuts = vec![0usize];
    for i in 1..n {
        let s = &stats[i];
        let score = s.hist + s.diff * 2.0;
        let lo = i.saturating_sub(8).max(1);
        let near: Vec<f32> =
            (lo..(i + 9).min(n)).filter(|j| *j != i).map(|j| stats[j].hist + stats[j].diff * 2.0).collect();
        let mean = near.iter().sum::<f32>() / near.len().max(1) as f32;
        let peak = near.iter().fold(0f32, |a, b| a.max(*b));
        if score > 0.35
            && score > mean * 3.0
            && score >= peak
            && (i - cuts[cuts.len() - 1]) as f64 / rate >= 0.4
        {
            cuts.push(i);
        }
    }
    let mean = |a: usize, b: usize, f: &dyn Fn(&FrameStat) -> f32| {
        let s = &stats[a..b.max(a + 1).min(n)];
        (s.iter().map(f).sum::<f32>() / s.len().max(1) as f32) as f64
    };
    let mut scenes = vec![];
    for (k, &a) in cuts.iter().enumerate() {
        if n == 0 {
            break;
        }
        let b = cuts.get(k + 1).copied().unwrap_or(n);
        let mid = ((a + b) / 2 / hash_step).min(hashes.len().saturating_sub(1));
        scenes.push(Scene {
            start: time(a),
            end: if b == n { duration } else { time(b) },
            brightness: mean(a, b, &|s| s.luma),
            sharpness: mean(a, b, &|s| s.sharp),
            motion: mean((a + 1).min(n - 1), b, &|s| s.diff),
            hash: format!("{:016x}", hashes[mid]),
        });
    }
    let mut sharp: Vec<f32> = stats.iter().map(|s| s.sharp).collect();
    sharp.sort_by(f32::total_cmp);
    let median = sharp.get(n / 2).copied().unwrap_or(0.0);
    let mut issues = vec![];
    let mut runs = |kind: &str, min: f64, test: &dyn Fn(&FrameStat) -> bool| {
        let mut from = None;
        for i in 0..=n {
            let hit = stats.get(i).is_some_and(test);
            match (hit, from) {
                (true, None) => from = Some(i),
                (false, Some(a)) => {
                    if (i - a) as f64 / rate >= min {
                        issues.push(Issue { kind: kind.into(), start: time(a), end: time(i) });
                    }
                    from = None;
                }
                _ => {}
            }
        }
    };
    runs("black", 0.3, &|s| s.luma < 0.02 && s.sharp < 1e-4);
    runs("dark", 1.0, &|s| s.luma < 0.09 && !(s.luma < 0.02 && s.sharp < 1e-4));
    runs("overexposed", 1.0, &|s| s.luma > 0.92);
    runs("blurry", 1.0, &|s| s.sharp < median * 0.12 && s.luma >= 0.02);
    runs("frozen", 2.0, &|s| s.diff < 1e-5 && s.luma >= 0.02);
    issues.sort_by(|a, b| a.start.total_cmp(&b.start));

    let hash = |s: &Scene| u64::from_str_radix(&s.hash, 16).unwrap_or(0);
    let mut repeats = vec![];
    for i in 0..scenes.len() {
        for j in (i.saturating_sub(60)..i).rev() {
            let (a, b) = (&scenes[j], &scenes[i]);
            let distance = (hash(a) ^ hash(b)).count_ones();
            let long = a.end - a.start > 1.0 && b.end - b.start > 1.0;
            if long && distance <= 4 && (a.brightness - b.brightness).abs() < 0.05 {
                repeats.push(Repeat {
                    first: Span { start: a.start, end: a.end },
                    again: Span { start: b.start, end: b.end },
                    kind: "visual".into(),
                    similarity: 1.0 - distance as f64 / 64.0,
                });
                break;
            }
        }
    }
    let step = (VISUAL_STEP * rate).round().max(1.0) as usize;
    let motion = stats.chunks(step).map(|c| c.iter().map(|s| s.diff).sum::<f32>() / c.len() as f32).collect();
    VisualAnalysis { scenes, issues, repeats, motion }
}

/// One decode pass over the sound. Also returns waveform peaks (0-255, 50 per second).
pub fn audio(tools: &Tools, file: &Path, duration: f64, ctl: &Ctl) -> Result<(AudioAnalysis, Vec<u8>)> {
    const RATE: usize = 16_000;
    let block = RATE / LOUDNESS_RATE as usize;
    let mut c = tools.command();
    c.args(safe_input()).arg("-i").arg(file);
    c.args(["-map", "0:a:0", "-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "pipe:1"]);
    let (mut loudness, mut wave) = (vec![], vec![]);
    let total = duration * LOUDNESS_RATE;
    let mut carry: Vec<f32> = vec![];
    let per_peak = RATE / WAVEFORM_RATE;
    tools.stream(c, block * 2, &ctl.part(0.0, 0.8), |b| {
        let s: Vec<f32> =
            b.as_chunks::<2>().0.iter().map(|x| i16::from_le_bytes([x[0], x[1]]) as f32 / 32768.0).collect();
        if s.is_empty() {
            return;
        }
        let rms = (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt();
        loudness.push((20.0 * rms.max(1e-5).log10()).round() as i8);
        carry.extend(s);
        while carry.len() >= per_peak {
            let p = carry.drain(..per_peak).fold(0f32, |a, v| a.max(v.abs()));
            wave.push((p * 255.0).round() as u8);
        }
        (ctl.progress)(0.8 * loudness.len() as f64 / total.max(1.0));
    })?;
    let lufs = crate::audio::measure_loudness(tools, file, "").ok().filter(|v| *v > -70.0);
    let mut a = summarize_audio(loudness);
    a.integrated_lufs = lufs;
    Ok((a, wave))
}

pub fn summarize_audio(loudness: Vec<i8>) -> AudioAnalysis {
    let mut sorted: Vec<i8> = loudness.clone();
    sorted.sort();
    let pct =
        |p: f64| sorted.get(((sorted.len().max(1) - 1) as f64 * p) as usize).copied().unwrap_or(-100) as f64;
    let (floor, speech) = (pct(0.1), pct(0.85));
    let threshold = (floor + (speech - floor) * 0.35).clamp(-60.0, -28.0).min(speech - 8.0);
    let silences = silences(&loudness, threshold, 0.35);
    // Loud moments relative to the preceding and following ten seconds.
    let window = (10.0 * LOUDNESS_RATE) as usize;
    let mut peaks: Vec<Peak> = vec![];
    let mut sum = vec![0i64; loudness.len() + 1];
    for (i, v) in loudness.iter().enumerate() {
        sum[i + 1] = sum[i] + (*v as i64).max(-60);
    }
    for i in 0..loudness.len() {
        let (a, b) = (i.saturating_sub(window), (i + window).min(loudness.len()));
        let mean = (sum[b] - sum[a]) as f64 / (b - a) as f64;
        let above = loudness[i] as f64 - mean;
        let t = i as f64 / LOUDNESS_RATE;
        if above >= 12.0 && loudness[i] > -25 {
            match peaks.last_mut() {
                Some(p) if t - p.time < 2.0 => {
                    if above > p.above_db {
                        *p = Peak { time: t, above_db: above };
                    }
                }
                _ => peaks.push(Peak { time: t, above_db: above }),
            }
        }
    }
    AudioAnalysis {
        integrated_lufs: None,
        noise_floor_db: floor,
        speech_level_db: speech,
        silence_threshold_db: threshold,
        silences,
        peaks,
        loudness,
    }
}

/// Stretches below `threshold` dB lasting at least `min` seconds. Blips up to 100 ms inside a
/// silence do not interrupt it.
pub fn silences(loudness: &[i8], threshold: f64, min: f64) -> Vec<Span> {
    let mut out: Vec<Span> = vec![];
    let mut from: Option<usize> = None;
    for i in 0..=loudness.len() {
        let quiet = loudness.get(i).is_some_and(|v| (*v as f64) < threshold);
        match (quiet, from) {
            (true, None) => from = Some(i),
            (false, Some(a)) => {
                let s = Span { start: a as f64 / LOUDNESS_RATE, end: i as f64 / LOUDNESS_RATE };
                match out.last_mut() {
                    Some(p) if s.start - p.end <= 0.1 => p.end = s.end,
                    _ => out.push(s),
                }
                from = None;
            }
            _ => {}
        }
    }
    out.retain(|s| s.end - s.start >= min - 1e-9);
    out
}
