//! What a moment on the timeline looks and sounds like.
//!
//! `frontend/src/engine/eval.ts` is a line-by-line port used by the realtime preview;
//! `frontend/src/engine/eval.test.ts` checks it against fixtures generated from this file.

use crate::model::*;
use serde::Serialize;
use std::f64::consts::FRAC_PI_2;

const EPS: f64 = 1e-6;
/// Seconds a text entrance animation takes.
const TEXT_ANIM: f64 = 0.2;

pub fn ease(e: Easing, p: f64) -> f64 {
    match e {
        Easing::Linear => p,
        Easing::Hold => 0.0,
        Easing::EaseIn => p * p,
        Easing::EaseOut => 1.0 - (1.0 - p) * (1.0 - p),
        Easing::EaseInOut => p * p * (3.0 - 2.0 * p),
    }
}

pub fn interpolate(keys: &[Keyframe], t: f64) -> Option<f64> {
    let first = keys.first()?;
    if t <= first.time {
        return Some(first.value);
    }
    for pair in keys.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if t < b.time {
            let p = (t - a.time) / (b.time - a.time).max(1e-9);
            return Some(a.value + (b.value - a.value) * ease(a.easing, p));
        }
    }
    keys.last().map(|k| k.value)
}

impl Clip {
    /// Animated value of a property at `local` seconds after the clip start.
    pub fn prop(&self, name: &str, local: f64) -> f64 {
        if let Some(v) = self.keyframes.get(name).and_then(|k| interpolate(k, local)) {
            return v;
        }
        match name {
            "x" => self.transform.x,
            "y" => self.transform.y,
            "scale" => self.transform.scale,
            "rotation" => self.transform.rotation,
            "opacity" => self.transform.opacity,
            "exposure" => self.color.exposure,
            "brightness" => self.color.brightness,
            "contrast" => self.color.contrast,
            "saturation" => self.color.saturation,
            "temperature" => self.color.temperature,
            "blur" => self.effects.blur,
            "vignette" => self.effects.vignette,
            "flash" => self.effects.flash,
            "glitch" => self.effects.glitch,
            "shake" => self.effects.shake,
            "rgb_split" => self.effects.rgb_split,
            "pixelate" => self.effects.pixelate,
            "grain" => self.effects.grain,
            "sharpen" => self.effects.sharpen,
            "scanlines" => self.effects.scanlines,
            "sepia" => self.effects.sepia,
            "invert" => self.effects.invert,
            "posterize" => self.effects.posterize,
            "mirror" => self.effects.mirror,
            "volume_db" => self.audio.volume_db,
            "pan" => self.audio.pan,
            _ => 0.0,
        }
    }
}

/// Keyframable properties with their allowed range.
pub const PROPERTIES: [(&str, f64, f64); 26] = [
    ("x", -10.0, 10.0),
    ("y", -10.0, 10.0),
    ("scale", 0.0, 20.0),
    ("rotation", -3600.0, 3600.0),
    ("opacity", 0.0, 1.0),
    ("exposure", -1.0, 1.0),
    ("brightness", -1.0, 1.0),
    ("contrast", -1.0, 1.0),
    ("saturation", -1.0, 1.0),
    ("temperature", -1.0, 1.0),
    ("blur", 0.0, 60.0),
    ("volume_db", -60.0, 24.0),
    ("pan", -1.0, 1.0),
    ("vignette", 0.0, 1.0),
    ("flash", 0.0, 1.0),
    ("glitch", 0.0, 1.0),
    ("shake", 0.0, 1.0),
    ("rgb_split", 0.0, 1.0),
    ("pixelate", 0.0, 1.0),
    ("grain", 0.0, 1.0),
    ("sharpen", 0.0, 1.0),
    ("scanlines", 0.0, 1.0),
    ("sepia", 0.0, 1.0),
    ("invert", 0.0, 1.0),
    ("posterize", 0.0, 1.0),
    ("mirror", 0.0, 1.0),
];

/// Per-pixel effects of a layer at one moment.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Fx {
    pub flash: f64,
    pub glitch: f64,
    pub rgb_split: f64,
    pub pixelate: f64,
    pub grain: f64,
    pub sharpen: f64,
    pub scanlines: f64,
    pub sepia: f64,
    pub invert: f64,
    pub posterize: f64,
    pub mirror: f64,
    /// Counts 24 times per second; makes noise move the same way everywhere.
    pub tick: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Layer {
    pub clip_id: String,
    /// Source position in seconds for media, seconds from clip start otherwise.
    pub source_time: f64,
    /// Index of the word being spoken, for highlighted captions.
    pub active_word: Option<usize>,
    /// Centre in canvas fractions.
    pub cx: f64,
    pub cy: f64,
    /// Size in canvas pixels. Zero for text: its natural size comes from the text renderer
    /// and is multiplied by `scale`.
    pub w: f64,
    pub h: f64,
    pub scale: f64,
    pub rotation: f64,
    pub opacity: f64,
    /// Visible part of the canvas as x0, y0, x1, y1 fractions (wipes).
    pub window: [f64; 4],
    pub color: ColorAdjust,
    pub blur: f64,
    pub vignette: f64,
    pub fx: Fx,
}

