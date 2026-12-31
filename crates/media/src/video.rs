//! Turns timeline frames into pixels: decodes what is needed and composites it.

use crate::compose::{draw, Sprite};
use crate::proc::{read_full, safe_input, Process, Tools};
use crate::{text, Source};
use anyhow::{anyhow, Result};
use cutline_core::{eval, parse_color, Catalog, Clip, Content, Fit, MediaKind, Timeline};
use std::collections::HashMap;
use std::sync::mpsc::{sync_channel, Receiver};
use uuid::Uuid;

/// Seconds decoded before the wanted position, so the frame shown at a cut is the one a
/// player would show and not the next one.
const PREROLL: f64 = 1.0;

/// Sequential frame reader for one clip, resampled to the output frame rate.
struct Decoder {
    frames: Receiver<Vec<u8>>,
    current: Option<Vec<u8>>,
    next_index: i64,
    size: (u32, u32),
    process: Process,
}

impl Decoder {
    #[allow(clippy::too_many_arguments)]
    fn open(
        tools: &Tools,
        src: &Source,
        clip: &Clip,
        from: f64,
        speed: f64,
        fps: (u32, u32),
        first: i64,
        size: (u32, u32),
    ) -> Result<Self> {
        let still = src.probe.info.kind == MediaKind::Image;
        let from = from.clamp(0.0, (src.probe.info.duration - 0.001).max(0.0));
        let preroll = from.min(PREROLL);
        let t = &clip.transform;
        let mut filters = vec![];
        if !still {
            filters.push(format!("setpts=(PTS-{preroll:.6}/TB)/{speed}"));
            filters.push(format!("fps=fps={}/{}:start_time=0:round=near", fps.0, fps.1));
        }
        if t.crop_left + t.crop_right + t.crop_top + t.crop_bottom > 0.0 {
            filters.push(format!(
                "crop=w=iw*{:.6}:h=ih*{:.6}:x=iw*{:.6}:y=ih*{:.6}:exact=1",
                1.0 - t.crop_left - t.crop_right,
                1.0 - t.crop_top - t.crop_bottom,
                t.crop_left,
                t.crop_top
            ));
        }
        filters.push(src.probe.to_rgb(size.0, size.1));
        filters.push("format=rgba".into());
        let mut c = tools.command();
        c.args(tools.thread_args());
        if !still {
            c.args(["-ss", &format!("{:.6}", from - preroll)]);
        }
        c.args(safe_input()).arg("-i").arg(&src.path);
        c.args(["-map", "0:v:0", "-an", "-sn", "-vf", &filters.join(",")]);
        if still {
            c.args(["-frames:v", "1"]);
        }
        c.args(["-f", "rawvideo", "pipe:1"]).stdout(std::process::Stdio::piped());
        let mut process = tools.spawn(c)?;
        let mut out = process.child.stdout.take().unwrap();
        let bytes = size.0 as usize * size.1 as usize * 4;
        let (tx, frames) = sync_channel(3);
        std::thread::spawn(move || loop {
            let mut buf = vec![0u8; bytes];
            match read_full(&mut out, &mut buf) {
                Ok(n) if n == bytes => {
                    if tx.send(buf).is_err() {
                        break;
                    }
                }
                _ => break,
            }
        });
        Ok(Self { frames, current: None, next_index: first, size, process })
    }

    /// Frame for output index `n`; repeats the last frame once the source has ended.
    fn frame(&mut self, n: i64) -> Result<&[u8]> {
        while self.next_index <= n {
            match self.frames.recv() {
                Ok(f) => {
                    self.current = Some(f);
                    self.next_index += 1;
                }
                Err(_) => {
                    if self.current.is_none() {
                        // Reports why decoding failed, or that there was nothing to decode.
                        self.process.wait()?;
                    }
                    self.next_index = i64::MAX;
                }
            }
        }
        self.current.as_deref().ok_or_else(|| anyhow!("op deze plek in de bron is geen beeld"))
    }
}

pub struct FrameRenderer<'a> {
    tools: &'a Tools,
    tl: &'a Timeline,
    sources: &'a HashMap<Uuid, Source>,
    catalog: Catalog,
    pub width: u32,
    pub height: u32,
    pub fps: (u32, u32),
    decoders: HashMap<String, Decoder>,
    sprites: HashMap<(String, Option<usize>), Sprite>,
}

pub fn catalog(sources: &HashMap<Uuid, Source>) -> Catalog {
    sources.iter().map(|(k, v)| (*k, v.probe.info.clone())).collect()
}

