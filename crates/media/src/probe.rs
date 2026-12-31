use crate::proc::{command, safe_input, Tools};
use anyhow::{bail, Context, Result};
use cutline_core::{MediaInfo, MediaKind};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Probe {
    pub info: MediaInfo,
    pub format: String,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub fps: f64,
    pub fps_num: u32,
    pub fps_den: u32,
    pub bit_rate: u64,
    pub sample_rate: u32,
    pub channels: u32,
    pub color_matrix: String,
    pub hdr: bool,
}

fn rational(s: &str) -> Option<(u32, u32)> {
    let (n, d) = s.split_once('/')?;
    let (n, d): (u32, u32) = (n.parse().ok()?, d.parse().ok()?);
    (n > 0 && d > 0).then_some((n, d))
}

pub fn probe(tools: &Tools, path: &Path) -> Result<Probe> {
    let out = command(&tools.ffprobe, false)
        .args(["-v", "error", "-of", "json", "-show_format", "-show_streams"])
        .args(safe_input())
        .arg(path)
        .output()
        .context("FFprobe kon niet worden gestart")?;
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr);
        // The message can contain the storage path; keep only the reason.
        let reason =
            e.lines().last().and_then(|l| l.rsplit(": ").next()).unwrap_or("unknown error").to_string();
        bail!("geen leesbaar mediabestand ({reason})");
    }
    let v: Value = serde_json::from_slice(&out.stdout)?;
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let of = |kind: &str| {
        streams.iter().find(|s| s["codec_type"] == kind && s["disposition"]["attached_pic"] != 1)
    };
    let (video, audio) = (of("video"), of("audio"));
    if video.is_none() && audio.is_none() {
        bail!("het bestand bevat geen video, geluid of afbeelding");
    }
    let num = |v: &Value| v.as_str().and_then(|s| s.parse::<f64>().ok()).or(v.as_f64()).unwrap_or(0.0);
    let format = v["format"]["format_name"].as_str().unwrap_or("").to_string();
    let codec = |s: Option<&Value>| s.and_then(|s| s["codec_name"].as_str()).map(String::from);
    let duration = num(&v["format"]["duration"])
        .max(video.map_or(0.0, |s| num(&s["duration"])))
        .max(audio.map_or(0.0, |s| num(&s["duration"])));
    let still = video.is_some()
        && audio.is_none()
        && (format.ends_with("_pipe") || format == "image2" || (format != "gif" && duration == 0.0));

    let (mut width, mut height, mut fps, mut hdr) = (0u32, 0u32, (30, 1), false);
    let mut matrix = String::from("bt709");
    if let Some(s) = video {
        let (w, h) = (num(&s["width"]), num(&s["height"]));
        let sar = s["sample_aspect_ratio"].as_str().and_then(|x| {
            let (a, b) = x.split_once(':')?;
            let r = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
            (r.is_finite() && r > 0.0).then_some(r)
        });
        let (mut w, mut h) = ((w * sar.unwrap_or(1.0)).round() as u32, h as u32);
        let rotation = s["side_data_list"]
            .as_array()
            .and_then(|l| l.iter().find_map(|d| d["rotation"].as_f64()))
            .unwrap_or(0.0);
        if (rotation.abs() / 90.0).round() as i64 % 2 == 1 {
            std::mem::swap(&mut w, &mut h);
        }
        (width, height) = (w, h);
        fps = ["avg_frame_rate", "r_frame_rate"]
            .iter()
            .find_map(|k| rational(s[*k].as_str()?))
            .filter(|(n, d)| (0.5..=300.0).contains(&(*n as f64 / *d as f64)))
            .unwrap_or((30, 1));
        matrix = match s["color_space"].as_str() {
            Some("bt470bg" | "smpte170m") => "bt601",
            Some("bt2020nc" | "bt2020c") => "bt2020",
            Some("bt709") => "bt709",
            // Untagged: follow the convention players use.
            _ if s["pix_fmt"].as_str().is_some_and(|p| p.starts_with("yuvj")) => "bt601",
            _ if h < 720 && w < 1280 => "bt601",
            _ => "bt709",
        }
        .into();
        hdr = matches!(s["color_transfer"].as_str(), Some("smpte2084" | "arib-std-b67"));
        if width == 0 || height == 0 {
            bail!("de video heeft geen geldige afmetingen");
        }
    }
    if !still && duration <= 0.0 {
        bail!("de duur van het bestand kon niet worden bepaald");
    }
    Ok(Probe {
        info: MediaInfo {
            kind: match (video, still) {
                (Some(_), true) => MediaKind::Image,
                (Some(_), false) => MediaKind::Video,
                _ => MediaKind::Audio,
            },
            duration: if still { 0.0 } else { duration },
            width,
            height,
            has_audio: audio.is_some(),
        },
        format,
        video_codec: codec(video),
        audio_codec: codec(audio),
        fps: fps.0 as f64 / fps.1 as f64,
        fps_num: fps.0,
        fps_den: fps.1,
        bit_rate: num(&v["format"]["bit_rate"]) as u64,
        sample_rate: audio.map_or(0.0, |s| num(&s["sample_rate"])) as u32,
        channels: audio.map_or(0.0, |s| num(&s["channels"])) as u32,
        color_matrix: matrix,
        hdr,
    })
}

impl Probe {
    /// Filter that brings any source to SDR RGB at the given size.
    pub fn to_rgb(&self, w: u32, h: u32) -> String {
        if self.hdr {
            return format!(
                "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=hable:desat=0,\
                 zscale=t=bt709:m=gbr:r=pc,scale={w}:{h}:flags=bicubic"
            );
        }
        format!(
            "scale={w}:{h}:flags=bicubic+accurate_rnd+full_chroma_int:in_color_matrix={}",
            self.color_matrix
        )
    }

    /// Filter that yields 48 kHz stereo; mono keeps its level in both channels.
    pub fn to_stereo(&self) -> &'static str {
        if self.channels == 1 {
            "aresample=48000,pan=stereo|c0=c0|c1=c0"
        } else {
            "aresample=48000,aformat=channel_layouts=stereo"
        }
    }
}
