use crate::{invalid, model::*, validate::validate, EditError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlaceMode {
    /// Replace whatever is underneath.
    #[default]
    Overwrite,
    /// Push later clips on the track to the right.
    Insert,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TimeRange {
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// Word timing relative to the cue start.
    #[serde(default)]
    pub words: Vec<Word>,
}

/// The only way to change a timeline. All times are timeline seconds unless noted.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Add an empty track. `index` 0 is the bottom layer; default is on top.
    AddTrack {
        kind: TrackKind,
        name: Option<String>,
        index: Option<usize>,
        id: Option<String>,
    },
    RemoveTrack {
        track_id: String,
    },
    /// Change track properties; omitted fields stay as they are.
    UpdateTrack {
        track_id: String,
        name: Option<String>,
        muted: Option<bool>,
        solo: Option<bool>,
        hidden: Option<bool>,
        locked: Option<bool>,
        volume_db: Option<f64>,
        pan: Option<f64>,
    },
    MoveTrack {
        track_id: String,
        index: usize,
    },
    /// Place part of a source file on a track. `start` defaults to the end of the track,
    /// `source_out` to the end of the source (5 seconds for images).
    AddMedia {
        track_id: String,
        media_id: Uuid,
        start: Option<f64>,
        #[serde(default)]
        source_in: f64,
        source_out: Option<f64>,
        #[serde(default)]
        mode: PlaceMode,
        id: Option<String>,
    },
    /// Place a complete clip object (text, solid or media).
    AddClip {
        track_id: String,
        clip: Box<Clip>,
        #[serde(default)]
        mode: PlaceMode,
    },
    /// Remove clips. With `ripple`, later clips on the same track close the gap.
    RemoveClips {
        clip_ids: Vec<String>,
        #[serde(default)]
        ripple: bool,
    },
    MoveClip {
        clip_id: String,
        track_id: Option<String>,
        start: f64,
        #[serde(default)]
        mode: PlaceMode,
    },
    /// Set new edges for a clip; the picture stays in place. With `ripple`, later clips on the
    /// track follow the change in length and a trimmed start does not leave a gap.
    TrimClip {
        clip_id: String,
        start: Option<f64>,
        end: Option<f64>,
        #[serde(default)]
        ripple: bool,
    },
    /// Cut clips at `time`. Without `clip_ids` every unlocked track is cut.
    Split {
        time: f64,
        clip_ids: Option<Vec<String>>,
    },
    /// Join clips that continue each other in the same source without a gap.
    MergeClips {
        clip_ids: Vec<String>,
    },
    /// Change playback speed; the same source range is kept, so the length changes.
    SetSpeed {
        clip_id: String,
        speed: f64,
        #[serde(default)]
        ripple: bool,
    },
    /// Merge partial values into a clip. Allowed keys: name, transform, color, effects, audio,
    /// and for text clips `text` and `style`, for solids `solid_color`.
    UpdateClips {
        clip_ids: Vec<String>,
        patch: serde_json::Map<String, serde_json::Value>,
    },
    /// Replace all keyframes of one property. An empty list removes the animation.
    SetKeyframes {
        clip_id: String,
        property: String,
        keyframes: Vec<Keyframe>,
    },
    /// Set or (with null) remove the transition at the start of a clip.
    SetTransition {
        clip_id: String,
        transition: Option<Transition>,
    },
    /// Move a video clip's sound to its own clip on an audio track.
    DetachAudio {
        clip_id: String,
        track_id: Option<String>,
    },
    /// Delete time ranges from all unlocked tracks (or `track_ids`). With `ripple` the rest
    /// moves left to close the gaps, keeping tracks in sync.
    DeleteRanges {
        ranges: Vec<TimeRange>,
        #[serde(default = "yes")]
        ripple: bool,
        track_ids: Option<Vec<String>>,
    },
    /// Change canvas size, frame rate or background.
    SetSettings {
        width: Option<u32>,
        height: Option<u32>,
        fps_num: Option<u32>,
        fps_den: Option<u32>,
        background: Option<String>,
        master_volume_db: Option<f64>,
    },
    /// Add subtitle cues to a subtitle track (created when omitted).
    AddCaptions {
        track_id: Option<String>,
        cues: Vec<Cue>,
        style: Option<TextStyle>,
        /// Vertical position as an offset from the centre, fraction of the height.
        y: Option<f64>,
        /// Clear the track's existing cues first.
        #[serde(default)]
        replace: bool,
    },
    AddMarker {
        time: f64,
        label: String,
        color: Option<String>,
    },
    RemoveMarker {
        marker_id: String,
    },
    /// Replace the whole document.
    ReplaceTimeline {
        timeline: Box<Timeline>,
    },
}

fn yes() -> bool {
    true
}

/// Applies all commands or none. The result is snapped to the frame grid and validated.
pub fn apply_all(tl: &Timeline, commands: &[Command], media: &Catalog) -> Result<Timeline, EditError> {
    let mut next = tl.clone();
    for (i, command) in commands.iter().enumerate() {
        apply(&mut next, command, media)
            .map_err(|e| EditError::Invalid(format!("opdracht {}: {e}", i + 1)))?;
        normalize(&mut next);
    }
    validate(&next, media)?;
    Ok(next)
}

/// Snap every clip to whole frames, keep tracks sorted and derived ids unique.
fn normalize(tl: &mut Timeline) {
    let s = tl.settings.clone();
    let mut seen = std::collections::HashSet::new();
    for track in &mut tl.tracks {
        while track.id.starts_with("t_") && !seen.insert(track.id.clone()) {
            track.id = derived_id("t", &format!("{}'", track.id));
        }
    }
    for track in &mut tl.tracks {
        for c in &mut track.clips {
            while c.id.starts_with("c_") && !seen.insert(c.id.clone()) {
                c.id = derived_id("c", &format!("{}'", c.id));
            }
            let (a, b) = (s.frame(c.start), s.frame(c.end()));
            c.start = s.seconds(a);
            c.duration = s.seconds(b - a);
            if let Some(t) = &mut c.transition_in {
                t.duration = s.snap(t.duration).min(c.duration);
            }
        }
        track.clips.retain(|c| c.duration > 0.0);
        track.clips.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
}

fn track_mut<'a>(tl: &'a mut Timeline, id: &str) -> Result<&'a mut Track, EditError> {
    let t =
        tl.tracks.iter_mut().find(|t| t.id == id).ok_or_else(|| EditError::NotFound("track", id.into()))?;
    if t.locked {
        return Err(EditError::Locked(t.name.clone()));
    }
    Ok(t)
}

