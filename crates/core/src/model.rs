use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

/// Facts about source media the editing logic needs. Never contains file paths.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct MediaInfo {
    pub kind: MediaKind,
    /// Seconds. Zero for images.
    pub duration: f64,
    /// Display size: rotation and pixel aspect already applied.
    pub width: u32,
    pub height: u32,
    pub has_audio: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Video,
    Audio,
    Image,
}

pub type Catalog = HashMap<Uuid, MediaInfo>;

/// All times in the document are seconds, snapped to the project's frame grid.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Timeline {
    pub settings: Settings,
    /// Bottom layer first.
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(default)]
    pub master_volume_db: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    #[serde(default = "black")]
    pub background: String,
}

fn black() -> String {
    "#000000".into()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub id: String,
    pub kind: TrackKind,
    pub name: String,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub solo: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub volume_db: f64,
    #[serde(default)]
    pub pan: f64,
    #[serde(default)]
    pub clips: Vec<Clip>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub id: String,
    pub time: f64,
    pub label: String,
    #[serde(default = "marker_color")]
    pub color: String,
}

pub(crate) fn marker_color() -> String {
    "#f2a33a".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    #[serde(default = "new_clip_id")]
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub start: f64,
    pub duration: f64,
    pub content: Content,
    /// Clips with the same link belong together, such as a picture and its sound. They are cut,
    /// moved, trimmed and removed as one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default)]
    pub color: ColorAdjust,
    #[serde(default)]
    pub effects: Effects,
    #[serde(default)]
    pub audio: ClipAudio,
    /// Transition from the clip directly before this one on the same track.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_in: Option<Transition>,
    /// Property name -> keyframes sorted by time (seconds from clip start).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keyframes: BTreeMap<String, Vec<Keyframe>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Content {
    Media {
        media_id: Uuid,
        #[serde(default)]
        source_in: f64,
        #[serde(default = "one")]
        speed: f64,
    },
    Text {
        text: String,
        #[serde(default)]
        style: TextStyle,
        /// Word timing relative to the clip start; drives the active-word highlight.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        words: Vec<Word>,
    },
    Solid {
        color: String,
    },
}

fn one() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    Contain,
    Cover,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Transform {
    /// Offset from the canvas centre as a fraction of canvas width.
    pub x: f64,
    /// Offset from the canvas centre as a fraction of canvas height (down is positive).
    pub y: f64,
    pub scale: f64,
    /// Degrees, clockwise.
    pub rotation: f64,
    pub opacity: f64,
    pub fit: Fit,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Fractions (0-1) cut from each side of the source.
    pub crop_left: f64,
    pub crop_top: f64,
    pub crop_right: f64,
    pub crop_bottom: f64,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            scale: 1.0,
            rotation: 0.0,
            opacity: 1.0,
            fit: Fit::Contain,
            flip_h: false,
            flip_v: false,
            crop_left: 0.0,
            crop_top: 0.0,
            crop_right: 0.0,
            crop_bottom: 0.0,
        }
    }
}

/// Every value is neutral at 0 and ranges from -1 to 1.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ColorAdjust {
    pub exposure: f64,
    pub brightness: f64,
    pub contrast: f64,
    pub saturation: f64,
    pub temperature: f64,
    pub tint: f64,
    pub shadows: f64,
    pub highlights: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Effects {
    /// Gaussian sigma in pixels on a 1080-pixel-high canvas (0-60).
    pub blur: f64,
    /// 0-1.
    pub vignette: f64,
    /// Seconds of fade from/to transparent.
    pub fade_in: f64,
    pub fade_out: f64,
    // Everything below runs from 0 (off) to 1 (strongest) and can be keyframed.
    /// Mix with white.
    pub flash: f64,
    /// Horizontal slices that jump.
    pub glitch: f64,
    /// Camera shake.
    pub shake: f64,
    /// Red and blue pulled apart.
    pub rgb_split: f64,
    pub pixelate: f64,
    /// Film grain.
    pub grain: f64,
    pub sharpen: f64,
    /// Lines of an old screen.
    pub scanlines: f64,
    pub sepia: f64,
    pub invert: f64,
    /// Fewer colours, like a poster.
    pub posterize: f64,
    /// Mirror the left half onto the right (from 0.5).
    pub mirror: f64,
    /// Fill the empty edges with a blurred, enlarged copy of the picture.
    pub blur_background: bool,
    /// Make a colour transparent, such as a green screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chroma_key: Option<ChromaKey>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ChromaKey {
    pub color: String,
    /// How much a colour may differ and still disappear, 0-1.
    pub tolerance: f64,
    /// Softness of the edge, 0-1.
    pub softness: f64,
}