/// Index of the clip whose picture runs under `clips[i]`'s transition, if it is adjacent.
fn previous_adjacent(track: &Track, i: usize, settings: &Settings) -> Option<usize> {
    let start = settings.frame(track.clips[i].start);
    (i > 0 && settings.frame(track.clips[i - 1].end()) == start).then(|| i - 1)
}

/// Clips on a track that contribute at time `t`: (clip index, transition role).
/// Role: None = plain, Some((incoming, kind, progress)).
type Role = Option<(bool, TransitionKind, f64)>;
fn active(track: &Track, t: f64, settings: &Settings) -> Vec<(usize, Role)> {
    let idx = track.clips.partition_point(|c| c.start <= t + EPS);
    if idx == 0 {
        return vec![];
    }
    let i = idx - 1;
    let clip = &track.clips[i];
    if t >= clip.end() - EPS {
        return vec![];
    }
    if let Some(tr) = &clip.transition_in {
        let p = (t - clip.start) / tr.duration.max(1e-9);
        if p < 1.0 - EPS {
            let mut out = vec![];
            if let Some(prev) = previous_adjacent(track, i, settings) {
                out.push((prev, Some((false, tr.kind, p))));
            }
            out.push((i, Some((true, tr.kind, p))));
            return out;
        }
    }
    vec![(i, None)]
}

/// Layers to draw at time `t`, bottom first.
pub fn layers(tl: &Timeline, media: &Catalog, t: f64) -> Vec<Layer> {
    let mut out = vec![];
    for track in &tl.tracks {
        if track.hidden || track.kind == TrackKind::Audio {
            continue;
        }
        for (i, role) in active(track, t, &tl.settings) {
            let clip = &track.clips[i];
            if let Some(layer) = layer(tl, media, clip, t, role) {
                if layer.opacity > 0.0 {
                    if clip.effects.blur_background && clip.media_id().is_some() {
                        out.push(backdrop(tl, media, clip, &layer));
                    }
                    out.push(layer);
                }
            }
        }
    }
    out
}

/// Enlarged, blurred and darkened copy that fills the canvas behind a clip.
fn backdrop(tl: &Timeline, media: &Catalog, clip: &Clip, front: &Layer) -> Layer {
    let (cw, ch) = (tl.settings.width as f64, tl.settings.height as f64);
    let tf = &clip.transform;
    let info = clip.media_id().and_then(|m| media.get(&m));
    let (w, h) = info.map_or((cw, ch), |i| {
        let sw = i.width as f64 * (1.0 - tf.crop_left - tf.crop_right);
        let sh = i.height as f64 * (1.0 - tf.crop_top - tf.crop_bottom);
        let fit = (cw / sw).max(ch / sh) * 1.1;
        (sw * fit, sh * fit)
    });
    let color = ColorAdjust { brightness: (front.color.brightness - 0.2).max(-1.0), ..front.color.clone() };
    let base = Layer { cx: 0.5, cy: 0.5, w, h, scale: 1.0, rotation: 0.0, color, ..front.clone() };
    Layer { blur: 36.0, vignette: 0.0, fx: Fx::default(), ..base }
}

