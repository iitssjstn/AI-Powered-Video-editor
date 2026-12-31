//! What the user changes about automatic edits, and what that says about their taste.
//!
//! `compare` looks at one finished video, `derive` finds habits in several of them, and `Taste`
//! is what the tools do with those. Versions are compared by source moment ("second 12.3 of that
//! recording"), never by position or id, so moves and cuts in between do not matter.

use crate::captions;
use crate::effects::{self, Preset};
use crate::model::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Quiet to keep after speech. Longer than before it: the end of a sentence fades out.
pub const AFTER: f64 = 0.25;
pub const BEFORE: f64 = 0.15;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Wide,
    Tall,
}

impl Shape {
    pub fn of(s: &Settings) -> Self {
        if s.height > s.width {
            Self::Tall
        } else {
            Self::Wide
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Wide => "wide",
            Self::Tall => "tall",
        }
    }
}

// --- what the tools do with it --------------------------------------------------------------------

/// How captions differ from the standard styles.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Look {
    /// Fields of the text style that differ, apart from the size.
    pub style: Map<String, Value>,
    /// Size compared to the standard style.
    pub size: Option<f64>,
    /// Height on the canvas.
    pub y: Option<f64>,
}

impl Look {
    /// The kind of captions on this timeline and how they look, judged by the most common style.
    pub fn of(tl: &Timeline) -> Option<(&'static str, Self)> {
        let shown = tl.clips().filter(|(t, _)| t.kind == TrackKind::Subtitle && !t.hidden);
        let mut seen: Vec<(&TextStyle, f64, usize)> = vec![];
        for (_, c) in shown {
            let Content::Text { style, .. } = &c.content else { continue };
            let y = c.transform.y;
            match seen.iter_mut().find(|s| s.0 == style && (s.1 - y).abs() < 0.005) {
                Some(s) => s.2 += 1,
                None => seen.push((style, y, 1)),
            }
        }
        let (style, y, _) = seen.into_iter().rev().max_by_key(|s| s.2)?;
        let vertical = Shape::of(&tl.settings) == Shape::Tall;
        let differs = |kind: &'static str| {
            let (standard, height, _) = captions::preset(kind, vertical).unwrap_or_default();
            let (now, base) = (json!(style), json!(standard));
            let fields = now.as_object().into_iter().flatten();
            let look = Self {
                style: fields
                    .filter(|(k, v)| k.as_str() != "size" && base.get(k.as_str()) != Some(v))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                size: Some(style.size / standard.size).filter(|r| (r - 1.0).abs() > 0.02).map(round),
                y: Some(y).filter(|y| (y - height).abs() > 0.01).map(round),
            };
            (kind, look)
        };
        if !style.highlight_color.is_empty() {
            return Some(differs("karaoke"));
        }
        let (clean, bold) = (differs("clean"), differs("bold"));
        Some(if bold.1.style.len() < clean.1.style.len() { bold } else { clean })
    }

    pub fn is_standard(&self) -> bool {
        *self == Self::default()
    }

    /// Changes a standard style into this one. `same_shape` says whether it was made for a canvas
    /// of this shape; otherwise only the character is taken over, not the place.
    pub fn apply(&self, style: &mut TextStyle, y: &mut f64, same_shape: bool) {
        let mut fields = json!(style);
        // Captions that do not highlight the spoken word have no colour for it.
        let fits = |k: &String| k != "highlight_color" || !style.highlight_color.is_empty();
        if let Some(o) = fields.as_object_mut() {
            o.extend(self.style.iter().filter(|(k, _)| fits(k)).map(|(k, v)| (k.clone(), v.clone())));
        }
        if let Ok(s) = serde_json::from_value::<TextStyle>(fields) {
            *style = s;
        }
        if same_shape {
            style.size *= self.size.unwrap_or(1.0);
            *y = self.y.unwrap_or(*y);
        }
    }

    fn describe(&self) -> String {
        let text = |k: &str| self.style.get(k).and_then(Value::as_str).unwrap_or("");
        let mut out: Vec<String> = vec![];
        if !text("font").is_empty() {
            out.push(text("font").into());
        }
        for (field, what) in [
            ("color", ""),
            ("highlight_color", "actief woord "),
            ("outline_color", "rand "),
            ("box_color", "vlak "),
        ] {
            if let Some(c) = colour(text(field)) {
                out.push(format!("{what}{c}"));
            }
        }
        match self.style.get("uppercase").and_then(Value::as_bool) {
            Some(true) => out.push("hoofdletters".into()),
            Some(false) => out.push("geen hoofdletters".into()),
            None => {}
        }
        if self.style.get("outline_width").and_then(Value::as_f64) == Some(0.0) {
            out.push("zonder rand".into());
        }
        match self.size {
            Some(s) if s > 1.0 => out.push("groter".into()),
            Some(_) => out.push("kleiner".into()),
            None => {}
        }
        match self.y {
            Some(y) if y > 0.25 => out.push("onderaan".into()),
            Some(y) if y < -0.15 => out.push("bovenaan".into()),
            Some(_) => out.push("in het midden".into()),
            None => {}
        }
        if out.is_empty() {
            out.push("aangepast".into());
        }
        out.join(", ")
    }
}

/// Everyday name for #rrggbb.
fn colour(hex: &str) -> Option<&'static str> {
    let [r, g, b, _] = parse_color(hex)?.map(|v| v as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max - min < 0.12 {
        return Some(match max {
            m if m > 0.85 => "wit",
            m if m < 0.2 => "zwart",
            _ => "grijs",
        });
    }
    let d = max - min;
    let hue = 60.0
        * match () {
            _ if max == r => ((g - b) / d).rem_euclid(6.0),
            _ if max == g => (b - r) / d + 2.0,
            _ => (r - g) / d + 4.0,
        };
    Some(match hue as u32 {
        0..=14 | 345..=360 => "rood",
        15..=39 => "oranje",
        40..=69 => "geel",
        70..=164 => "groen",
        165..=199 => "lichtblauw",
        200..=259 => "blauw",
        260..=299 => "paars",
        _ => "roze",
    })
}

/// What the tools do when nothing else is asked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Taste {
    /// Quiet kept at a cut, after and before speech.
    pub after: f64,
    pub before: f64,
    /// Shortest pause that is taken out.
    pub pause: f64,
    /// Extra zoom on alternating clips.
    pub zoom: f64,
    /// Distance between automatic effects, compared to normal.
    pub spacing: f64,
    pub avoid: Vec<Preset>,
    pub avoid_transitions: Vec<TransitionKind>,
    /// Caption layout, per shape of the canvas.
    pub captions: BTreeMap<Shape, Look>,
    /// Every rule in force and what it asks for.
    pub rules: BTreeMap<String, Value>,
}

impl Default for Taste {
    fn default() -> Self {
        Self {
            after: AFTER,
            before: BEFORE,
            pause: 0.8,
            zoom: 0.12,
            spacing: 1.0,
            avoid: vec![],
            avoid_transitions: vec![],
            captions: BTreeMap::new(),
            rules: BTreeMap::new(),
        }
    }
}

