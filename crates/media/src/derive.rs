//! Files derived from a source: proxy, thumbnails. Originals are never written to.

use crate::proc::{safe_input, Ctl, Tools};
use crate::Source;
use anyhow::Result;
use cutline_core::MediaKind;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Low-resolution, frequently keyframed copy for smooth scrubbing.
pub fn proxy(tools: &Tools, src: &Source, height: u32, out: &Path, ctl: &Ctl) -> Result<()> {
    let info = &src.probe.info;
    let mut c = tools.command();
    c.args(tools.thread_args()).args(safe_input()).arg("-i").arg(&src.path);
    if info.kind == MediaKind::Video {
        let k = (height as f64 / info.width.min(info.height) as f64).min(1.0);
        let even = |v: u32| (((v as f64 * k) / 2.0).round() as u32 * 2).max(2);
        let filter = format!(
            "{},scale=out_color_matrix=bt709:out_range=tv,format=yuv420p",
            src.probe.to_rgb(even(info.width), even(info.height)) + ",format=gbrp"
        );
        let mut fps = (src.probe.fps_num, src.probe.fps_den);
        if src.probe.fps > 61.0 {
            fps = (60, 1);
        }
        let gop = (src.probe.fps.min(60.0) / 2.0).round().max(1.0).to_string();
        c.args(["-map", "0:v:0", "-vf", &filter, "-r", &format!("{}/{}", fps.0, fps.1)]);
        c.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "21", "-bf", "0", "-g", &gop]);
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
    } else {
        c.arg("-vn");
    }
    if info.has_audio {
        let f = format!("{},aresample=async=1:first_pts=0", src.probe.to_stereo());
        c.args(["-map", "0:a:0", "-af", &f, "-c:a", "aac", "-b:a", "160k"]);
    }
    c.args(["-sn", "-dn", "-movflags", "+faststart", "-f", "mp4"]).arg(out);
    tools.run(c, info.duration, ctl)
}

/// Browser-friendly copy of a still image.
pub fn still(tools: &Tools, src: &Source, max: u32, out: &Path) -> Result<()> {
    let i = &src.probe.info;
    let k = (max as f64 / i.width.max(i.height) as f64).min(1.0);
    let (w, h) = (((i.width as f64 * k) as u32).max(1), ((i.height as f64 * k) as u32).max(1));
    let mut c = tools.command();
    c.args(safe_input()).arg("-i").arg(&src.path);
    c.args(["-map", "0:v:0", "-frames:v", "1", "-vf", &format!("{},format=rgba", src.probe.to_rgb(w, h))]);
    c.args(["-c:v", "png", "-f", "image2pipe"]).arg(out);
    tools.run(c, 0.0, &Ctl::default())
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Filmstrip {
    /// Seconds between tiles.
    pub interval: f64,
    pub columns: u32,
    pub count: u32,
    pub tile_width: u32,
    pub tile_height: u32,
}

/// One JPEG with evenly spaced frames, used for timeline thumbnails and scrubbing.
pub fn filmstrip(
    tools: &Tools,
    file: &Path,
    w: u32,
    h: u32,
    duration: f64,
    out: &Path,
    ctl: &Ctl,
) -> Result<Filmstrip> {
    let interval = (duration / 240.0).max(1.0);
    let count = (duration / interval).ceil().max(1.0) as u32;
    let columns = count.min(20);
    let th = 90;
    let tw = (((w as f64 / h as f64 * th as f64) / 2.0).round() as u32 * 2).clamp(2, 480);
    let mut c = tools.command();
    c.args(tools.thread_args()).args(["-skip_frame", "nokey"]).args(safe_input()).arg("-i").arg(file);
    let vf = format!(
        "fps=1/{interval}:start_time=0:round=down,tpad=stop_mode=clone:stop=2,scale={tw}:{th},tile={columns}x{}",
        count.div_ceil(columns)
    );
    c.args(["-an", "-vf", &vf, "-frames:v", "1", "-q:v", "5", "-f", "mjpeg"]).arg(out);
    tools.run(c, duration, ctl)?;
    Ok(Filmstrip { interval, columns, count, tile_width: tw, tile_height: th })
}

/// JPEG of a single source moment, scaled to fit `max` pixels.
pub fn still_at(tools: &Tools, src: &Source, time: f64, max: u32) -> Result<Vec<u8>> {
    let i = &src.probe.info;
    let k = (max as f64 / i.width.max(i.height) as f64).min(1.0);
    let even = |v: u32| (((v as f64 * k) / 2.0).round() as u32 * 2).max(2);
    let mut c = tools.command();
    if i.kind == MediaKind::Video {
        c.args(["-ss", &format!("{:.3}", time.clamp(0.0, (i.duration - 0.1).max(0.0)))]);
    }
    c.args(safe_input()).arg("-i").arg(&src.path);
    let vf = format!("{},format=yuvj420p", src.probe.to_rgb(even(i.width), even(i.height)));
    c.args([
        "-map",
        "0:v:0",
        "-frames:v",
        "1",
        "-vf",
        &vf,
        "-c:v",
        "mjpeg",
        "-q:v",
        "4",
        "-f",
        "image2pipe",
        "pipe:1",
    ]);
    let mut out = vec![];
    tools.stream(c, 1 << 16, &Ctl::default(), |b| out.extend_from_slice(b))?;
    anyhow::ensure!(!out.is_empty(), "geen beeld op {time:.2} s");
    Ok(out)
}