fn locate(tl: &Timeline, clip_id: &str) -> Result<(usize, usize), EditError> {
    let (t, c) = tl.find_clip(clip_id).ok_or_else(|| EditError::NotFound("clip", clip_id.into()))?;
    if tl.tracks[t].locked {
        return Err(EditError::Locked(tl.tracks[t].name.clone()));
    }
    Ok((t, c))
}

/// Remove [start, end) from a track, trimming and splitting what overlaps.
fn carve(track: &mut Track, start: f64, end: f64, eps: f64) {
    let mut out = Vec::with_capacity(track.clips.len() + 1);
    for clip in track.clips.drain(..) {
        if clip.end() <= start + eps || clip.start >= end - eps {
            out.push(clip);
            continue;
        }
        let keep_left = clip.start < start - eps;
        if keep_left {
            out.push(clip.slice(0.0, start - clip.start));
        }
        if clip.end() > end + eps {
            let mut right = clip.slice(end - clip.start, clip.duration);
            if keep_left {
                right.id = derived_id("c", &format!("{}/{end:.4}", right.id));
            }
            out.push(right);
        }
    }
    track.clips = out;
}

fn shift_after(track: &mut Track, from: f64, delta: f64, eps: f64) {
    for c in &mut track.clips {
        if c.start >= from - eps {
            c.start += delta;
        }
    }
}

fn place(track: &mut Track, clip: Clip, mode: PlaceMode, eps: f64) {
    match mode {
        PlaceMode::Overwrite => carve(track, clip.start, clip.end(), eps),
        PlaceMode::Insert => {
            if let Some(i) =
                track.clips.iter().position(|c| c.start < clip.start - eps && c.end() > clip.start + eps)
            {
                split_at(track, i, clip.start);
            }
            shift_after(track, clip.start, clip.duration, eps);
        }
    }
    track.clips.push(clip);
}

fn split_at(track: &mut Track, i: usize, time: f64) {
    let clip = track.clips[i].clone();
    let at = time - clip.start;
    let mut right = clip.slice(at, clip.duration);
    right.id = derived_id("c", &format!("{}/{time:.4}", right.id));
    track.clips[i] = clip.slice(0.0, at);
    track.clips.insert(i + 1, right);
}