impl Taste {
    pub fn new(rules: BTreeMap<String, Value>) -> Self {
        let mut t = Self::default();
        for (habit, value) in &rules {
            let (name, detail) = habit.split_once([':', '@']).unwrap_or((habit, ""));
            let (number, word) = (value.as_f64(), value.as_str().unwrap_or(""));
            match (name, number, word) {
                ("after", Some(v), _) => t.after = v,
                ("before", Some(v), _) => t.before = v,
                ("pause", Some(v), _) => t.pause = v,
                ("zoom_strength", Some(v), _) => t.zoom = v,
                ("pace", _, "calm") if !rules.contains_key("pause") => t.pause = 1.2,
                ("pace", _, "fast") if !rules.contains_key("pause") => t.pause = 0.5,
                ("effects", _, "none") => t.spacing = 4.0,
                ("effects", _, "fewer") => t.spacing = 2.0,
                ("effects", _, "more") => t.spacing = 0.6,
                ("effect", _, "avoid") => t.avoid.extend(effect_members(detail)),
                ("transitions", _, "none") => t.avoid_transitions = TRANSITIONS.to_vec(),
                ("transition", _, "avoid") => {
                    let kinds = TRANSITIONS.into_iter().filter(|k| transition_family(*k) == detail);
                    t.avoid_transitions.extend(kinds);
                }
                ("look", ..) => {
                    let shape = if detail == "tall" { Shape::Tall } else { Shape::Wide };
                    t.captions.insert(shape, serde_json::from_value(value.clone()).unwrap_or_default());
                }
                _ => {}
            }
        }
        t.rules = rules;
        t
    }

    pub fn likes(&self, p: Preset) -> bool {
        self.rules.get(&format!("effect:{}", effect_family(p))).is_some_and(|v| v == "like")
    }

    /// Standard captions in the user's own layout.
    pub fn captions(&self, kind: &str, shape: Shape) -> Option<(TextStyle, f64, captions::CaptionOptions)> {
        let (mut style, mut y, options) = captions::preset(kind, shape == Shape::Tall)?;
        if let Some((from, look)) = self.captions.get_key_value(&shape).or(self.captions.iter().next()) {
            look.apply(&mut style, &mut y, *from == shape);
        }
        Some((style, y, options))
    }
}

const TRANSITIONS: [TransitionKind; 14] = [
    TransitionKind::Crossfade,
    TransitionKind::Dip,
    TransitionKind::WipeLeft,
    TransitionKind::WipeRight,
    TransitionKind::SlideLeft,
    TransitionKind::SlideRight,
    TransitionKind::SlideUp,
    TransitionKind::SlideDown,
    TransitionKind::Zoom,
    TransitionKind::Flash,
    TransitionKind::Blur,
    TransitionKind::Spin,
    TransitionKind::Glitch,
    TransitionKind::Whip,
];

/// Transitions that only differ in direction count as one.
fn transition_family(k: TransitionKind) -> &'static str {
    use TransitionKind::*;
    match k {
        Crossfade => "crossfade",
        Dip => "dip",
        WipeLeft | WipeRight => "wipe",
        SlideLeft | SlideRight | SlideUp | SlideDown => "slide",
        Zoom => "zoom",
        Flash => "flash",
        Blur => "blur",
        Spin => "spin",
        Glitch => "glitch",
        Whip => "whip",
    }
}

fn transition_noun(family: &str) -> Option<&'static str> {
    Some(match family {
        "crossfade" => "overvloeiers",
        "dip" => "overgangen via zwart",
        "wipe" => "wis-overgangen",
        "slide" => "schuif-overgangen",
        "zoom" => "zoom-overgangen",
        "flash" => "flits-overgangen",
        "blur" => "vervaag-overgangen",
        "spin" => "draai-overgangen",
        "glitch" => "glitch-overgangen",
        "whip" => "zwiep-overgangen",
        _ => return None,
    })
}

fn effect_family(p: Preset) -> String {
    match p {
        Preset::PanLeft | Preset::PanRight => "pan".into(),
        _ => json!(p).as_str().unwrap_or("").into(),
    }
}

fn effect_members(family: &str) -> Vec<Preset> {
    match family {
        "pan" => vec![Preset::PanLeft, Preset::PanRight],
        f => serde_json::from_value(json!(f)).into_iter().collect(),
    }
}

fn effect_noun(family: &str) -> Option<&'static str> {
    Some(match family {
        "film" => "film-look",
        "warm" => "warme look",
        "cool" => "koele look",
        "vivid" => "levendige look",
        "faded" => "vervaagde look",
        "black_white" => "zwart-witlook",
        "sepia" => "sepialook",
        "vhs" => "VHS-look",
        "dream" => "droomlook",
        "horror" => "horrorlook",
        "poster" => "posterlook",
        "glitch" => "glitch-effecten",
        "shake" => "schudeffecten",
        "flash" => "flitsen",
        "rgb_split" => "RGB-split-effecten",
        "pixelate" => "pixeleffecten",
        "grain" => "korreleffecten",
        "blur" => "vervaageffecten",
        "sharpen" => "verscherping",
        "vignette" => "vignetten",
        "invert" => "omgekeerde kleuren",
        "mirror" => "spiegelbeelden",
        "blur_background" => "wazige randen",
        "green_screen" => "greenscreen",
        "zoom_in" => "langzame inzooms",
        "zoom_out" => "langzame uitzooms",
        "punch_in" => "punch-ins",
        "pan" => "pannende bewegingen",
        "spin" => "draaiende beelden",
        _ => return None,
    })
}

// --- one finished video ---------------------------------------------------------------------------

/// Who took the step from one version to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The AI, by its own choice.
    Ai,
    /// The AI or a quick action, because the user asked for this afterwards.
    Asked,
    User,
}

#[derive(Clone, Copy)]
pub struct Step<'a> {
    pub by: By,
    pub before: &'a Timeline,
    pub after: &'a Timeline,
}

pub struct Video<'a> {
    /// From before the AI started up to the version the user is happy with.
    pub steps: &'a [Step<'a>],
    pub media: &'a Catalog,
    /// What the tools worked with.
    pub taste: &'a Taste,
    /// Length of the pause around a source moment, when nobody speaks there.
    pub pause: &'a dyn Fn(Uuid, f64) -> Option<f64>,
}

/// How strongly something speaks for a habit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Proof {
    /// It was in a finished video, without anyone changing it.
    Seen,
    /// A rule asked for it and the user left it.
    Confirmed,
    /// The user made it so.
    Corrected,
    /// The user said so.
    Told,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Signal {
    pub habit: String,
    pub value: Value,
    pub proof: Proof,
}

