//! Ready-made looks, effects and movements. One definition for the interface, the AI and the API.

use crate::eval::interpolate;
use crate::model::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// Remove all looks, effects and preset movements.
    None,
    // Looks
    Film,
    Warm,
    Cool,
    Vivid,
    Faded,
    BlackWhite,
    Sepia,
    Vhs,
    Dream,
    Horror,
    Poster,
    // Effects
    Glitch,
    Shake,
    Flash,
    RgbSplit,
    Pixelate,
    Grain,
    Blur,
    Sharpen,
    Vignette,
    Invert,
    Mirror,
    BlurBackground,
    GreenScreen,
    // Movements
    ZoomIn,
    ZoomOut,
    /// Jump closer for a moment.
    PunchIn,
    PanLeft,
    PanRight,
    Spin,
}

/// Values at full strength, per property.
fn values(p: Preset) -> &'static [(&'static str, f64)] {
    use Preset::*;
    match p {
        Film => &[
            ("contrast", 0.25),
            ("saturation", -0.2),
            ("temperature", 0.15),
            ("grain", 0.35),
            ("vignette", 0.5),
        ],
        Warm => &[("temperature", 0.7), ("saturation", 0.15)],
        Cool => &[("temperature", -0.7), ("contrast", 0.12)],
        Vivid => &[("saturation", 0.7), ("contrast", 0.25)],
        Faded => &[("contrast", -0.4), ("saturation", -0.4), ("brightness", 0.15)],
        BlackWhite => &[("saturation", -2.0), ("contrast", 0.3)],
        Sepia => &[("sepia", 1.4), ("vignette", 0.4)],
        Vhs => {
            &[("rgb_split", 0.5), ("scanlines", 0.9), ("grain", 0.5), ("saturation", 0.3), ("glitch", 0.12)]
        }
        Dream => {
            &[("blur", 5.0), ("brightness", 0.2), ("saturation", 0.2), ("contrast", -0.25), ("vignette", 0.3)]
        }
        Horror => &[
            ("saturation", -0.8),
            ("contrast", 0.5),
            ("exposure", -0.4),
            ("temperature", -0.3),
            ("grain", 0.6),
            ("vignette", 1.0),
        ],
        Poster => &[("posterize", 1.0), ("saturation", 0.5)],
        Glitch => &[("glitch", 1.0), ("rgb_split", 0.6)],
        Shake => &[("shake", 1.0)],
        Flash => &[("flash", 1.0)],
        RgbSplit => &[("rgb_split", 1.0)],
        Pixelate => &[("pixelate", 0.6)],
        Grain => &[("grain", 1.0)],
        Blur => &[("blur", 40.0)],
        Sharpen => &[("sharpen", 1.0)],
        Vignette => &[("vignette", 1.0)],
        Invert => &[("invert", 2.0)],
        Mirror => &[("mirror", 2.0)],
        _ => &[],
    }
}

const RESET: [&str; 23] = [
    "exposure",
    "brightness",
    "contrast",
    "saturation",
    "temperature",
    "blur",
    "vignette",
    "flash",
    "glitch",
    "shake",
    "rgb_split",
    "pixelate",
    "grain",
    "sharpen",
    "scanlines",
    "sepia",
    "invert",
    "posterize",
    "mirror",
    "scale",
    "x",
    "y",
    "rotation",
];

fn limits(name: &str) -> (f64, f64) {
    crate::eval::PROPERTIES.iter().find(|p| p.0 == name).map_or((0.0, 1.0), |p| (p.1, p.2))
}