fn deep_merge(base: &mut serde_json::Value, patch: serde_json::Value) {
    match (base, patch) {
        (serde_json::Value::Object(b), serde_json::Value::Object(p)) => {
            for (k, v) in p {
                deep_merge(b.entry(k).or_insert(serde_json::Value::Null), v);
            }
        }
        (b, p) => *b = p,
    }
}

fn merge<T: Serialize + serde::de::DeserializeOwned>(
    target: &mut T,
    key: &str,
    patch: &serde_json::Value,
) -> Result<(), EditError> {
    let mut v = serde_json::to_value(&*target).map_err(|e| EditError::Invalid(e.to_string()))?;
    deep_merge(&mut v, patch.clone());
    *target = serde_json::from_value(v).map_err(|e| EditError::Invalid(format!("{key}: {e}")))?;
    Ok(())
}

fn apply(tl: &mut Timeline, command: &Command, media: &Catalog) -> Result<(), EditError> {
    let half_frame = 0.5 / tl.settings.fps();
    let settings = tl.settings.clone();
    match command.clone() {
        Command::AddTrack { kind, name, index, id } => {
            let n = tl.tracks.iter().filter(|t| t.kind == kind).count() + 1;
            let mut track = Track::new(kind, name.unwrap_or_else(|| format!("{kind:?} {n}")));
            track.id = id.unwrap_or_else(|| derived_id("t", &format!("{kind:?}{n}{}", track.name)));
            let at = index.unwrap_or(tl.tracks.len()).min(tl.tracks.len());
            tl.tracks.insert(at, track);
        }
        Command::RemoveTrack { track_id } => {
            track_mut(tl, &track_id)?;
            tl.tracks.retain(|t| t.id != track_id);
        }
        Command::UpdateTrack { track_id, name, muted, solo, hidden, locked, volume_db, pan } => {
            let t = tl
                .tracks
                .iter_mut()
                .find(|t| t.id == track_id)
                .ok_or_else(|| EditError::NotFound("track", track_id.clone()))?;
            if let Some(v) = name {
                t.name = v.chars().take(100).collect();
            }
            t.muted = muted.unwrap_or(t.muted);
            t.solo = solo.unwrap_or(t.solo);
            t.hidden = hidden.unwrap_or(t.hidden);
            t.locked = locked.unwrap_or(t.locked);
            t.volume_db = volume_db.unwrap_or(t.volume_db);
            t.pan = pan.unwrap_or(t.pan);
        }
        Command::MoveTrack { track_id, index } => {
            let i = tl
                .tracks
                .iter()
                .position(|t| t.id == track_id)
                .ok_or_else(|| EditError::NotFound("track", track_id.clone()))?;
            let t = tl.tracks.remove(i);
            tl.tracks.insert(index.min(tl.tracks.len()), t);
        }
        Command::AddMedia { track_id, media_id, start, source_in, source_out, mode, id } => {
            let info =
                media.get(&media_id).ok_or_else(|| EditError::NotFound("bestand", media_id.to_string()))?;
            let out = match (source_out, info.kind) {
                (Some(o), _) => o,
                (None, MediaKind::Image) => source_in + 5.0,
                (None, _) => info.duration,
            };
            if out <= source_in {
                return invalid("het eindpunt moet na het beginpunt van de bron liggen");
            }
            // Round down so the clip never asks for frames past the end of the source.
            let frames = ((out - source_in) * settings.fps() + 1e-3).floor().max(1.0) as i64;
            let track = track_mut(tl, &track_id)?;
            let at = settings.snap(start.unwrap_or_else(|| track.end()));
            let content = Content::Media { media_id, source_in, speed: 1.0 };
            let mut clip = Clip::new(content, at, settings.seconds(frames));
            clip.id = id
                .unwrap_or_else(|| derived_id("c", &format!("{}{media_id}{source_in:.4}{at:.4}", track.id)));
            place(track, clip, mode, half_frame);
        }
        Command::AddClip { track_id, clip, mode } => {
            let mut clip = *clip;
            clip.start = settings.snap(clip.start);
            clip.duration = settings.snap(clip.duration);
            place(track_mut(tl, &track_id)?, clip, mode, half_frame);
        }
        Command::RemoveClips { clip_ids, ripple } => {
            for id in clip_ids {
                let (t, c) = locate(tl, &id)?;
                let clip = tl.tracks[t].clips.remove(c);
                if ripple {
                    shift_after(&mut tl.tracks[t], clip.end(), -clip.duration, half_frame);
                }
            }
        }
        Command::MoveClip { clip_id, track_id, start, mode } => {
            let (t, c) = locate(tl, &clip_id)?;
            let target = track_id.unwrap_or_else(|| tl.tracks[t].id.clone());
            track_mut(tl, &target)?;
            let mut clip = tl.tracks[t].clips.remove(c);
            clip.start = settings.snap(start.max(0.0));
            place(track_mut(tl, &target)?, clip, mode, half_frame);
        }
        Command::TrimClip { clip_id, start, end, ripple } => {
            let (t, c) = locate(tl, &clip_id)?;
            let track = &mut tl.tracks[t];
            let old = track.clips[c].clone();
            let start = settings.snap(start.unwrap_or(old.start));
            let end = settings.snap(end.unwrap_or(old.end()));
            if end - start < half_frame {
                return invalid("zo blijft er niets van de clip over");
            }
            let mut new = old.slice(start - old.start, end - old.start);
            if matches!(new.content, Content::Media { source_in, .. } if source_in < -1e-6) {
                return invalid("de bron begint later dan dit punt");
            }
            if let Content::Media { source_in, .. } = &mut new.content {
                *source_in = source_in.max(0.0);
            }
            track.clips.remove(c);
            if ripple {
                let delta = new.duration - old.duration;
                shift_after(track, old.end(), delta, half_frame);
                new.start = old.start;
                track.clips.push(new);
            } else {
                place(track, new, PlaceMode::Overwrite, half_frame);
            }
        }
        Command::Split { time, clip_ids } => {
            let time = settings.snap(time);
            let mut cut = 0;
            for track in tl.tracks.iter_mut().filter(|t| !t.locked) {
                let hit = track.clips.iter().position(|c| {
                    c.start < time - half_frame
                        && c.end() > time + half_frame
                        && clip_ids.as_ref().is_none_or(|ids| ids.contains(&c.id))
                });
                if let Some(i) = hit {
                    split_at(track, i, time);
                    cut += 1;
                }
            }
            if cut == 0 {
                return invalid(format!("op {time:.2} s ligt geen clip om te splitsen"));
            }
        }
        Command::MergeClips { clip_ids } => {
            if clip_ids.len() < 2 {
                return invalid("selecteer minstens twee clips om samen te voegen");
            }
            let mut found = vec![];
            for id in &clip_ids {
                found.push(locate(tl, id)?);
            }
            found.sort();
            let ti = found[0].0;
            if found.windows(2).any(|w| w[1].0 != ti || w[1].1 != w[0].1 + 1) {
                return invalid("de clips moeten naast elkaar op dezelfde track liggen");
            }
            let clips = &mut tl.tracks[ti].clips;
            let first = found[0].1;
            for _ in 1..found.len() {
                let b = clips.remove(first + 1);
                let a = &mut clips[first];
                let continues = match (&a.content, &b.content) {
                    (
                        Content::Media { media_id: m1, source_in: s1, speed: v1 },
                        Content::Media { media_id: m2, source_in: s2, speed: v2 },
                    ) => m1 == m2 && v1 == v2 && (s1 + a.duration * v1 - s2).abs() < half_frame * v1 + 1e-3,
                    _ => false,
                };
                if !continues || (a.end() - b.start).abs() > half_frame {
                    return invalid("deze clips zijn geen aansluitende delen van hetzelfde bestand");
                }
                let offset = a.duration;
                a.duration += b.duration;
                a.audio.fade_out = b.audio.fade_out;
                a.effects.fade_out = b.effects.fade_out;
                for (k, keys) in b.keyframes {
                    let list = a.keyframes.entry(k).or_default();
                    for mut key in keys {
                        key.time += offset;
                        if list.last().is_none_or(|l| l.time < key.time - 1e-6) {
                            list.push(key);
                        }
                    }
                }
            }
        }
        Command::SetSpeed { clip_id, speed, ripple } => {
            if !(0.1..=16.0).contains(&speed) {
                return invalid("de snelheid moet tussen 0,1 en 16 liggen");
            }
            let (t, c) = locate(tl, &clip_id)?;
            let track = &mut tl.tracks[t];
            let mut clip = track.clips[c].clone();
            let Content::Media { speed: s, .. } = &mut clip.content else {
                return invalid("alleen video- en audioclips hebben een snelheid");
            };
            let ratio = *s / speed;
            *s = speed;
            let old_end = clip.end();
            clip.duration =
                settings.seconds(((clip.duration * ratio) * settings.fps() + 1e-3).floor().max(1.0) as i64);
            for k in clip.keyframes.values_mut().flatten() {
                k.time *= ratio;
            }
            track.clips.remove(c);
            if ripple {
                shift_after(track, old_end, clip.end() - old_end, half_frame);
                track.clips.push(clip);
            } else {
                place(track, clip, PlaceMode::Overwrite, half_frame);
            }
        }
        Command::UpdateClips { clip_ids, patch } => {
            for id in clip_ids {
                let (t, c) = locate(tl, &id)?;
                let clip = &mut tl.tracks[t].clips[c];
                for (key, value) in &patch {
                    match (key.as_str(), &mut clip.content) {
                        ("name", _) => merge(&mut clip.name, key, value)?,
                        ("transform", _) => merge(&mut clip.transform, key, value)?,
                        ("color", _) => merge(&mut clip.color, key, value)?,
                        ("effects", _) => merge(&mut clip.effects, key, value)?,
                        ("audio", _) => merge(&mut clip.audio, key, value)?,
                        ("text", Content::Text { text, words, .. }) => {
                            merge(text, key, value)?;
                            retime_words(text, words);
                        }
                        ("style", Content::Text { style, .. }) => merge(style, key, value)?,
                        ("solid_color", Content::Solid { color }) => merge(color, key, value)?,
                        _ => return invalid(format!("'{key}' kan bij deze clip niet worden gewijzigd")),
                    }
                }
            }
        }
        Command::SetKeyframes { clip_id, property, mut keyframes } => {
            let (t, c) = locate(tl, &clip_id)?;
            keyframes.sort_by(|a, b| a.time.total_cmp(&b.time));
            let map = &mut tl.tracks[t].clips[c].keyframes;
            if keyframes.is_empty() {
                map.remove(&property);
            } else {
                map.insert(property, keyframes);
            }
        }
        Command::SetTransition { clip_id, transition } => {
            let (t, c) = locate(tl, &clip_id)?;
            tl.tracks[t].clips[c].transition_in = transition;
        }
        Command::DetachAudio { clip_id, track_id } => {
            let (t, c) = locate(tl, &clip_id)?;
            let clip = &mut tl.tracks[t].clips[c];
            let audible = clip.media_id().and_then(|m| media.get(&m)).is_some_and(|m| m.has_audio);
            if !audible || clip.audio.muted {
                return invalid("deze clip heeft geen geluid om los te koppelen");
            }
            let mut sound = Clip::new(clip.content.clone(), clip.start, clip.duration);
            sound.id = derived_id("c", &format!("{}/audio", clip.id));
            sound.name = clip.name.clone();
            sound.audio = clip.audio.clone();
            for p in ["volume_db", "pan"] {
                if let Some(k) = clip.keyframes.remove(p) {
                    sound.keyframes.insert(p.into(), k);
                }
            }
            clip.audio = ClipAudio { muted: true, ..Default::default() };
            let free = |t: &Track| {
                t.kind == TrackKind::Audio
                    && !t.locked
                    && t.clips
                        .iter()
                        .all(|c| c.end() <= sound.start + half_frame || c.start >= sound.end() - half_frame)
            };
            let target = match track_id.or_else(|| tl.tracks.iter().find(|t| free(t)).map(|t| t.id.clone())) {
                Some(id) => id,
                None => {
                    let n = tl.tracks.iter().filter(|t| t.kind == TrackKind::Audio).count() + 1;
                    let mut t = Track::new(TrackKind::Audio, format!("Audio {n}"));
                    t.id = derived_id("t", &format!("audio{n}"));
                    tl.tracks.push(t);
                    tl.tracks.last().unwrap().id.clone()
                }
            };
            place(track_mut(tl, &target)?, sound, PlaceMode::Overwrite, half_frame);
        }
        Command::DeleteRanges { ranges, ripple, track_ids } => {
            let mut list: Vec<(i64, i64)> = ranges
                .iter()
                .map(|r| (settings.frame(r.start.max(0.0)), settings.frame(r.end)))
                .filter(|r| r.1 > r.0)
                .collect();
            list.sort();
            let mut merged: Vec<(i64, i64)> = vec![];
            for r in list {
                match merged.last_mut() {
                    Some(last) if r.0 <= last.1 => last.1 = last.1.max(r.1),
                    _ => merged.push(r),
                }
            }
            for track in tl.tracks.iter_mut() {
                if track.locked || track_ids.as_ref().is_some_and(|ids| !ids.contains(&track.id)) {
                    continue;
                }
                // Right to left, so earlier ranges keep their position.
                for &(a, b) in merged.iter().rev() {
                    let (a, b) = (settings.seconds(a), settings.seconds(b));
                    carve(track, a, b, half_frame);
                    if ripple {
                        shift_after(track, b, a - b, half_frame);
                    }
                }
            }
            if ripple && track_ids.is_none() {
                for &(a, b) in merged.iter().rev() {
                    let (a, b) = (settings.seconds(a), settings.seconds(b));
                    tl.markers.retain(|m| m.time < a || m.time >= b);
                    for m in tl.markers.iter_mut().filter(|m| m.time >= b) {
                        m.time -= b - a;
                    }
                }
            }
        }
        Command::SetSettings { width, height, fps_num, fps_den, background, master_volume_db } => {
            let s = &mut tl.settings;
            s.width = width.unwrap_or(s.width);
            s.height = height.unwrap_or(s.height);
            s.fps_num = fps_num.unwrap_or(s.fps_num);
            s.fps_den = fps_den.unwrap_or(s.fps_den);
            if s.fps_num == 0 || s.fps_den == 0 {
                return invalid("ongeldige beeldsnelheid");
            }
            if let Some(b) = background {
                s.background = b;
            }
            tl.master_volume_db = master_volume_db.unwrap_or(tl.master_volume_db);
        }
        Command::AddCaptions { track_id, cues, style, y, replace } => {
            let id = match track_id {
                Some(id) => id,
                None => {
                    let n = tl.tracks.iter().filter(|t| t.kind == TrackKind::Subtitle).count() + 1;
                    let mut t = Track::new(TrackKind::Subtitle, format!("Ondertiteling {n}"));
                    t.id = derived_id("t", &format!("subtitle{n}"));
                    tl.tracks.push(t);
                    tl.tracks.last().unwrap().id.clone()
                }
            };
            let track = track_mut(tl, &id)?;
            if track.kind != TrackKind::Subtitle {
                return invalid("ondertitels horen op een ondertiteltrack");
            }
            if replace {
                track.clips.clear();
            }
            let style = style.unwrap_or_default();
            for cue in cues {
                let (start, end) = (settings.snap(cue.start.max(0.0)), settings.snap(cue.end));
                if end - start < half_frame || cue.text.trim().is_empty() {
                    continue;
                }
                let content = Content::Text { text: cue.text, style: style.clone(), words: cue.words };
                let mut clip = Clip::new(content, start, end - start);
                clip.id = derived_id("c", &format!("{}{start:.4}", track.id));
                clip.transform.y = y.unwrap_or(0.36);
                place(track, clip, PlaceMode::Overwrite, half_frame);
            }
        }
        Command::AddMarker { time, label, color } => {
            let m = Marker {
                id: new_marker_id(),
                time: settings.snap(time),
                label: label.chars().take(200).collect(),
                color: color.unwrap_or_else(marker_color),
            };
            tl.markers.push(m);
            tl.markers.sort_by(|a, b| a.time.total_cmp(&b.time));
        }
        Command::RemoveMarker { marker_id } => {
            let n = tl.markers.len();
            tl.markers.retain(|m| m.id != marker_id);
            if tl.markers.len() == n {
                return Err(EditError::NotFound("marker", marker_id));
            }
        }
        Command::ReplaceTimeline { timeline } => {
            if timeline.settings.fps_num == 0 || timeline.settings.fps_den == 0 {
                return invalid("ongeldige beeldsnelheid");
            }
            *tl = *timeline;
        }
    }
    Ok(())
}

/// After a caption's text was corrected by hand, keep the old timing when the number of
/// words is unchanged; otherwise spread the words evenly.
fn retime_words(text: &str, words: &mut Vec<Word>) {
    let (Some(first), Some(last)) = (words.first(), words.last()) else { return };
    let (from, to) = (first.start, last.end);
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() == words.len() {
        for (w, p) in words.iter_mut().zip(parts) {
            w.text = p.into();
        }
    } else {
        let step = (to - from) / parts.len().max(1) as f64;
        *words = parts
            .iter()
            .enumerate()
            .map(|(i, p)| Word {
                text: (*p).into(),
                start: from + step * i as f64,
                end: from + step * (i + 1) as f64,
            })
            .collect();
    }
}