/// A stretch of a source, in source seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub media: Uuid,
    pub from: f64,
    pub to: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lesson {
    pub shape: Shape,
    /// How much of the automatic work was left as it was, 0-1.
    pub kept: Option<f64>,
    pub signals: Vec<Signal>,
    /// What the user changed, in words.
    pub changes: Vec<String>,
    /// Spoken parts the user took out or put back.
    pub removed: Vec<Part>,
    pub added: Vec<Part>,
}

type Spans = BTreeMap<Uuid, Vec<(f64, f64)>>;

fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn quantile(v: &[f64], q: f64) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    v.get(((v.len().max(1) - 1) as f64 * q).round() as usize).copied().unwrap_or(0.0)
}

fn length(s: &Spans) -> f64 {
    s.values().flatten().map(|(a, b)| b - a).sum()
}

fn minus(a: &Spans, b: &Spans) -> Spans {
    let mut out = Spans::new();
    for (media, list) in a {
        let holes = b.get(media).map_or(&[][..], |v| v.as_slice());
        for &(from, to) in list {
            let mut at = from;
            for &(x, y) in holes.iter().filter(|h| h.1 > from && h.0 < to) {
                if x > at {
                    out.entry(*media).or_default().push((at, x));
                }
                at = at.max(y);
            }
            if to > at {
                out.entry(*media).or_default().push((at, to));
            }
        }
    }
    out
}

/// A video clip, seen from its source.
struct Shot<'a> {
    clip: &'a Clip,
    media: Uuid,
    from: f64,
    to: f64,
    zoom: f64,
    marks: Vec<(Preset, f64, f64)>,
}

struct Reel<'a> {
    /// The main track first, in order.
    shots: Vec<Shot<'a>>,
    main: usize,
    /// Share of the video that each effect covers.
    share: BTreeMap<Preset, f64>,
}

impl<'a> Reel<'a> {
    fn new(tl: &'a Timeline, media: &Catalog) -> Self {
        let is_video =
            |c: &&Clip| c.media_id().and_then(|m| media.get(&m)).is_some_and(|i| i.kind == MediaKind::Video);
        let size = |t: &Track| t.clips.iter().filter(is_video).map(|c| c.duration).sum::<f64>();
        let mut tracks: Vec<&Track> = tl.tracks.iter().filter(|t| t.kind == TrackKind::Video).collect();
        let main = tracks.iter().rev().max_by(|a, b| size(a).total_cmp(&size(b))).map(|t| t.id.clone());
        tracks.sort_by_key(|t| Some(&t.id) != main.as_ref());
        let shot = |clip: &'a Clip| {
            let (from, to) = clip.source_range().unwrap_or_default();
            let source = |local: f64| from + local * clip.speed();
            let marks = effects::find(clip).into_iter().map(|(p, a, b)| (p, source(a), source(b))).collect();
            // A punch-in on top of it does not hide how far a clip is zoomed in by itself.
            let zoom = match clip.keyframes.get("scale") {
                Some(keys) if !keys.is_empty() => keys.iter().map(|k| k.value).fold(f64::MAX, f64::min),
                _ => clip.transform.scale,
            };
            Shot { clip, media: clip.media_id().unwrap_or_default(), from, to, zoom, marks }
        };
        let mut shots = vec![];
        let mut count = 0;
        for t in tracks {
            shots.extend(t.clips.iter().filter(is_video).map(shot));
            if Some(&t.id) == main.as_ref() {
                count = shots.len();
            }
        }
        let total: f64 = shots.iter().map(|s| s.to - s.from).sum();
        let mut share = BTreeMap::new();
        for (preset, a, b) in shots.iter().flat_map(|s| &s.marks) {
            *share.entry(*preset).or_insert(0.0) += (b - a) / total.max(1e-6);
        }
        Self { shots, main: count, share }
    }

    fn main(&self) -> &[Shot<'a>] {
        &self.shots[..self.main]
    }
    fn at(&self, media: Uuid, time: f64) -> Option<&Shot<'a>> {
        self.shots.iter().find(|s| s.media == media && s.from <= time && time < s.to)
    }
    /// The clip here that belongs to clip `s` of another version, at this moment of its source.
    /// The same moment can be in a video more than once, such as in a teaser at the start.
    fn counterpart(&self, other: &Self, s: &Shot, time: f64) -> Option<&Shot<'a>> {
        fn showing<'x, 'y>(reel: &'x Reel<'y>, media: Uuid, time: f64) -> Vec<&'x Shot<'y>> {
            reel.shots.iter().filter(|x| x.media == media && x.from <= time && time < x.to).collect()
        }
        let theirs = showing(other, s.media, time);
        let another = |x: &Shot| theirs.iter().any(|o| o.clip.id == x.clip.id && o.clip.id != s.clip.id);
        let mine: Vec<&Shot> = showing(self, s.media, time).into_iter().filter(|x| !another(x)).collect();
        // After a split only the first part keeps its name; the rest is found by position.
        let far = |x: &Shot| (x.clip.start - s.clip.start).abs();
        let same = mine.iter().find(|x| x.clip.id == s.clip.id).copied();
        same.or_else(|| mine.into_iter().min_by(|a, b| far(a).total_cmp(&far(b))))
    }
    /// An effect that covers the whole video is one choice, not one per clip.
    fn is_look(&self, p: Preset) -> bool {
        self.share.get(&p).is_some_and(|s| *s >= 0.7)
    }

    /// Everything of the sources that is in the video.
    fn covered(&self) -> Spans {
        let mut out = Spans::new();
        for s in self.main() {
            out.entry(s.media).or_default().push((s.from, s.to));
        }
        for list in out.values_mut() {
            list.sort_by(|a, b| a.0.total_cmp(&b.0));
            list.dedup_by(|next, last| {
                let joined = next.0 <= last.1 + 0.02;
                if joined {
                    last.1 = last.1.max(next.1);
                }
                joined
            });
        }
        out
    }

    /// Effects that `other` does not have. Moments that are not in `other` at all only count when
    /// `unseen` says so.
    fn effects_missing_in(&self, other: &Self, unseen: bool) -> Vec<Preset> {
        let mut out = vec![];
        for p in self.share.keys().filter(|p| self.is_look(**p)) {
            if other.share.get(p).is_none_or(|s| *s < 0.3) {
                // Weighs as much as a few separate moments.
                out.extend([*p; 3]);
            }
        }
        for s in &self.shots {
            for (p, from, to) in s.marks.iter().filter(|m| !self.is_look(m.0) && !other.is_look(m.0)) {
                let middle = (from + to) / 2.0;
                let missing = match other.counterpart(self, s, middle) {
                    Some(o) => {
                        !o.marks.iter().any(|m| m.0 == *p && m.1 - 0.2 <= middle && middle <= m.2 + 0.2)
                    }
                    None => unseen,
                };
                if missing {
                    out.push(*p);
                }
            }
        }
        out
    }

    fn transitions_missing_in(&self, other: &Self, unseen: bool) -> Vec<&'static str> {
        let family = |s: &Shot| s.clip.transition_in.as_ref().map(|t| transition_family(t.kind));
        let mut out = vec![];
        for s in &self.shots {
            let Some(kind) = family(s) else { continue };
            // The same clip, also when its beginning was moved, or else what starts there now.
            let clip =
                |o: &&Shot| o.clip.id == s.clip.id && o.media == s.media && o.from < s.to && o.to > s.from;
            let another = |o: &Shot| self.shots.iter().any(|x| x.clip.id == o.clip.id);
            let near = |o: &&Shot| o.media == s.media && (o.from - s.from).abs() < 0.4 && !another(o);
            let far = |o: &Shot| (o.from - s.from).abs();
            let same = other
                .shots
                .iter()
                .find(clip)
                .or_else(|| other.shots.iter().filter(near).min_by(|a, b| far(a).total_cmp(&far(b))));
            if same.map_or(unseen, |o| family(o) != Some(kind)) {
                out.push(kind);
            }
        }
        out
    }

    /// Clips that are zoomed in here, with their zoom in `other`.
    fn zooms<'b>(&'b self, other: &'b Self) -> impl Iterator<Item = (f64, Option<f64>)> + 'b {
        let zoomed = self.shots.iter().filter(|s| s.zoom > 1.03);
        zoomed.map(move |s| (s.zoom, other.counterpart(self, s, (s.from + s.to) / 2.0).map(|o| o.zoom)))
    }
}