impl<'a> FrameRenderer<'a> {
    pub fn new(
        tools: &'a Tools,
        tl: &'a Timeline,
        sources: &'a HashMap<Uuid, Source>,
        width: u32,
        height: u32,
        fps: (u32, u32),
    ) -> Self {
        Self {
            tools,
            tl,
            sources,
            catalog: catalog(sources),
            width,
            height,
            fps,
            decoders: HashMap::new(),
            sprites: HashMap::new(),
        }
    }

    pub fn time(&self, n: i64) -> f64 {
        n as f64 * self.fps.1 as f64 / self.fps.0 as f64
    }

    /// Pixel size to decode a clip at: what the output needs, never wastefully more.
    fn decode_size(&self, clip: &Clip) -> (u32, u32) {
        let info = &self.catalog[&clip.media_id().unwrap()];
        let t = &clip.transform;
        let sw = info.width as f64 * (1.0 - t.crop_left - t.crop_right);
        let sh = info.height as f64 * (1.0 - t.crop_top - t.crop_bottom);
        let (rx, ry) = (self.width as f64 / sw, self.height as f64 / sh);
        let fit = if t.fit == Fit::Contain { rx.min(ry) } else { rx.max(ry) };
        let keys = clip.keyframes.get("scale");
        let scale = keys.map_or(t.scale, |k| k.iter().map(|k| k.value).fold(0.0, f64::max));
        let mut f = fit * scale;
        if keys.is_some() || scale > 1.5 {
            f = f.min(1.0);
        }
        (((sw * f).round() as u32).max(2), ((sh * f).round() as u32).max(2))
    }

    /// Composite output frame `n`. Fastest when called with increasing `n`.
    pub fn frame(&mut self, n: i64) -> Result<Sprite> {
        let t = self.time(n);
        let bg = parse_color(&self.tl.settings.background).unwrap_or([0, 0, 0, 255]);
        let mut canvas = Sprite::solid(self.width, self.height, [bg[0], bg[1], bg[2], 255]);
        let ratio = self.width as f64 / self.tl.settings.width as f64;
        let layers = eval::layers(self.tl, &self.catalog, t);
        for layer in &layers {
            let Some((ti, ci)) = self.tl.find_clip(&layer.clip_id) else { continue };
            let clip = &self.tl.tracks[ti].clips[ci];
            let flip = (clip.transform.flip_h, clip.transform.flip_v);
            let key = clip.effects.chroma_key.as_ref();
            match &clip.content {
                Content::Media { media_id, speed, .. } => {
                    let src =
                        self.sources.get(media_id).ok_or_else(|| anyhow!("bestand {media_id} ontbreekt"))?;
                    let stale = self
                        .decoders
                        .get(&clip.id)
                        .is_some_and(|d| d.next_index != i64::MAX && d.next_index > n + 1);
                    if stale || !self.decoders.contains_key(&clip.id) {
                        let size = self.decode_size(clip);
                        let d = Decoder::open(
                            self.tools,
                            src,
                            clip,
                            layer.source_time,
                            *speed,
                            self.fps,
                            n,
                            size,
                        )?;
                        self.decoders.insert(clip.id.clone(), d);
                    }
                    let d = self.decoders.get_mut(&clip.id).unwrap();
                    let (w, h) = d.size;
                    let data = d
                        .frame(n)
                        .map_err(|e| {
                            e.context(format!(
                                "bij het lezen van '{}' op {:.2} s",
                                clip.name, layer.source_time
                            ))
                        })?
                        .to_vec();
                    draw(&mut canvas, &Sprite { w, h, data }, layer, flip, key, ratio);
                }
                Content::Solid { color } => {
                    let c = parse_color(color).unwrap_or([0, 0, 0, 255]);
                    draw(&mut canvas, &Sprite::solid(2, 2, c), layer, flip, key, ratio);
                }
                Content::Text { text: s, style, words } => {
                    let base = clip.transform.scale.clamp(0.1, 6.0);
                    let key = (clip.id.clone(), layer.active_word);
                    let sprite = self.sprites.entry(key).or_insert_with(|| {
                        text::render(s, style, words, layer.active_word, self.width, self.height, base)
                    });
                    // The sprite is already in output pixels.
                    let k = layer.scale / base / ratio;
                    let mut l = layer.clone();
                    l.w = sprite.w as f64 * k;
                    l.h = sprite.h as f64 * k;
                    draw(&mut canvas, sprite, &l, flip, None, ratio);
                }
            }
        }
        self.decoders.retain(|id, _| layers.iter().any(|l| &l.clip_id == id));
        self.sprites.retain(|(id, _), _| layers.iter().any(|l| &l.clip_id == id));
        Ok(canvas)
    }
}
