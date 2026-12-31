//! Finds out which encoders really work on this machine by encoding a few frames.

use crate::proc::{command, Tools};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::process::Stdio;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    H264,
    H265,
    Av1,
    Vp9,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Encoder {
    pub name: String,
    pub codec: VideoCodec,
    /// cpu, nvidia, intel, vaapi (AMD/Intel on Linux), amd or apple.
    pub hardware: String,
    pub available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Capabilities {
    pub ffmpeg_version: String,
    pub encoders: Vec<Encoder>,
}

const CANDIDATES: [(&str, VideoCodec, &str); 21] = [
    ("h264_nvenc", VideoCodec::H264, "nvidia"),
    ("h264_qsv", VideoCodec::H264, "intel"),
    ("h264_amf", VideoCodec::H264, "amd"),
    ("h264_vaapi", VideoCodec::H264, "vaapi"),
    ("h264_videotoolbox", VideoCodec::H264, "apple"),
    ("libx264", VideoCodec::H264, "cpu"),
    ("hevc_nvenc", VideoCodec::H265, "nvidia"),
    ("hevc_qsv", VideoCodec::H265, "intel"),
    ("hevc_amf", VideoCodec::H265, "amd"),
    ("hevc_vaapi", VideoCodec::H265, "vaapi"),
    ("hevc_videotoolbox", VideoCodec::H265, "apple"),
    ("libx265", VideoCodec::H265, "cpu"),
    ("av1_nvenc", VideoCodec::Av1, "nvidia"),
    ("av1_qsv", VideoCodec::Av1, "intel"),
    ("av1_amf", VideoCodec::Av1, "amd"),
    ("av1_vaapi", VideoCodec::Av1, "vaapi"),
    ("libsvtav1", VideoCodec::Av1, "cpu"),
    ("vp9_qsv", VideoCodec::Vp9, "intel"),
    ("vp9_vaapi", VideoCodec::Vp9, "vaapi"),
    ("libvpx-vp9", VideoCodec::Vp9, "cpu"),
    ("libaom-av1", VideoCodec::Av1, "cpu"),
];

pub const VAAPI_DEVICE: &str = "/dev/dri/renderD128";

impl Capabilities {
    pub fn detect(tools: &Tools) -> Self {
        let text = |args: &[&str]| {
            command(&tools.ffmpeg, false)
                .args(args)
                .stdin(Stdio::null())
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default()
        };
        let version = text(&["-version"]).lines().next().unwrap_or("FFmpeg niet gevonden").to_string();
        let listed = text(&["-hide_banner", "-encoders"]);
        let encoders = CANDIDATES
            .par_iter()
            .map(|(name, codec, hw)| Encoder {
                name: name.to_string(),
                codec: *codec,
                hardware: hw.to_string(),
                available: listed.split_whitespace().any(|w| w == *name) && works(tools, name),
            })
            .collect();
        Self { ffmpeg_version: version, encoders }
    }

    /// Best working encoder: hardware first when allowed, otherwise software.
    pub fn pick(&self, codec: VideoCodec, allow_hardware: bool) -> Option<&Encoder> {
        self.encoders
            .iter()
            .filter(|e| e.available && e.codec == codec)
            .find(|e| allow_hardware && e.hardware != "cpu")
            .or_else(|| self.encoders.iter().find(|e| e.available && e.codec == codec && e.hardware == "cpu"))
    }
}

fn works(tools: &Tools, name: &str) -> bool {
    let mut c = command(&tools.ffmpeg, false);
    c.args(["-hide_banner", "-nostdin", "-loglevel", "error"]);
    let mut filter = "format=yuv420p";
    if name.ends_with("_vaapi") {
        c.args(["-vaapi_device", VAAPI_DEVICE]);
        filter = "format=nv12,hwupload";
    }
    c.args([
        "-f",
        "lavfi",
        "-i",
        "color=s=256x256:r=30:d=0.1",
        "-vf",
        filter,
        "-c:v",
        name,
        "-f",
        "null",
        "-",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    c.status().is_ok_and(|s| s.success())
}