/// What happened to a kind of effect or transition.
#[derive(Debug, Clone, Copy, Default)]
struct Tally {
    made: i32,
    removed: i32,
    own: i32,
}

impl Tally {
    fn mostly_removed(self) -> bool {
        self.made >= 1 && self.removed * 3 >= self.made * 2
    }
    fn mostly_kept(self) -> bool {
        self.made >= 1 && self.removed * 3 <= self.made
    }
}

/// How far cuts were moved, and out of how many.
#[derive(Default)]
struct Edges {
    seen: usize,
    moved: Vec<f64>,
}

impl Edges {
    /// Direction, number and distance, when enough of them moved the same way.
    fn trend(&self) -> Option<(f64, usize, f64)> {
        let small: Vec<f64> = self.moved.iter().copied().filter(|m| m.abs() <= 0.8).collect();
        let later = small.iter().filter(|m| **m > 0.0).count();
        let way = if later * 2 >= small.len() { 1.0 } else { -1.0 };
        let same: Vec<f64> = small.iter().copied().filter(|m| m * way > 0.0).collect();
        let enough = same.len() >= 3 && same.len() * 20 >= self.seen && same.len() * 4 >= small.len() * 3;
        enough.then(|| (way, same.len(), quantile(&same, 0.5).abs()))
    }
}

fn nl(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}").replace('.', ",");
    match s.contains(',') {
        true => s.trim_end_matches('0').trim_end_matches(',').into(),
        false => s,
    }
}

fn clock(seconds: f64) -> String {
    let s = seconds.round() as u64;
    match s / 60 {
        0 => format!("{s} s"),
        m => format!("{m} min {} s", s % 60),
    }
}

/// Whether a version is a new video rather than a change to the one before it.
pub fn rebuilt(before: &Timeline, after: &Timeline, media: &Catalog) -> bool {
    let (was, is) = (Reel::new(before, media).covered(), Reel::new(after, media).covered());
    let (gone, extra) = (length(&minus(&was, &is)), length(&minus(&is, &was)));
    length(&is) > 0.0 && (gone > length(&was) * 0.5 || extra > length(&is) * 0.5)
}