fn layer(tl: &Timeline, media: &Catalog, clip: &Clip, t: f64, role: Role) -> Option<Layer> {
    let (cw, ch) = (tl.settings.width as f64, tl.settings.height as f64);
    let local = t - clip.start;
    let mut cx = 0.5 + clip.prop("x", local);
    let mut cy = 0.5 + clip.prop("y", local);
    let mut scale = clip.prop("scale", local);
    let mut opacity = clip.prop("opacity", local);
    let mut window = [0.0, 0.0, 1.0, 1.0];
    let mut rotation = clip.prop("rotation", local);
    let mut blur = clip.prop("blur", local);
    let mut look = Fx {
        flash: clip.prop("flash", local),
        glitch: clip.prop("glitch", local),
        rgb_split: clip.prop("rgb_split", local),
        pixelate: clip.prop("pixelate", local),
        grain: clip.prop("grain", local),
        sharpen: clip.prop("sharpen", local),
        scanlines: clip.prop("scanlines", local),
        sepia: clip.prop("sepia", local),
        invert: clip.prop("invert", local),
        posterize: clip.prop("posterize", local),
        mirror: clip.prop("mirror", local),
        tick: (t * 24.0 + EPS).floor().max(0.0) as u32,
    };
    let shake = clip.prop("shake", local);
    if shake > 0.0 {
        cx += shake * 0.02 * ((t * 37.7).sin() + (t * 23.1 + 1.3).sin());
        cy += shake * 0.02 * ((t * 41.3 + 0.7).sin() + (t * 19.7 + 2.9).sin());
        rotation += shake * 1.5 * (t * 31.0 + 2.1).sin();
        // Slightly larger, so the edges stay out of view.
        scale *= 1.0 + shake * 0.1;
    }
    let fx = &clip.effects;
    if fx.fade_in > 0.0 {
        opacity *= (local / fx.fade_in).clamp(0.0, 1.0);
    }
    if fx.fade_out > 0.0 {
        opacity *= ((clip.duration - local) / fx.fade_out).clamp(0.0, 1.0);
    }
    if let Some((incoming, kind, p)) = role {
        match (kind, incoming) {
            (TransitionKind::Crossfade, true) => opacity *= p,
            (TransitionKind::Dip, true) => opacity *= (2.0 * p - 1.0).max(0.0),
            (TransitionKind::Dip, false) => opacity *= (1.0 - 2.0 * p).max(0.0),
            (TransitionKind::WipeLeft, true) => window[0] = 1.0 - p,
            (TransitionKind::WipeRight, true) => window[2] = p,
            (TransitionKind::SlideLeft, true) => cx += 1.0 - p,
            (TransitionKind::SlideLeft, false) => cx -= p,
            (TransitionKind::SlideRight, true) => cx -= 1.0 - p,
            (TransitionKind::SlideRight, false) => cx += p,
            (TransitionKind::Zoom, true) => {
                opacity *= p;
                scale *= 1.3 - 0.3 * p;
            }
            (TransitionKind::Zoom, false) => scale *= 1.0 + 0.3 * p,
            (TransitionKind::SlideUp, true) => cy += 1.0 - p,
            (TransitionKind::SlideUp, false) => cy -= p,
            (TransitionKind::SlideDown, true) => cy -= 1.0 - p,
            (TransitionKind::SlideDown, false) => cy += p,
            (TransitionKind::Flash, incoming) => {
                // White is strongest halfway, where the pictures change places.
                opacity *= if incoming == (p >= 0.5) { 1.0 } else { 0.0 };
                look.flash = look.flash.max(1.0 - (2.0 * p - 1.0).abs());
            }
            (TransitionKind::Glitch, incoming) => {
                opacity *= if incoming == (p >= 0.5) { 1.0 } else { 0.0 };
                look.glitch = look.glitch.max(1.0 - 0.6 * (2.0 * p - 1.0).abs());
            }
            (TransitionKind::Blur, incoming) => {
                opacity *= if incoming { p } else { 1.0 };
                blur = blur.max(40.0 * if incoming { 1.0 - p } else { p });
            }
            (TransitionKind::Spin, incoming) => {
                let q = if incoming { 1.0 - p } else { p };
                opacity *= if incoming { p } else { 1.0 };
                rotation += if incoming { -120.0 } else { 120.0 } * q * q;
                scale *= 1.0 + 0.6 * q;
            }
            (TransitionKind::Whip, incoming) => {
                let e = ease(Easing::EaseInOut, p);
                cx += if incoming { 1.0 - e } else { -e };
                blur = blur.max(30.0 * (1.0 - (2.0 * p - 1.0).abs()));
            }
            _ => {}
        }
    }

    let tf = &clip.transform;
    let mut source_time = local;
    let mut active_word = None;
    let (w, h) = match &clip.content {
        Content::Media { media_id, source_in, speed } => {
            let info = media.get(media_id)?;
            if info.width == 0 || info.height == 0 {
                return None;
            }
            source_time = source_in + local * speed;
            let sw = info.width as f64 * (1.0 - tf.crop_left - tf.crop_right);
            let sh = info.height as f64 * (1.0 - tf.crop_top - tf.crop_bottom);
            let (rx, ry) = (cw / sw, ch / sh);
            let fit = if tf.fit == Fit::Contain { rx.min(ry) } else { rx.max(ry) };
            (sw * fit * scale, sh * fit * scale)
        }
        Content::Solid { .. } => (cw * scale, ch * scale),
        Content::Text { style, words, .. } => {
            if !style.highlight_color.is_empty() {
                active_word = words.iter().rposition(|w| w.start <= local + EPS);
            }
            let p = (local / TEXT_ANIM).clamp(0.0, 1.0);
            let e = ease(Easing::EaseOut, p);
            match style.animation {
                TextAnimation::None => {}
                TextAnimation::Fade => opacity *= p,
                TextAnimation::Pop => {
                    opacity *= (p * 3.0).min(1.0);
                    scale *= 0.7 + 0.3 * e;
                }
                TextAnimation::SlideUp => {
                    opacity *= p;
                    cy += 0.03 * (1.0 - e);
                }
                TextAnimation::SlideLeft => {
                    opacity *= p;
                    cx += 0.08 * (1.0 - e);
                }
                TextAnimation::Bounce => {
                    // Shoots past its size and comes back.
                    let q = (local / (TEXT_ANIM * 2.0)).clamp(0.0, 1.0) - 1.0;
                    opacity *= (p * 3.0).min(1.0);
                    scale *= (1.0 + 2.7 * q * q * q + 1.7 * q * q).max(0.0);
                }
                TextAnimation::Zoom => {
                    opacity *= p;
                    scale *= 1.8 - 0.8 * e;
                }
            }
            (0.0, 0.0)
        }
    };
    let c = &clip.color;
    Some(Layer {
        clip_id: clip.id.clone(),
        source_time,
        active_word,
        cx,
        cy,
        w,
        h,
        scale,
        rotation,
        opacity,
        window,
        color: ColorAdjust {
            exposure: clip.prop("exposure", local),
            brightness: clip.prop("brightness", local),
            contrast: clip.prop("contrast", local),
            saturation: clip.prop("saturation", local),
            temperature: clip.prop("temperature", local),
            tint: c.tint,
            shadows: c.shadows,
            highlights: c.highlights,
        },
        blur,
        vignette: clip.prop("vignette", local),
        fx: look,
    })
}