/// Apply a preset to a whole clip, or to `range` (seconds from the clip start).
pub fn apply(clip: &mut Clip, preset: Preset, strength: f64, range: Option<(f64, f64)>) {
    let strength = strength.clamp(0.0, 1.0);
    let (from, to) = range.unwrap_or((0.0, clip.duration));
    let (from, to) = (from.max(0.0), to.min(clip.duration));
    if to - from < 1e-3 {
        return;
    }
    match preset {
        Preset::None => {
            let animated =
                clip.keyframes.keys().any(|k| ["scale", "x", "y", "rotation"].contains(&k.as_str()));
            clip.keyframes.retain(|k, _| !RESET.contains(&k.as_str()));
            let fades = (clip.effects.fade_in, clip.effects.fade_out);
            clip.effects = Effects { fade_in: fades.0, fade_out: fades.1, ..Default::default() };
            clip.color = ColorAdjust::default();
            if animated {
                clip.transform =
                    Transform { scale: 1.0, x: 0.0, y: 0.0, rotation: 0.0, ..clip.transform.clone() };
            }
        }
        Preset::BlurBackground => clip.effects.blur_background = true,
        Preset::GreenScreen => clip.effects.chroma_key = Some(ChromaKey::default()),
        // A flash is a moment, not a state: white that quickly disappears.
        Preset::Flash => {
            let end = to.min(from + 0.15 + 0.35 * strength);
            let base = clip.prop("flash", from);
            ramp(clip, "flash", from, end, 0.5 + 0.5 * strength, base, Easing::EaseOut);
        }
        Preset::ZoomIn | Preset::ZoomOut => {
            let base = clip.prop("scale", from);
            let far = base * (1.0 + 0.4 * strength);
            let (a, b) = if preset == Preset::ZoomIn { (base, far) } else { (far, base) };
            ramp(clip, "scale", from, to, a, b, Easing::Linear);
        }
        Preset::PunchIn => {
            let base = clip.prop("scale", from);
            let near = base * (1.0 + 0.5 * strength);
            let quick = ((to - from) / 4.0).min(0.12);
            let until = if range.is_some() { to - quick } else { to };
            ramp(clip, "scale", from, from + quick, base, near, Easing::EaseOut);
            hold(clip, "scale", from + quick, until, near);
            if range.is_some() {
                ramp(clip, "scale", until, to, near, base, Easing::EaseInOut);
            }
        }
        Preset::PanLeft | Preset::PanRight => {
            // Zoomed in just enough for the picture to keep filling the canvas.
            let room = 0.1 + 0.15 * strength;
            let base = clip.prop("scale", from);
            hold(clip, "scale", from, to, base * (1.0 + room));
            let side = if preset == Preset::PanLeft { room / 2.0 } else { -room / 2.0 };
            let x = clip.transform.x;
            ramp(clip, "x", from, to, x - side, x + side, Easing::EaseInOut);
        }
        Preset::Spin => {
            let end = to.min(from + 0.8);
            let base = clip.prop("rotation", from);
            ramp(clip, "rotation", from, end, base - 360.0 * (0.25 + 0.75 * strength), base, Easing::EaseOut);
        }
        _ => {
            for (name, full) in values(preset) {
                let (lo, hi) = limits(name);
                let value = (full * strength).clamp(lo, hi);
                match range {
                    Some(_) => hold(clip, name, from, to, value),
                    None => set(clip, name, value),
                }
            }
        }
    }
}

/// Fixed value for the whole clip.
fn set(clip: &mut Clip, name: &str, value: f64) {
    clip.keyframes.remove(name);
    let patch = |v: &mut serde_json::Value| v[name] = json!(value);
    let mut color = json!(clip.color);
    if color.get(name).is_some() {
        patch(&mut color);
        clip.color = serde_json::from_value(color).unwrap_or_default();
        return;
    }
    let mut effects = json!(clip.effects);
    patch(&mut effects);
    clip.effects = serde_json::from_value(effects).unwrap_or_default();
}

/// Replace what happens to a property between `from` and `to`; the rest of the clip keeps it.
fn splice(clip: &mut Clip, name: &str, from: f64, to: f64, inside: Vec<Keyframe>) {
    const GAP: f64 = 0.001;
    let base = clip.prop(name, 0.0);
    let old = clip.keyframes.remove(name).unwrap_or_default();
    let at = |t: f64| interpolate(&old, t).unwrap_or(base);
    let easing_at = |t: f64| old.iter().rev().find(|k| k.time <= t).map_or(Easing::Linear, |k| k.easing);
    let mut keys: Vec<Keyframe> = old.iter().filter(|k| k.time < from - 2.0 * GAP).cloned().collect();
    if from > 2.0 * GAP {
        if keys.is_empty() {
            keys.push(Keyframe { time: 0.0, value: at(0.0), easing: Easing::Linear });
        }
        if from - GAP > keys.last().map_or(0.0, |k| k.time) + GAP / 2.0 {
            keys.push(Keyframe { time: from - GAP, value: at(from - GAP), easing: Easing::Hold });
        }
    }
    keys.extend(inside);
    if to < clip.duration - 2.0 * GAP {
        keys.push(Keyframe { time: to, value: at(to), easing: easing_at(to) });
        keys.extend(old.iter().filter(|k| k.time > to + GAP).cloned());
    }
    clip.keyframes.insert(name.into(), keys);
}

fn hold(clip: &mut Clip, name: &str, from: f64, to: f64, value: f64) {
    if to - from > 0.002 {
        splice(clip, name, from, to, vec![Keyframe { time: from, value, easing: Easing::Hold }]);
    }
}

fn ramp(clip: &mut Clip, name: &str, from: f64, to: f64, a: f64, b: f64, easing: Easing) {
    let end = Keyframe { time: (to - 0.001).max(from + 0.001), value: b, easing: Easing::Hold };
    splice(clip, name, from, to, vec![Keyframe { time: from, value: a, easing }, end]);
}