/// Learns from one video: what the AI did and what the user made of it.
pub fn compare(video: &Video) -> Option<Lesson> {
    let steps = video.steps;
    let end = steps.last()?.after;
    let used = video.taste;
    let reels: Vec<(Reel, Reel)> =
        steps.iter().map(|s| (Reel::new(s.before, video.media), Reel::new(s.after, video.media))).collect();

    // Everything that can be counted, step by step.
    let mut effects: BTreeMap<String, Tally> = BTreeMap::new();
    let mut transitions: BTreeMap<&str, Tally> = BTreeMap::new();
    let (mut zooms, mut zooms_asked, mut strengths) = (Tally::default(), 0, vec![]);
    let (mut tails, mut heads, mut healed) = (Edges::default(), Edges::default(), 0);
    let mut taken: Vec<(Part, f64)> = vec![];
    let (mut taken_by_ai, mut own_pauses) = (false, vec![]);
    // Cuts the user made are not work of the AI, whatever happens to them later.
    let mut automatic: Vec<Cut> = vec![];
    for (step, (a, b)) in steps.iter().zip(&reels) {
        let user = step.by == By::User;
        let count = |t: &mut Tally, appeared: bool| match (step.by, appeared) {
            (By::User, true) => t.own += 1,
            (_, true) => t.made += 1,
            // The AI may reconsider its own work.
            (By::Ai, false) => t.made -= 1,
            (_, false) => t.removed += 1,
        };
        for p in a.effects_missing_in(b, false) {
            count(effects.entry(effect_family(p)).or_default(), false);
        }
        // An effect on a cut stretches along when the user makes the clip longer; that is not a
        // new one.
        for p in b.effects_missing_in(a, !user) {
            count(effects.entry(effect_family(p)).or_default(), true);
        }
        for k in a.transitions_missing_in(b, false) {
            count(transitions.entry(k).or_default(), false);
        }
        for k in b.transitions_missing_in(a, true) {
            count(transitions.entry(k).or_default(), true);
        }
        for (z, now) in a.zooms(b) {
            match now {
                Some(n) if n <= 1.03 => count(&mut zooms, false),
                Some(n) if step.by != By::Ai && (n - z).abs() >= 0.02 => strengths.push(n - 1.0),
                _ => {}
            }
        }
        for _ in b.zooms(a).filter(|(_, was)| was.map_or(!user, |w| w <= 1.03)) {
            count(&mut zooms, true);
            zooms_asked += (step.by == By::Asked) as i32;
        }
        let pauses = minus(&a.covered(), &b.covered());
        for (media, from, to) in pauses.iter().flat_map(|(m, l)| l.iter().map(|(x, y)| (*m, *x, *y))) {
            let around = b.at(media, from - 0.1).is_some() && b.at(media, to + 0.1).is_some();
            if !(0.2..=8.0).contains(&(to - from)) || !around {
                continue;
            }
            let Some(pause) = (video.pause)(media, (from + to) / 2.0) else { continue };
            if !user {
                let part = Part { media, from, to };
                if !taken.iter().any(|(p, _)| p.media == media && (p.from - from).abs() < 0.2) {
                    taken.push((part, pause));
                }
                taken_by_ai |= step.by == By::Ai;
            } else if to - from >= pause * 0.4 {
                own_pauses.push(pause);
            }
        }
        if user {
            moved_edges((a, b), &automatic, video.pause, &mut tails, &mut heads, &mut healed);
        } else {
            let old = cuts(a.main());
            automatic.extend(cuts(b.main()).into_iter().filter(|c| !old.iter().any(|o| o.is(c))));
        }
    }

    let mut signals: Vec<Signal> = vec![];
    let mut changes: Vec<String> = vec![];
    let mut score: Vec<(f64, f64)> = vec![];
    let mut tell = |habit: &str, value: Value, proof: Proof| {
        signals.push(Signal { habit: habit.into(), value, proof });
    };
    // Left as the AI made it: a rule that held, or simply how it turned out.
    let left = |habit: &str| if used.rules.contains_key(habit) { Proof::Confirmed } else { Proof::Seen };
    let share = |part: i32, of: i32| 1.0 - (part as f64 / of.max(1) as f64).clamp(0.0, 1.0);

    // --- content, from what the AI chose by itself
    let last = &reels.last()?.1;
    // Someone who only asked for captions keeps cutting for themselves; that says nothing about
    // how the AI cuts.
    let chose = |i: &usize| {
        let (was, is) = (reels[*i].0.covered(), reels[*i].1.covered());
        steps[*i].by == By::Ai && length(&minus(&was, &is)) + length(&minus(&is, &was)) > 1.0
    };
    let own = steps.iter().rposition(|s| s.by == By::Ai).map(|i| (&reels[i].1, steps[i].after));
    let chosen = own.filter(|_| (0..steps.len()).any(|i| chose(&i)));
    let (mut removed, mut added) = (vec![], vec![]);
    if let Some((first, made)) = chosen.filter(|(r, _)| r.main > 0 && last.main > 0) {
        let (was, is) = (first.covered(), last.covered());
        let spoken = |s: Spans| -> Vec<Part> {
            let parts = s
                .into_iter()
                .flat_map(|(media, l)| l.into_iter().map(move |(from, to)| Part { media, from, to }));
            parts
                .filter(|p| p.to - p.from >= 1.5 && (video.pause)(p.media, (p.from + p.to) / 2.0).is_none())
                .collect()
        };
        let (gone, extra) = (minus(&was, &is), minus(&is, &was));
        score.push((3.0, 1.0 - length(&gone) / length(&was).max(1e-6)));
        (removed, added) = (spoken(gone), spoken(extra));
        let sum = |l: &[Part]| l.iter().map(|p| p.to - p.from).sum::<f64>();
        for (list, what) in [(&removed, "weggehaald"), (&added, "toegevoegd")] {
            if !list.is_empty() {
                changes.push(format!("{} {what}", clock(sum(list))));
            }
        }

        // Seconds that disappeared before the first and after the last thing that stayed.
        let still = |media: Uuid, from: f64, to: f64| -> Option<(f64, f64)> {
            let inside = is.get(&media)?.iter().filter(|s| s.1 > from && s.0 < to);
            let clipped: Vec<(f64, f64)> = inside.map(|s| (s.0.max(from), s.1.min(to))).collect();
            Some((clipped.first()?.0, clipped.last()?.1))
        };
        let (mut before, mut after) = (0.0, 0.0);
        for s in first.main() {
            match still(s.media, s.from, s.to) {
                Some((x, _)) => {
                    before += x - s.from;
                    break;
                }
                None => before += s.to - s.from,
            }
        }
        for s in first.main().iter().rev() {
            match still(s.media, s.from, s.to) {
                Some((_, y)) => {
                    after += s.to - y;
                    break;
                }
                None => after += s.to - s.from,
            }
        }
        let total = length(&was);
        let (l, m) = (&first.main()[first.main - 1], &last.main()[last.main - 1]);
        let longer = if l.media == m.media && m.from < l.to { m.to - l.to } else { 0.0 };
        let notable = |v: f64| v >= 2.0 && v <= total * 0.4;
        if notable(before) {
            tell("opening", json!("shorter"), Proof::Corrected);
            changes.push(format!("Begin {} ingekort", clock(before)));
        } else {
            tell("opening", json!("fine"), Proof::Seen);
        }
        if notable(after) {
            tell("ending", json!("shorter"), Proof::Corrected);
            changes.push(format!("Einde {} ingekort", clock(after)));
        } else if longer >= 1.5 {
            tell("ending", json!("longer"), Proof::Corrected);
            changes.push(format!("Einde {} langer gemaakt", clock(longer)));
        } else {
            tell("ending", json!("fine"), Proof::Seen);
        }
        let ratio = round(end.duration() / made.duration().max(1e-6));
        let changed = (ratio - 1.0).abs() >= 0.12;
        tell(
            "length",
            json!(if changed { ratio } else { 1.0 }),
            if changed { Proof::Corrected } else { left("length") },
        );
    }

    // --- cuts and pauses
    let seen = tails.seen + heads.seen;
    if seen > 0 {
        score.push((2.0, share((tails.moved.len() + heads.moved.len()) as i32, seen as i32)));
    }
    for (habit, edges, now, sign) in
        [("after", &tails, used.after, 1.0), ("before", &heads, used.before, -1.0)]
    {
        if let Some((way, n, typical)) = edges.trend() {
            // When only some had to move, the others were fine: go part of the way.
            let part = (2.5 * n as f64 / edges.seen as f64).clamp(0.5, 1.0);
            tell(habit, json!(round(now + way * sign * typical * part)), Proof::Corrected);
            let (what, side) =
                if habit == "after" { ("knippen", "gezet") } else { ("stukken", "laten beginnen") };
            let when = if way > 0.0 { "later" } else { "eerder" };
            changes.push(format!(
                "{n} van de {} {what} {when} {side} (ongeveer {} s)",
                edges.seen,
                nl(typical, 2)
            ));
        } else if edges.seen >= 6 {
            tell(habit, json!(now), left(habit));
        }
    }
    let is = last.covered();
    let known: Vec<&(Part, f64)> = taken
        .iter()
        .filter(|(p, _)| last.at(p.media, p.from - 0.15).is_some() || last.at(p.media, p.to + 0.15).is_some())
        .collect();
    let back: Vec<f64> = known
        .iter()
        .filter(|(p, _)| {
            let hole = Spans::from([(p.media, vec![(p.from, p.to)])]);
            length(&minus(&hole, &is)) < 0.2 * (p.to - p.from)
        })
        .map(|(_, pause)| *pause)
        .collect();
    if !known.is_empty() {
        score.push((1.0, share(back.len() as i32, known.len() as i32)));
    }
    if !back.is_empty() {
        changes.push(format!("{} van de {} pauzes teruggezet", back.len(), known.len()));
    }
    // Other cuts than those that took out a pause.
    if healed > back.len() {
        changes.push(format!("{} knippen ongedaan gemaakt", healed - back.len()));
    }
    if own_pauses.len() >= 2 {
        changes.push(format!("{} extra pauzes weggehaald", own_pauses.len()));
    }
    if known.len() >= 4 && back.len() * 5 >= known.len() * 4 {
        tell("silences", json!("off"), Proof::Corrected);
    } else if back.len() >= 2 && back.len() * 10 >= known.len() && back.len() >= own_pauses.len() {
        tell("pause", json!(round((quantile(&back, 0.75) + 0.05).max(used.pause))), Proof::Corrected);
    } else if own_pauses.len() >= 3 {
        tell("pause", json!(round(quantile(&own_pauses, 0.25).min(used.pause))), Proof::Corrected);
    } else if known.len() >= 4 {
        tell("pause", json!(used.pause), left("pause"));
    }
    if known.len() >= 3 && back.len() * 2 < known.len() {
        tell("silences", json!("on"), if taken_by_ai { left("silences") } else { Proof::Corrected });
    }

    // --- effects, transitions and zoom
    let word = |t: &Tally, noun: &str| -> Vec<String> {
        let mut out = vec![];
        if t.removed > 0 && t.removed >= t.made {
            out.push(format!("Alle {noun} weggehaald"));
        } else if t.removed > 0 {
            out.push(format!("{} van de {} {noun} weggehaald", t.removed, t.made));
        }
        if t.own > 0 {
            out.push(format!("Zelf {noun} toegevoegd"));
        }
        out
    };
    let sum = |list: &mut dyn Iterator<Item = &Tally>| {
        list.fold(Tally::default(), |s, t| Tally {
            made: s.made + t.made.max(0),
            removed: s.removed + t.removed,
            own: s.own + t.own,
        })
    };
    let total = sum(&mut effects.values());
    let others = sum(&mut effects.values().filter(|t| !t.mostly_removed()));
    let none = total.made >= 4 && total.removed * 10 >= total.made * 9;
    if total.made > 0 {
        score.push((1.0, share(total.removed, total.made)));
    }
    for (family, t) in &effects {
        changes.extend(word(t, effect_noun(family).unwrap_or(family)));
        let habit = format!("effect:{family}");
        if t.own >= 2 {
            tell(&habit, json!("like"), Proof::Corrected);
        } else if t.mostly_removed() && !none {
            tell(&habit, json!("avoid"), Proof::Corrected);
        } else if t.mostly_kept() {
            tell(&habit, json!("fine"), Proof::Seen);
        }
    }
    let asked_for = |by: By| {
        let has = |p: By| {
            steps.iter().zip(&reels).any(|(s, (a, b))| s.by == p && b.effects_missing_in(a, true).len() >= 3)
        };
        has(by)
    };
    if none {
        tell("effects", json!("none"), Proof::Corrected);
    } else if others.made >= 4 && others.removed * 10 >= others.made * 4 {
        tell("effects", json!("fewer"), Proof::Corrected);
    } else if total.made >= 4 && !asked_for(By::Ai) && asked_for(By::Asked) {
        tell("effects", json!("more"), Proof::Corrected);
    } else if total.made >= 4 {
        tell("effects", json!("fine"), Proof::Seen);
    }

    let total = sum(&mut transitions.values());
    let none = total.made >= 3 && total.removed * 10 >= total.made * 9;
    if total.made > 0 {
        score.push((1.0, share(total.removed, total.made)));
    }
    for (family, t) in &transitions {
        changes.extend(word(t, transition_noun(family).unwrap_or(family)));
        let habit = format!("transition:{family}");
        if t.own >= 2 {
            tell(&habit, json!("like"), Proof::Corrected);
        } else if t.mostly_removed() && !none {
            tell(&habit, json!("avoid"), Proof::Corrected);
        } else if t.mostly_kept() {
            tell(&habit, json!("fine"), Proof::Seen);
        }
    }
    if total.made >= 3 {
        let (value, proof) = if none { ("none", Proof::Corrected) } else { ("fine", Proof::Seen) };
        tell("transitions", json!(value), proof);
    }

    if zooms.made > 0 {
        score.push((1.0, share(zooms.removed + strengths.len() as i32, zooms.made)));
    }
    if zooms.removed > 0 {
        changes.push(format!("Zoom weggehaald bij {} van de {} clips", zooms.removed, zooms.made));
    }
    if zooms.mostly_removed() {
        tell("zoom", json!("none"), Proof::Corrected);
    } else if (zooms.own >= 2 && zooms.own as f64 <= last.shots.len() as f64 * 0.7)
        || (zooms_asked >= 2 && zooms_asked == zooms.made)
    {
        tell("zoom", json!("on"), Proof::Corrected);
    } else if zooms.made >= 2 {
        tell("zoom", json!("fine"), Proof::Seen);
    }
    if strengths.len() >= 2 && strengths.len() as i32 * 3 >= zooms.made {
        let typical = round(quantile(&strengths, 0.5));
        changes.push(format!("Zoom aangepast naar ongeveer {}%", nl(typical * 100.0, 0)));
        tell("zoom_strength", json!(typical), Proof::Corrected);
    } else if zooms.made >= 2 && !zooms.mostly_removed() {
        tell("zoom_strength", json!(used.zoom), left("zoom_strength"));
    }

    // --- the video as a whole
    let base = own.map_or(steps[0].before, |c| c.1);
    let shape = Shape::of(&end.settings);
    let captions = |tl: &Timeline| Look::of(tl).map_or("none", |l| l.0);
    // How they were made at first; what was asked for after that is taste as well.
    let automatic = || steps.iter().filter(|s| s.by != By::User).find_map(|s| Look::of(s.after));
    let (was, is) = (captions(base), captions(end));
    let habit = format!("captions@{}", shape.key());
    tell(&habit, json!(is), if was != is { Proof::Corrected } else { left(&habit) });
    if was != is {
        changes.push(
            match (was, is) {
                (_, "none") => "Ondertiteling weggehaald",
                ("none", _) => "Ondertiteling toegevoegd",
                _ => "Ondertiteling in een andere stijl gezet",
            }
            .into(),
        );
    }
    if let (Some((kind, look)), Some((made, standard))) = (Look::of(end), automatic()) {
        let habit = format!("look@{}", shape.key());
        let same = made == kind && standard == look;
        if !same && made == kind {
            changes.push(format!("Ondertitels opgemaakt: {}", look.describe()));
        }
        if !same && !(look.is_standard() && standard.is_standard()) {
            tell(&habit, json!(look), Proof::Corrected);
        } else if !look.is_standard() {
            tell(&habit, json!(look), left(&habit));
        }
        score.push((1.0, if same { 1.0 } else { 0.5 }));
    } else if automatic().is_some() {
        score.push((1.0, 0.0));
    }

    let voice = |tl: &Timeline| {
        let clips = captions::voice_clips(tl, video.media);
        let (all, on) = clips.iter().fold((0.0, 0.0), |(all, on), c| {
            (all + c.duration, on + if c.audio.processing.is_active() { c.duration } else { 0.0 })
        });
        on > all * 0.5
    };
    let (was, is) = (voice(base), voice(end));
    let value = if is { "on" } else { "off" };
    if was != is {
        changes.push(format!("Geluidsverbetering {}gezet", if is { "aan" } else { "uit" }));
        tell("voice", json!(value), Proof::Corrected);
    } else if is {
        tell("voice", json!(value), left("voice"));
    }
    if was {
        score.push((0.5, is as i32 as f64));
    }

    let size = |tl: &Timeline| format!("{}x{}", tl.settings.width, tl.settings.height);
    let (raw, was, is) = (size(steps[0].before), size(base), size(end));
    if was != is {
        changes.push(format!("Formaat gewijzigd naar {}", is.replace('x', "×")));
        tell("format", json!(is), Proof::Corrected);
        score.push((0.5, 0.0));
    } else if raw != is {
        tell("format", json!(is), left("format"));
        score.push((0.5, 1.0));
    }

    let weight: f64 = score.iter().map(|s| s.0).sum();
    let kept = (weight > 0.0).then(|| round(score.iter().map(|s| s.0 * s.1).sum::<f64>() / weight));
    Some(Lesson { shape, kept, signals, changes, removed, added })
}

