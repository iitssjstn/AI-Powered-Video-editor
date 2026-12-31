//! Ready-made looks, effects and movements. One definition for the interface, the AI and the API.

use crate::eval::interpolate;
use crate::model::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord)]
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

/// Presets that consist of values, those with the most properties first.
const RECOGNISABLE: [Preset; 22] = [
    Preset::Horror,
    Preset::Film,
    Preset::Vhs,
    Preset::Dream,
    Preset::Faded,
    Preset::Warm,
    Preset::Cool,
    Preset::Vivid,
    Preset::BlackWhite,
    Preset::Sepia,
    Preset::Poster,
    Preset::Glitch,
    Preset::Shake,
    Preset::Flash,
    Preset::RgbSplit,
    Preset::Pixelate,
    Preset::Grain,
    Preset::Blur,
    Preset::Sharpen,
    Preset::Vignette,
    Preset::Invert,
    Preset::Mirror,
];

/// Whether these values are this preset, at any strength.
fn fits(preset: Preset, active: &BTreeMap<&'static str, f64>) -> bool {
    let list = values(preset);
    // One property of a rich look may have been adjusted, or be shared with another effect.
    let needed = if list.len() >= 4 { list.len() - 1 } else { list.len() };
    let agrees = |s: f64| {
        let matches = |(name, full): &&(&'static str, f64)| {
            let (lo, hi) = limits(name);
            let want = (full * s).clamp(lo, hi);
            active.get(name).is_some_and(|v| (v - want).abs() <= 0.02 + 0.1 * want.abs())
        };
        list.iter().filter(matches).count()
    };
    list.iter()
        .filter_map(|(name, full)| active.get(name).map(|v| v / full))
        .filter(|s| (0.03..=1.05).contains(s))
        .any(|s| agrees(s) >= needed)
}

/// The ready-made looks, effects and movements in a clip and when they are visible, in seconds
/// from the clip start. The opposite of `apply`.
pub fn find(clip: &Clip) -> Vec<(Preset, f64, f64)> {
    let mut out: Vec<(Preset, f64, f64)> = vec![];
    let mut add = |preset: Preset, from: f64, to: f64| {
        match out.iter_mut().find(|o| o.0 == preset && from - o.2 < 0.01) {
            Some(o) => o.2 = o.2.max(to),
            None => out.push((preset, from, to)),
        };
    };
    let names = &RESET[..19];
    let animated = clip.keyframes.iter().filter(|(k, _)| names.contains(&k.as_str()));
    let mut times: Vec<f64> = animated.flat_map(|(_, keys)| keys.iter().map(|k| k.time)).collect();
    times.extend([0.0, clip.duration]);
    times.retain(|t| (0.0..=clip.duration).contains(t));
    times.sort_by(f64::total_cmp);
    // Between keyframes nothing starts or stops; the gaps of a millisecond are not moments.
    for w in times.windows(2).filter(|w| w[1] - w[0] > 0.01) {
        let middle = (w[0] + w[1]) / 2.0;
        let value = |name: &'static str| (name, clip.prop(name, middle));
        let mut active: BTreeMap<&'static str, f64> =
            names.iter().map(|n| value(n)).filter(|(_, v)| v.abs() > 0.004).collect();
        for preset in RECOGNISABLE {
            if fits(preset, &active) {
                active.retain(|name, _| !values(preset).iter().any(|v| v.0 == *name));
                add(preset, w[0], w[1]);
            }
        }
    }
    if clip.effects.blur_background {
        add(Preset::BlurBackground, 0.0, clip.duration);
    }
    if clip.effects.chroma_key.is_some() {
        add(Preset::GreenScreen, 0.0, clip.duration);
    }
    let keys = |name: &str| clip.keyframes.get(name).map_or(&[][..], |k| k.as_slice());
    let mut near = None;
    for w in keys("scale").windows(2) {
        let (a, b) = (&w[0], &w[1]);
        let (time, ratio) = (b.time - a.time, b.value / a.value.max(1e-6));
        if a.easing == Easing::Hold || time < 0.002 {
            continue;
        }
        match (time <= 0.2, ratio) {
            (true, r) if r > 1.03 => near = Some(a.time),
            // A punch-in that was cut in two starts before this clip.
            (true, r) if r < 0.97 => add(Preset::PunchIn, near.take().unwrap_or(0.0), b.time),
            (false, r) if r > 1.02 => add(Preset::ZoomIn, a.time, b.time),
            (false, r) if r < 0.98 => add(Preset::ZoomOut, a.time, b.time),
            _ => {}
        }
    }
    if let Some(from) = near {
        add(Preset::PunchIn, from, clip.duration);
    }
    // Following a face also moves sideways, but without zooming.
    if !keys("scale").is_empty() {
        for w in keys("x").windows(2).filter(|w| w[0].easing == Easing::EaseInOut) {
            let way = w[1].value - w[0].value;
            if way.abs() > 0.03 {
                let preset = if way > 0.0 { Preset::PanLeft } else { Preset::PanRight };
                add(preset, w[0].time, w[1].time);
            }
        }
    }
    for w in keys("rotation").windows(2).filter(|w| w[0].easing != Easing::Hold) {
        if (w[1].value - w[0].value).abs() > 80.0 && w[1].time - w[0].time < 1.0 {
            add(Preset::Spin, w[0].time, w[1].time);
        }
    }
    out
}