pub fn db_to_gain(db: f64) -> f64 {
    if db <= -60.0 {
        0.0
    } else {
        10f64.powf(db / 20.0)
    }
}

pub fn track_audible(tl: &Timeline, track: &Track) -> bool {
    let solo = tl.tracks.iter().any(|t| t.solo);
    !track.muted && (!solo || track.solo) && track.kind != TrackKind::Subtitle
}

/// How long the clip keeps sounding after its end because the next clip fades over it.
pub fn audio_tail(tl: &Timeline, track: &Track, i: usize) -> f64 {
    match track.clips.get(i + 1) {
        Some(next) if previous_adjacent(track, i + 1, &tl.settings) == Some(i) => {
            next.transition_in.as_ref().map_or(0.0, |t| t.duration)
        }
        _ => 0.0,
    }
}

/// Clip-level gain at time `t`: volume, fades and transition cross-fade. Excludes track gain.
pub fn clip_gain(tl: &Timeline, track: &Track, i: usize, t: f64) -> f64 {
    let clip = &track.clips[i];
    if clip.audio.muted {
        return 0.0;
    }
    let local = t - clip.start;
    let tail = audio_tail(tl, track, i);
    if local < -EPS || local >= clip.duration + tail - EPS {
        return 0.0;
    }
    let mut g = db_to_gain(clip.prop("volume_db", local));
    let a = &clip.audio;
    if a.fade_in > 0.0 {
        g *= (local / a.fade_in).clamp(0.0, 1.0);
    }
    if a.fade_out > 0.0 {
        g *= ((clip.duration - local) / a.fade_out).clamp(0.0, 1.0);
    }
    if let Some(tr) = &clip.transition_in {
        let p = (local / tr.duration.max(1e-9)).clamp(0.0, 1.0);
        g *= (p * FRAC_PI_2).sin();
    }
    if local > clip.duration && tail > 0.0 {
        g *= ((local - clip.duration) / tail * FRAC_PI_2).cos().max(0.0);
    }
    g
}

/// Stereo balance matrix [ll, rl, lr, rr] matching the Web Audio StereoPannerNode.
pub fn pan_matrix(pan: f64) -> [f64; 4] {
    let pan = pan.clamp(-1.0, 1.0);
    if pan <= 0.0 {
        let x = (pan + 1.0) * FRAC_PI_2;
        [1.0, x.cos(), 0.0, x.sin()]
    } else {
        let x = pan * FRAC_PI_2;
        [x.cos(), 0.0, x.sin(), 1.0]
    }
}