/// One side of a cut, at a moment in a source.
struct Cut<'a> {
    clip: &'a str,
    media: Uuid,
    at: f64,
    /// The end of a clip, instead of its beginning.
    tail: bool,
}

impl Cut<'_> {
    fn is(&self, other: &Self) -> bool {
        self.media == other.media && self.tail == other.tail && (self.at - other.at).abs() < 0.03
    }
}

/// The cuts between clips. A clip that simply continues in the next one is not cut, and the very
/// first and last moment are the opening and the ending.
fn cuts<'a>(shots: &[Shot<'a>]) -> Vec<Cut<'a>> {
    let apart = |w: &&[Shot]| w[0].media != w[1].media || (w[1].from - w[0].to).abs() >= 0.03;
    let sides = |w: &[Shot<'a>]| [side(&w[0], true), side(&w[1], false)];
    shots.windows(2).filter(apart).flat_map(sides).collect()
}

fn side<'a>(s: &Shot<'a>, tail: bool) -> Cut<'a> {
    Cut { clip: &s.clip.id, media: s.media, at: if tail { s.to } else { s.from }, tail }
}

/// Finds the automatic cuts of the first version back in the second and records how far the user
/// moved them.
fn moved_edges(
    (a, b): (&Reel, &Reel),
    automatic: &[Cut],
    pause: &dyn Fn(Uuid, f64) -> Option<f64>,
    tails: &mut Edges,
    heads: &mut Edges,
    healed: &mut usize,
) {
    let (old, mut now) = (cuts(a.main()), cuts(b.main()));
    // When what came after a cut is gone, the cut became the ending, and the same for the start.
    if let (Some(first), Some(last)) = (b.main().first(), b.main().last()) {
        now.extend([side(first, false), side(last, true)]);
    }
    for cut in old.iter().filter(|c| automatic.iter().any(|x| x.is(c))) {
        let Some(shot) = a.main().iter().find(|s| s.clip.id == cut.clip) else { continue };
        let near = |c: &&Cut| c.media == cut.media && c.tail == cut.tail && (c.at - cut.at).abs() <= 1.5;
        // The side of a clip that has a cut of its own is not where this one went.
        let another = |c: &Cut| old.iter().any(|o| o.clip == c.clip && o.tail == c.tail);
        let far = |c: &Cut| (c.at - cut.at).abs();
        let moved = now.iter().filter(near).find(|c| c.clip == cut.clip).or_else(|| {
            now.iter().filter(near).filter(|c| !another(c)).min_by(|x, y| far(x).total_cmp(&far(y)))
        });
        let edges = if cut.tail { &mut *tails } else { &mut *heads };
        match moved.map(|c| c.at - cut.at) {
            Some(d) => {
                edges.seen += 1;
                // Taking off a word is about what is said, not about the room around it.
                let shorter = (d < 0.0) == cut.tail;
                let content = shorter && pause(cut.media, cut.at + d / 2.0).is_none();
                if d.abs() >= 0.045 && !content {
                    edges.moved.push(d / shot.clip.speed());
                }
            }
            // The cut is gone while the material around it is still there.
            None if cut.tail => *healed += b.counterpart(a, shot, cut.at - 0.1).is_some() as usize,
            None => {}
        }
    }
}