impl Default for ChromaKey {
    fn default() -> Self {
        Self { color: "#00b140".into(), tolerance: 0.35, softness: 0.2 }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ClipAudio {
    pub muted: bool,
    pub volume_db: f64,
    pub pan: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    pub processing: AudioProcessing,
}

/// Source-level clean-up, rendered once per source file and cached.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct AudioProcessing {
    /// Background noise reduction, 0-1.
    pub denoise: f64,
    /// Rumble filter, presence boost and gentle compression for speech.
    pub voice_enhance: bool,
    /// Normalise the source to -16 LUFS.
    pub normalize: bool,
}

impl AudioProcessing {
    pub fn is_active(&self) -> bool {
        self.denoise > 0.0 || self.voice_enhance || self.normalize
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    Crossfade,
    Dip,
    WipeLeft,
    WipeRight,
    SlideLeft,
    SlideRight,
    SlideUp,
    SlideDown,
    Zoom,
    /// Through white.
    Flash,
    Blur,
    Spin,
    Glitch,
    /// Fast, blurred slide.
    Whip,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Easing {
    #[default]
    Linear,
    Hold,
    EaseIn,
    EaseOut,
    EaseInOut,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Keyframe {
    pub time: f64,
    pub value: f64,
    /// Curve from this keyframe to the next.
    #[serde(default)]
    pub easing: Easing,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextAnimation {
    None,
    Fade,
    Pop,
    SlideUp,
    SlideLeft,
    Bounce,
    /// From large to normal.
    Zoom,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TextStyle {
    /// Inter, Montserrat, Anton or Bebas Neue.
    pub font: String,
    /// Pixels on a canvas whose short side is 1080.
    pub size: f64,
    pub weight: u16,
    pub italic: bool,
    pub uppercase: bool,
    pub align: TextAlign,
    pub color: String,
    /// Colour of the word being spoken. Empty disables the highlight.
    pub highlight_color: String,
    pub outline_color: String,
    pub outline_width: f64,
    /// Empty means no box behind the text.
    pub box_color: String,
    pub shadow: bool,
    /// Wrap width as a fraction of canvas width.
    pub max_width: f64,
    pub animation: TextAnimation,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font: "Inter".into(),
            size: 64.0,
            weight: 700,
            italic: false,
            uppercase: false,
            align: TextAlign::Center,
            color: "#ffffff".into(),
            highlight_color: String::new(),
            outline_color: "#000000".into(),
            outline_width: 4.0,
            box_color: String::new(),
            shadow: false,
            max_width: 0.86,
            animation: TextAnimation::None,
        }
    }
}

pub const FONTS: [&str; 4] = ["Inter", "Montserrat", "Anton", "Bebas Neue"];

fn short_id(prefix: &str) -> String {
    format!("{prefix}_{}", &Uuid::new_v4().simple().to_string()[..10])
}

/// Stable id for something a command creates. Applying the same commands to the same timeline
/// always gives the same ids, so later commands can refer to the results of earlier ones.
pub fn derived_id(prefix: &str, seed: &str) -> String {
    let hash =
        seed.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    format!("{prefix}_{:010x}", hash & 0xff_ffff_ffff)
}

pub fn new_clip_id() -> String {
    short_id("c")
}
pub fn new_track_id() -> String {
    short_id("t")
}
pub fn new_marker_id() -> String {
    short_id("m")
}

impl Settings {
    pub fn fps(&self) -> f64 {
        self.fps_num as f64 / self.fps_den.max(1) as f64
    }
    pub fn frame(&self, seconds: f64) -> i64 {
        (seconds * self.fps()).round() as i64
    }
    pub fn seconds(&self, frame: i64) -> f64 {
        frame as f64 * self.fps_den as f64 / self.fps_num as f64
    }
    pub fn snap(&self, seconds: f64) -> f64 {
        self.seconds(self.frame(seconds))
    }
}

impl Track {
    pub fn new(kind: TrackKind, name: impl Into<String>) -> Self {
        Self {
            id: new_track_id(),
            kind,
            name: name.into(),
            muted: false,
            solo: false,
            hidden: false,
            locked: false,
            volume_db: 0.0,
            pan: 0.0,
            clips: vec![],
        }
    }
    pub fn end(&self) -> f64 {
        self.clips.iter().map(Clip::end).fold(0.0, f64::max)
    }
}

impl Timeline {
    pub fn new(width: u32, height: u32, fps_num: u32, fps_den: u32) -> Self {
        Self {
            settings: Settings { width, height, fps_num, fps_den, background: black() },
            tracks: vec![Track::new(TrackKind::Video, "Video 1"), Track::new(TrackKind::Audio, "Audio 1")],
            markers: vec![],
            master_volume_db: 0.0,
        }
    }
    pub fn duration(&self) -> f64 {
        self.tracks.iter().map(Track::end).fold(0.0, f64::max)
    }
    pub fn clips(&self) -> impl Iterator<Item = (&Track, &Clip)> {
        self.tracks.iter().flat_map(|t| t.clips.iter().map(move |c| (t, c)))
    }
    pub fn find_clip(&self, id: &str) -> Option<(usize, usize)> {
        self.tracks
            .iter()
            .enumerate()
            .find_map(|(ti, t)| t.clips.iter().position(|c| c.id == id).map(|ci| (ti, ci)))
    }
    pub fn media_ids(&self) -> Vec<Uuid> {
        let mut ids: Vec<Uuid> = self.clips().filter_map(|(_, c)| c.media_id()).collect();
        ids.sort();
        ids.dedup();
        ids
    }
}

impl Clip {
    pub fn new(content: Content, start: f64, duration: f64) -> Self {
        Self {
            id: new_clip_id(),
            name: String::new(),
            start,
            duration,
            content,
            link: None,
            transform: Transform::default(),
            color: ColorAdjust::default(),
            effects: Effects::default(),
            audio: ClipAudio::default(),
            transition_in: None,
            keyframes: BTreeMap::new(),
        }
    }
    pub fn end(&self) -> f64 {
        self.start + self.duration
    }
    pub fn media_id(&self) -> Option<Uuid> {
        match self.content {
            Content::Media { media_id, .. } => Some(media_id),
            _ => None,
        }
    }
    pub fn speed(&self) -> f64 {
        match self.content {
            Content::Media { speed, .. } => speed,
            _ => 1.0,
        }
    }
    /// Source range (in, out) in seconds for media clips.
    pub fn source_range(&self) -> Option<(f64, f64)> {
        match self.content {
            Content::Media { source_in, speed, .. } => Some((source_in, source_in + self.duration * speed)),
            _ => None,
        }
    }

    /// The part between `from` and `to` (seconds from the clip start). Negative `from` or a
    /// `to` past the end extends the clip. All other edits that shorten, lengthen or split
    /// clips go through here so source offsets, keyframes and word timing stay in sync.
    pub fn slice(&self, from: f64, to: f64) -> Clip {
        const EPS: f64 = 1e-6;
        let mut out = self.clone();
        out.start = self.start + from;
        out.duration = to - from;
        match &mut out.content {
            Content::Media { source_in, speed, .. } => *source_in += from * *speed,
            Content::Text { words, text, .. } if !words.is_empty() => {
                let total = words.len();
                words.retain(|w| {
                    let mid = (w.start + w.end) / 2.0;
                    mid >= from && mid < to
                });
                for w in words.iter_mut() {
                    w.start = (w.start - from).max(0.0);
                    w.end = (w.end - from).min(to - from);
                }
                if words.len() != total && !words.is_empty() {
                    *text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
                }
            }
            _ => {}
        }
        if from > EPS {
            out.transition_in = None;
            out.audio.fade_in = 0.0;
            out.effects.fade_in = 0.0;
        }
        if to < self.duration - EPS {
            out.audio.fade_out = 0.0;
            out.effects.fade_out = 0.0;
        }
        for keys in out.keyframes.values_mut() {
            let at = |t: f64| crate::eval::interpolate(keys, t).unwrap_or(0.0);
            let easing_before =
                |t: f64| keys.iter().rev().find(|k| k.time <= t + EPS).map(|k| k.easing).unwrap_or_default();
            let (first, last) = (at(from), at(to));
            let first_easing = easing_before(from);
            let had_before = keys.iter().any(|k| k.time < from - EPS);
            let had_after = keys.iter().any(|k| k.time > to + EPS);
            let mut next: Vec<Keyframe> = keys
                .iter()
                .filter(|k| k.time >= from - EPS && k.time <= to + EPS)
                .map(|k| Keyframe { time: (k.time - from).max(0.0), ..k.clone() })
                .collect();
            if had_before && next.first().is_none_or(|k| k.time > EPS) {
                next.insert(0, Keyframe { time: 0.0, value: first, easing: first_easing });
            }
            if had_after && next.last().is_none_or(|k| k.time < to - from - EPS) {
                next.push(Keyframe { time: to - from, value: last, easing: Easing::Linear });
            }
            *keys = next;
        }
        out.keyframes.retain(|_, v| !v.is_empty());
        out
    }
}

/// Parses #rrggbb or #rrggbbaa.
pub fn parse_color(s: &str) -> Option<[u8; 4]> {
    let h = s.strip_prefix('#')?;
    if !h.is_ascii() || !(h.len() == 6 || h.len() == 8) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?, if h.len() == 8 { byte(6)? } else { 255 }])
}