// --- several videos -------------------------------------------------------------------------------

/// What was learned from an earlier video.
pub struct Past {
    pub shape: Shape,
    pub signals: Vec<Signal>,
}

/// A number behind a rule that the user can change.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, JsonSchema)]
pub struct Number {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    /// Shown as a percentage instead of seconds.
    pub percent: bool,
}

/// Normal value, the smallest difference that matters, and the range.
fn number(habit: &str) -> Option<(f64, f64, Number)> {
    let n = |min, max, step, percent| Number { min, max, step, percent };
    let normal = Taste::default();
    Some(match habit {
        "after" => (normal.after, 0.05, n(0.05, 1.0, 0.05, false)),
        "before" => (normal.before, 0.05, n(0.0, 0.8, 0.05, false)),
        "pause" => (normal.pause, 0.1, n(0.3, 5.0, 0.1, false)),
        "zoom_strength" => (normal.zoom, 0.03, n(0.05, 0.5, 0.01, true)),
        "length" => (1.0, 0.1, n(0.5, 2.0, 0.05, true)),
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub habit: String,
    pub value: Value,
    /// Strong enough to act on. Otherwise it was only noticed once.
    pub sure: bool,
    /// In how many of the latest videos where it could be seen.
    pub times: usize,
    pub of: usize,
}

/// Only the latest videos count, the newest most, so taste may change.
const WINDOW: usize = 6;

/// Habits in earlier videos, newest first. One correction is noticed, two make a rule; how
/// captions look is taken over at once, because that is a choice someone makes on purpose.
pub fn derive(past: &[Past]) -> Vec<Finding> {
    let habits: BTreeSet<&str> = past.iter().flat_map(|p| &p.signals).map(|s| s.habit.as_str()).collect();
    let mut out = vec![];
    for habit in habits {
        let votes: Vec<(&Signal, f64)> = past
            .iter()
            .filter_map(|p| p.signals.iter().rev().filter(|s| s.habit == habit).max_by_key(|s| s.proof as u8))
            .take(WINDOW)
            .enumerate()
            .map(|(i, s)| (s, 0.8f64.powi(i as i32) * if s.proof == Proof::Told { 2.0 } else { 1.0 }))
            .collect();
        let found = if habit.starts_with("look@") {
            // The latest layout is the one that counts.
            let (s, _) = votes[0];
            let same = votes.iter().filter(|v| v.0.value == s.value).count();
            Some((s.value.clone(), s.proof != Proof::Seen, same))
        } else if let Some((normal, least, range)) = number(habit) {
            settle(&votes, normal, least, range)
        } else {
            choose(habit, &votes)
        };
        if let Some((value, sure, times)) = found.filter(|f| phrase(habit, &f.0, false).is_some()) {
            out.push(Finding { habit: habit.into(), value, sure, times, of: votes.len() });
        }
    }
    out
}

/// A number: the average of what the user ended up with.
fn settle(votes: &[(&Signal, f64)], normal: f64, least: f64, range: Number) -> Option<(Value, bool, usize)> {
    let values: Vec<(f64, f64, Proof)> =
        votes.iter().filter_map(|(s, w)| Some((s.value.as_f64()?, *w, s.proof))).collect();
    let mean = values.iter().map(|v| v.0 * v.1).sum::<f64>() / values.iter().map(|v| v.1).sum::<f64>();
    let off = mean - normal;
    if !off.is_finite() || off.abs() < least - 1e-9 {
        return None;
    }
    let same_way =
        |v: &&(f64, f64, Proof)| (v.0 - normal) * off > 0.0 && (v.0 - normal).abs() >= least - 1e-9;
    let backing = values.iter().filter(same_way).filter(|v| v.2 != Proof::Seen).count();
    let told = values.iter().filter(same_way).any(|v| v.2 == Proof::Told);
    let value = ((mean / range.step).round() * range.step).clamp(range.min, range.max);
    (backing > 0).then(|| (json!((value * 1000.0).round() / 1000.0), told || backing >= 2, backing))
}

/// A choice: what most videos agree on.
fn choose(habit: &str, votes: &[(&Signal, f64)]) -> Option<(Value, bool, usize)> {
    let total: f64 = votes.iter().map(|v| v.1).sum();
    let weight =
        |value: &Value| votes.iter().filter(|v| v.0.value == *value).map(|v| v.1).sum::<f64>() / total;
    let best = votes.iter().map(|v| &v.0.value).max_by(|a, b| weight(a).total_cmp(&weight(b)))?;
    let mine: Vec<Proof> = votes.iter().filter(|v| v.0.value == *best).map(|v| v.0.proof).collect();
    let strong = mine.iter().filter(|p| matches!(p, Proof::Corrected | Proof::Confirmed)).count();
    let told = mine.contains(&Proof::Told);
    // What happens anyway needs no rule just because nobody changed it.
    let usual = ["none", "off"].contains(&best.as_str().unwrap_or("")) || habit == "silences";
    let sure = weight(best) >= 0.6 && (told || strong >= 2 || (mine.len() >= 3 && !usual));
    (sure || strong > 0 && weight(best) >= 0.5).then(|| (best.clone(), sure, mine.len()))
}

/// The rule in plain words. None when there is nothing to do. `shapes` tells that the user makes
/// both horizontal and vertical videos, so it has to say which ones it is about.
pub fn phrase(habit: &str, value: &Value, shapes: bool) -> Option<String> {
    let (name, detail) = habit.split_once([':', '@']).unwrap_or((habit, ""));
    let word = value.as_str().unwrap_or("");
    let n = value.as_f64().unwrap_or(0.0);
    let percent = |v: f64| nl((v * 20.0).round() * 5.0, 0);
    let about = match (shapes, detail) {
        (true, "tall") => "Verticale video's: ",
        (true, "wide") => "Horizontale video's: ",
        _ => "",
    };
    let normal = Taste::default();
    let text = match (name, word) {
        ("after", _) => format!("Laat na een zin {} seconde ruimte voor de knip.", nl(n, 2)),
        ("before", _) => format!("Begin een stuk {} seconde voor het eerste woord.", nl(n, 2)),
        ("pause", _) if n > normal.pause => {
            format!("Haal alleen pauzes weg die langer duren dan {} seconde.", nl(n, 1))
        }
        ("pause", _) => format!("Haal ook korte pauzes weg, vanaf {} seconde.", nl(n, 1)),
        ("zoom_strength", _) => format!("Zoom ongeveer {}% in op afwisselende clips.", nl(n * 100.0, 0)),
        ("length", _) if n < 1.0 => {
            format!("Maak het compacter: er gaat achteraf meestal nog zo'n {}% uit.", percent(1.0 - n))
        }
        ("length", _) => {
            format!("Laat meer staan: er komt achteraf meestal nog zo'n {}% bij.", percent(n - 1.0))
        }
        ("captions", "none") => "geen ondertiteling, tenzij erom is gevraagd.".into(),
        ("captions", "clean") => "ondertiteling erbij, in rustige stijl.".into(),
        ("captions", "bold") => "ondertiteling erbij, in grote letters.".into(),
        ("captions", "karaoke") => "ondertiteling erbij, in karaokestijl.".into(),
        ("look", _) => {
            let look: Look = serde_json::from_value(value.clone()).ok()?;
            if look.is_standard() {
                return None;
            }
            format!("ondertitels in eigen opmaak: {}.", look.describe())
        }
        ("zoom", "none") => "Niet inzoomen op clips.".into(),
        ("zoom", "on") => "Zoom in op afwisselende clips.".into(),
        ("effects", "none") => "Geen effecten, tenzij erom is gevraagd.".into(),
        ("effects", "fewer") => "Weinig effecten: houd het beeld rustig.".into(),
        ("effects", "more") => "Gebruik graag effecten.".into(),
        ("effect", "avoid") => format!("Geen {}.", effect_noun(detail)?),
        ("effect", "like") => format!("Graag met {}.", effect_noun(detail)?),
        ("transitions", "none") => "Harde knippen, geen overgangen.".into(),
        ("transition", "avoid") => format!("Geen {}.", transition_noun(detail)?),
        ("transition", "like") => format!("Graag met {}.", transition_noun(detail)?),
        ("voice", "on") => "Verbeter altijd het geluid.".into(),
        ("voice", "off") => "Laat het geluid zoals het is.".into(),
        ("format", _) => {
            let (w, h) = word.split_once('x')?;
            let kind = match (w.parse::<u32>().ok()?, h.parse::<u32>().ok()?) {
                (w, h) if w > h => "horizontaal",
                (w, h) if w < h => "verticaal",
                _ => "vierkant",
            };
            format!("Maak video's in {w}×{h} ({kind}).")
        }
        ("silences", "on") => "Haal stiltes eruit.".into(),
        ("silences", "off") => "Laat stiltes staan.".into(),
        ("opening", "shorter") => "Begin directer: het eerste stuk gaat er vaak af.".into(),
        ("ending", "shorter") => "Stop eerder: het laatste stuk gaat er vaak af.".into(),
        ("ending", "longer") => "Laat het einde langer doorlopen.".into(),
        ("ending", "care") => "Let extra op het einde: rond het verhaal echt af.".into(),
        ("pace", "calm") => "Knip minder: laat goede stukken heel.".into(),
        ("pace", "fast") => "Meer tempo: laat minder stilte en zwakke stukken staan.".into(),
        _ => return None,
    };
    if about.is_empty() {
        let mut letters = text.chars();
        return letters.next().map(|c| c.to_uppercase().chain(letters).collect());
    }
    Some(format!("{about}{text}"))
}

/// The number in a rule that the user can set. How much shorter a video should be is an
/// observation, not a setting.
pub fn range(habit: &str) -> Option<Number> {
    number(habit).filter(|_| habit != "length").map(|n| n.2)
}
