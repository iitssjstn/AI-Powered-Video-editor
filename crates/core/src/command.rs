use crate::{effects, effects::Preset, invalid, model::*, validate::validate, EditError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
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
    /// `source_out` to the end of the source (5 seconds for images). On a video track the sound
    /// becomes a linked clip on an audio track, unless `separate_audio` is false.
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
        separate_audio: Option<bool>,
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
    /// Apply a ready-made look, effect or movement. `strength` is 0-1, default 0.5. Give
    /// `clip_ids`, or leave them out for all pictures. With `start` and `end` (timeline seconds)
    /// it only lasts that long, for example half a second of glitch.
    ApplyEffect {
        effect: Preset,
        strength: Option<f64>,
        clip_ids: Option<Vec<String>>,
        start: Option<f64>,
        end: Option<f64>,
    },
    /// Set or (with null) remove the transition at the start of a clip.
    SetTransition {
        clip_id: String,
        transition: Option<Transition>,
    },
    /// Move a video clip's sound to its own, linked clip on an audio track.
    DetachAudio {
        clip_id: String,
        track_id: Option<String>,
    },
    /// Link clips so they are edited as one, or unlink them.
    SetLink {
        clip_ids: Vec<String>,
        linked: bool,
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

fn track_index(tl: &mut Timeline, id: &str) -> Result<usize, EditError> {
    track_mut(tl, id)?;
    Ok(tl.tracks.iter().position(|t| t.id == id).unwrap_or_default())
}

fn locate(tl: &Timeline, clip_id: &str) -> Result<(usize, usize), EditError> {
    let (t, c) = tl.find_clip(clip_id).ok_or_else(|| EditError::NotFound("clip", clip_id.into()))?;
    if tl.tracks[t].locked {
        return Err(EditError::Locked(tl.tracks[t].name.clone()));
    }
    Ok((t, c))
}

type Links = HashSet<String>;

fn links(tl: &Timeline) -> Links {
    tl.clips().filter_map(|(_, c)| c.link.clone()).collect()
}

/// Link for the part of a clip after a cut at `at`. Both clips of a pair get the same answer, so
/// the parts on either side of the cut stay paired with each other. `used` are the links from
/// before the command.
fn relink(used: &Links, link: &Option<String>, at: f64) -> Option<String> {
    let mut new = derived_id("l", &format!("{}/{at:.4}", link.as_ref()?));
    while used.contains(&new) {
        new = derived_id("l", &format!("{new}'"));
    }
    Some(new)
}

/// The given clips and everything linked to them, without clips on locked tracks.
fn with_linked(tl: &Timeline, ids: &[String]) -> Vec<String> {
    let links: Links =
        tl.clips().filter(|(_, c)| ids.contains(&c.id)).filter_map(|(_, c)| c.link.clone()).collect();
    tl.clips()
        .filter(|(t, c)| {
            ids.contains(&c.id) || (!t.locked && c.link.as_ref().is_some_and(|l| links.contains(l)))
        })
        .map(|(_, c)| c.id.clone())
        .collect()
}

/// Sound that belongs to a picture: audio clips linked to clip `id` on a video track.
fn sound_of(tl: &Timeline, id: &str) -> Vec<String> {
    let on = |kind: TrackKind| tl.clips().filter(move |(t, _)| t.kind == kind);
    let Some(link) = on(TrackKind::Video).find(|(_, c)| c.id == id).and_then(|(_, c)| c.link.clone()) else {
        return vec![];
    };
    on(TrackKind::Audio)
        .filter(|(t, c)| !t.locked && c.link.as_ref() == Some(&link))
        .map(|(_, c)| c.id.clone())
        .collect()
}

/// Remove [start, end) from a track, trimming and splitting what overlaps. With `only`, clips
/// with other links are left alone.
fn carve(track: &mut Track, start: f64, end: f64, eps: f64, used: &Links, only: Option<&Links>) {
    let mut out = Vec::with_capacity(track.clips.len() + 1);
    for clip in track.clips.drain(..) {
        let spared = only.is_some_and(|o| clip.link.as_ref().is_none_or(|l| !o.contains(l)));
        if spared || clip.end() <= start + eps || clip.start >= end - eps {
            out.push(clip);
            continue;
        }
        let keep_left = clip.start < start - eps;
        if keep_left {
            out.push(clip.slice(0.0, start - clip.start));
        }
        if clip.end() > end + eps {
            let mut right = clip.slice(end - clip.start, clip.duration);
            right.link = relink(used, &clip.link, end);
            if keep_left {
                right.id = derived_id("c", &format!("{}/{end:.4}", right.id));
            }
            out.push(right);
        }
    }
    track.clips = out;
}

/// Make room on track `ti`; what is linked to the clips there goes with them.
fn clear(tl: &mut Timeline, ti: usize, start: f64, end: f64, eps: f64) {
    let used = links(tl);
    let hit: Links = tl.tracks[ti]
        .clips
        .iter()
        .filter(|c| c.end() > start + eps && c.start < end - eps)
        .filter_map(|c| c.link.clone())
        .collect();
    for (i, track) in tl.tracks.iter_mut().enumerate().filter(|(i, t)| *i == ti || !t.locked) {
        carve(track, start, end, eps, &used, (i != ti).then_some(&hit));
    }
}

/// Move everything on track `ti` from `from` onwards, with what is linked to it.
fn ripple(tl: &mut Timeline, ti: usize, from: f64, delta: f64, eps: f64) {
    let hit: Links =
        tl.tracks[ti].clips.iter().filter(|c| c.start >= from - eps).filter_map(|c| c.link.clone()).collect();
    for (i, track) in tl.tracks.iter_mut().enumerate().filter(|(i, t)| *i == ti || !t.locked) {
        for c in &mut track.clips {
            if (i == ti && c.start >= from - eps)
                || (i != ti && c.link.as_ref().is_some_and(|l| hit.contains(l)))
            {
                c.start = (c.start + delta).max(0.0);
            }
        }
    }
}

fn shift_after(track: &mut Track, from: f64, delta: f64, eps: f64) {
    for c in &mut track.clips {
        if c.start >= from - eps {
            c.start += delta;
        }
    }
}

fn place(tl: &mut Timeline, ti: usize, clip: Clip, mode: PlaceMode, eps: f64) {
    match mode {
        PlaceMode::Overwrite => clear(tl, ti, clip.start, clip.end(), eps),
        PlaceMode::Insert => {
            let under = |c: &&Clip| c.start < clip.start - eps && c.end() > clip.start + eps;
            if let Some(id) = tl.tracks[ti].clips.iter().find(under).map(|c| c.id.clone()) {
                split(tl, clip.start, Some(&with_linked(tl, &[id])), eps);
            }
            ripple(tl, ti, clip.start, clip.duration, eps);
        }
    }
    tl.tracks[ti].clips.push(clip);
}

fn is_free(track: &Track, clip: &Clip, eps: f64) -> bool {
    track.clips.iter().all(|c| c.end() <= clip.start + eps || c.start >= clip.end() - eps)
}

/// Put sound on its preferred audio track, or on another one when something else is there.
/// Nothing is overwritten.
fn seat(tl: &mut Timeline, clip: Clip, preferred: Option<&str>, eps: f64) {
    let fits = |t: &Track| t.kind == TrackKind::Audio && !t.locked && is_free(t, &clip, eps);
    let found = tl
        .tracks
        .iter()
        .position(|t| Some(t.id.as_str()) == preferred && fits(t))
        .or_else(|| tl.tracks.iter().position(fits));
    let ti = found.unwrap_or_else(|| {
        let n = tl.tracks.iter().filter(|t| t.kind == TrackKind::Audio).count() + 1;
        let mut t = Track::new(TrackKind::Audio, format!("Audio {n}"));
        t.id = derived_id("t", &format!("audio{n}"));
        while tl.tracks.iter().any(|x| x.id == t.id) {
            t.id = derived_id("t", &format!("{}'", t.id));
        }
        tl.tracks.push(t);
        tl.tracks.len() - 1
    });
    tl.tracks[ti].clips.push(clip);
}

/// After a ripple, linked sound can end up on top of something that did not move, such as music.
/// That sound moves to another audio track.
fn settle(tl: &mut Timeline, eps: f64) {
    for ti in 0..tl.tracks.len() {
        if tl.tracks[ti].kind != TrackKind::Audio || tl.tracks[ti].locked {
            continue;
        }
        let mut clips = std::mem::take(&mut tl.tracks[ti].clips);
        // What is not linked keeps its place.
        clips.sort_by(|a, b| a.link.is_some().cmp(&b.link.is_some()).then(a.start.total_cmp(&b.start)));
        let mut displaced = vec![];
        for c in clips {
            if c.link.is_some() && !is_free(&tl.tracks[ti], &c, eps) {
                displaced.push(c);
            } else {
                tl.tracks[ti].clips.push(c);
            }
        }
        for c in displaced {
            seat(tl, c, None, eps);
        }
    }
}

/// Put the other members of a group back: pictures overwrite, sound looks for a free place.
fn place_rest(tl: &mut Timeline, rest: Vec<(String, Clip)>, eps: f64) {
    for (track_id, clip) in rest {
        match tl.tracks.iter().position(|t| t.id == track_id) {
            Some(ti) if tl.tracks[ti].kind != TrackKind::Audio => {
                place(tl, ti, clip, PlaceMode::Overwrite, eps)
            }
            _ => seat(tl, clip, Some(&track_id), eps),
        }
    }
}

/// Take a clip and its linked clips off the timeline: (its track, itself, the others with their
/// track ids).
type Group = (usize, Clip, Vec<(String, Clip)>);
fn lift(tl: &mut Timeline, id: &str) -> Result<Group, EditError> {
    let (ti, _) = locate(tl, id)?;
    let ids = with_linked(tl, &[id.to_string()]);
    let mut main = None;
    let mut rest = vec![];
    for (i, track) in tl.tracks.iter_mut().enumerate() {
        let (out, keep): (Vec<Clip>, Vec<Clip>) = track.clips.drain(..).partition(|c| ids.contains(&c.id));
        track.clips = keep;
        for c in out {
            if i == ti && c.id == id {
                main = Some(c);
            } else {
                rest.push((track.id.clone(), c));
            }
        }
    }
    Ok((ti, main.ok_or_else(|| EditError::NotFound("clip", id.into()))?, rest))
}

/// Cut the clips under `time` on all unlocked tracks, or only those in `ids`. Returns how many.
fn split(tl: &mut Timeline, time: f64, ids: Option<&[String]>, eps: f64) -> usize {
    let used = links(tl);
    let mut cut = 0;
    for track in tl.tracks.iter_mut().filter(|t| !t.locked) {
        let hit = track.clips.iter().position(|c| {
            c.start < time - eps && c.end() > time + eps && ids.is_none_or(|ids| ids.contains(&c.id))
        });
        let Some(i) = hit else { continue };
        let clip = track.clips[i].clone();
        let at = time - clip.start;
        let mut right = clip.slice(at, clip.duration);
        right.id = derived_id("c", &format!("{}/{time:.4}", right.id));
        right.link = relink(&used, &clip.link, time);
        track.clips[i] = clip.slice(0.0, at);
        track.clips.insert(i + 1, right);
        cut += 1;
    }
    cut
}

/// Give the sound of a video clip its own clip on an audio track, linked to the picture.
fn separate(tl: &mut Timeline, id: &str, preferred: Option<&str>, eps: f64) -> Result<(), EditError> {
    let (t, c) = locate(tl, id)?;
    let used = links(tl);
    let clip = &mut tl.tracks[t].clips[c];
    let link = clip.link.clone().or_else(|| relink(&used, &Some(clip.id.clone()), 0.0));
    clip.link = link.clone();
    let mut sound = Clip::new(clip.content.clone(), clip.start, clip.duration);
    sound.id = derived_id("c", &format!("{}/audio", clip.id));
    sound.name = clip.name.clone();
    sound.link = link;
    sound.audio = clip.audio.clone();
    sound.transition_in = clip.transition_in.as_ref().map(sound_transition);
    for p in ["volume_db", "pan"] {
        if let Some(k) = clip.keyframes.remove(p) {
            sound.keyframes.insert(p.into(), k);
        }
    }
    clip.audio = ClipAudio { muted: true, ..Default::default() };
    seat(tl, sound, preferred, eps);
    Ok(())
}

/// Under every kind of picture transition the sound fades over.
fn sound_transition(t: &Transition) -> Transition {
    Transition { kind: TransitionKind::Crossfade, duration: t.duration }
}

/// Join clips `first..first + n` of a track when they continue each other in the same source.
fn join(clips: &mut Vec<Clip>, first: usize, n: usize, half_frame: f64) -> bool {
    let continues = |a: &Clip, b: &Clip| match (&a.content, &b.content) {
        (
            Content::Media { media_id: m1, source_in: s1, speed: v1 },
            Content::Media { media_id: m2, source_in: s2, speed: v2 },
        ) => {
            m1 == m2
                && v1 == v2
                && (s1 + a.duration * v1 - s2).abs() < half_frame * v1 + 1e-3
                && (a.end() - b.start).abs() <= half_frame
        }
        _ => false,
    };
    if !clips[first..first + n].windows(2).all(|w| continues(&w[0], &w[1])) {
        return false;
    }
    for _ in 1..n {
        let b = clips.remove(first + 1);
        let a = &mut clips[first];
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
    true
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
        Command::AddMedia { track_id, media_id, start, source_in, source_out, mode, id, separate_audio } => {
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
            let split_sound =
                track.kind == TrackKind::Video && info.has_audio && separate_audio.unwrap_or(true);
            let id = clip.id.clone();
            let ti = track_index(tl, &track_id)?;
            place(tl, ti, clip, mode, half_frame);
            if split_sound {
                separate(tl, &id, None, half_frame)?;
            }
            settle(tl, half_frame);
        }
        Command::AddClip { track_id, clip, mode } => {
            let mut clip = *clip;
            clip.start = settings.snap(clip.start);
            clip.duration = settings.snap(clip.duration);
            let audible = clip.media_id().and_then(|m| media.get(&m)).is_some_and(|m| m.has_audio);
            let ti = track_index(tl, &track_id)?;
            let split_sound =
                tl.tracks[ti].kind == TrackKind::Video && audible && !clip.audio.muted && clip.link.is_none();
            let id = clip.id.clone();
            place(tl, ti, clip, mode, half_frame);
            if split_sound {
                separate(tl, &id, None, half_frame)?;
            }
            settle(tl, half_frame);
        }
        Command::RemoveClips { clip_ids, ripple: close } => {
            for id in &clip_ids {
                locate(tl, id)?;
            }
            for id in clip_ids {
                // Already gone when it was linked to an earlier one in the list.
                if tl.find_clip(&id).is_none() {
                    continue;
                }
                let (ti, clip, _) = lift(tl, &id)?;
                if close {
                    ripple(tl, ti, clip.end(), -clip.duration, half_frame);
                }
            }
            settle(tl, half_frame);
        }
        Command::MoveClip { clip_id, track_id, start, mode } => {
            if let Some(t) = &track_id {
                track_mut(tl, t)?;
            }
            let (from, mut clip, mut rest) = lift(tl, &clip_id)?;
            let earliest = rest.iter().map(|r| r.1.start).fold(clip.start, f64::min);
            let delta = (settings.snap(start.max(0.0)) - clip.start).max(-earliest);
            clip.start += delta;
            rest.iter_mut().for_each(|r| r.1.start += delta);
            let ti = match track_id {
                Some(t) => track_index(tl, &t)?,
                None => from,
            };
            place(tl, ti, clip, mode, half_frame);
            place_rest(tl, rest, half_frame);
            settle(tl, half_frame);
        }
        Command::TrimClip { clip_id, start, end, ripple: close } => {
            let (ti, old, rest) = lift(tl, &clip_id)?;
            let start = settings.snap(start.unwrap_or(old.start));
            let end = settings.snap(end.unwrap_or(old.end()));
            // Linked clips follow at the edges they have in common.
            let near = |a: f64, b: f64| (a - b).abs() <= half_frame;
            let trim = |c: &Clip| -> Result<Clip, EditError> {
                let from = if near(c.start, old.start) { start } else { c.start };
                let to = if near(c.end(), old.end()) { end } else { c.end() };
                if to - from < half_frame {
                    return invalid("zo blijft er niets van de clip over");
                }
                let mut new = c.slice(from - c.start, to - c.start);
                if let Content::Media { source_in, .. } = &mut new.content {
                    if *source_in < -1e-6 {
                        return invalid("de bron begint later dan dit punt");
                    }
                    *source_in = source_in.max(0.0);
                }
                // The clip still follows the one before it, so the transition between them stays.
                if close {
                    new.transition_in = c.transition_in.clone();
                }
                Ok(new)
            };
            let mut new = trim(&old)?;
            let mut rest =
                rest.iter().map(|(t, c)| Ok((t.clone(), trim(c)?))).collect::<Result<Vec<_>, EditError>>()?;
            if close {
                ripple(tl, ti, old.end(), new.duration - old.duration, half_frame);
                let back = old.start - new.start;
                new.start += back;
                rest.iter_mut().for_each(|r| r.1.start = (r.1.start + back).max(0.0));
                tl.tracks[ti].clips.push(new);
            } else {
                place(tl, ti, new, PlaceMode::Overwrite, half_frame);
            }
            place_rest(tl, rest, half_frame);
            settle(tl, half_frame);
        }
        Command::Split { time, clip_ids } => {
            let time = settings.snap(time);
            let ids = clip_ids.map(|ids| with_linked(tl, &ids));
            if split(tl, time, ids.as_deref(), half_frame) == 0 {
                return invalid(format!("op {time:.2} s ligt geen clip om te splitsen"));
            }
        }
        Command::MergeClips { clip_ids } => {
            let mut found = vec![];
            for id in &clip_ids {
                found.push(locate(tl, id)?);
            }
            found.sort();
            found.dedup();
            // Neighbours per track; a picture and its sound may both be selected.
            let mut runs: Vec<(usize, usize, usize)> = vec![];
            for (t, c) in found {
                match runs.last_mut() {
                    Some((rt, first, n)) if *rt == t && c == *first + *n => *n += 1,
                    Some((rt, ..)) if *rt == t => {
                        return invalid("de clips moeten naast elkaar op dezelfde track liggen")
                    }
                    _ => runs.push((t, c, 1)),
                }
            }
            if runs.iter().all(|r| r.2 < 2) {
                return invalid("selecteer minstens twee clips om samen te voegen");
            }
            for (t, first, n) in runs.into_iter().filter(|r| r.2 > 1) {
                let old: Links =
                    tl.tracks[t].clips[first..first + n].iter().filter_map(|c| c.link.clone()).collect();
                let link = tl.tracks[t].clips[first].link.clone();
                if !join(&mut tl.tracks[t].clips, first, n, half_frame) {
                    return invalid("deze clips zijn geen aansluitende delen van hetzelfde bestand");
                }
                // The other halves now all belong to the joined clip.
                for track in tl.tracks.iter_mut().filter(|x| !x.locked) {
                    let hit = |c: &Clip| c.link.as_ref().is_some_and(|l| old.contains(l));
                    for c in track.clips.iter_mut().filter(|c| hit(c)) {
                        c.link = link.clone();
                    }
                    let mine: Vec<usize> = (0..track.clips.len())
                        .filter(|i| track.clips[*i].link == link && link.is_some())
                        .collect();
                    if mine.len() > 1 && mine.windows(2).all(|w| w[1] == w[0] + 1) {
                        join(&mut track.clips, mine[0], mine.len(), half_frame);
                    }
                }
            }
        }
        Command::SetSpeed { clip_id, speed, ripple: close } => {
            if !(0.1..=16.0).contains(&speed) {
                return invalid("de snelheid moet tussen 0,1 en 16 liggen");
            }
            let (ti, mut clip, mut rest) = lift(tl, &clip_id)?;
            let old_end = clip.end();
            let from = clip.start;
            for c in std::iter::once(&mut clip).chain(rest.iter_mut().map(|r| &mut r.1)) {
                let Content::Media { speed: s, .. } = &mut c.content else {
                    return invalid("alleen video- en audioclips hebben een snelheid");
                };
                let ratio = *s / speed;
                *s = speed;
                c.start = settings.snap(from + (c.start - from) * ratio).max(0.0);
                c.duration =
                    settings.seconds(((c.duration * ratio) * settings.fps() + 1e-3).floor().max(1.0) as i64);
                for k in c.keyframes.values_mut().flatten() {
                    k.time *= ratio;
                }
            }
            if close {
                ripple(tl, ti, old_end, clip.end() - old_end, half_frame);
                tl.tracks[ti].clips.push(clip);
            } else {
                place(tl, ti, clip, PlaceMode::Overwrite, half_frame);
            }
            place_rest(tl, rest, half_frame);
            settle(tl, half_frame);
        }
        Command::UpdateClips { clip_ids, patch } => {
            for id in clip_ids {
                locate(tl, &id)?;
                let sound = sound_of(tl, &id);
                for (key, value) in &patch {
                    // Sound settings of a picture belong to its separate sound clip.
                    if key == "audio" && !sound.is_empty() {
                        for s in &sound {
                            let (t, c) = locate(tl, s)?;
                            merge(&mut tl.tracks[t].clips[c].audio, key, value)?;
                        }
                        continue;
                    }
                    let (t, c) = locate(tl, &id)?;
                    let clip = &mut tl.tracks[t].clips[c];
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
            locate(tl, &clip_id)?;
            keyframes.sort_by(|a, b| a.time.total_cmp(&b.time));
            let mut targets = vec![clip_id];
            if ["volume_db", "pan"].contains(&property.as_str()) {
                let sound = sound_of(tl, &targets[0]);
                if !sound.is_empty() {
                    targets = sound;
                }
            }
            for id in targets {
                let (t, c) = locate(tl, &id)?;
                let map = &mut tl.tracks[t].clips[c].keyframes;
                if keyframes.is_empty() {
                    map.remove(&property);
                } else {
                    map.insert(property.clone(), keyframes.clone());
                }
            }
        }
        Command::ApplyEffect { effect, strength, clip_ids, start, end } => {
            for id in clip_ids.iter().flatten() {
                locate(tl, id)?;
            }
            let whole = start.is_none() && end.is_none();
            let (from, to) = (settings.snap(start.unwrap_or(0.0)), settings.snap(end.unwrap_or(1e6)));
            let mut done = 0;
            for track in tl.tracks.iter_mut().filter(|t| t.kind != TrackKind::Audio && !t.locked) {
                for clip in &mut track.clips {
                    let chosen = match &clip_ids {
                        Some(ids) => ids.contains(&clip.id),
                        None => clip.media_id().is_some(),
                    };
                    if !chosen || clip.end() <= from + half_frame || clip.start >= to - half_frame {
                        continue;
                    }
                    let range = (!whole).then_some((from - clip.start, to - clip.start));
                    // Covering the whole clip is the same as no range.
                    let range = range.filter(|r| r.0 > half_frame || r.1 < clip.duration - half_frame);
                    effects::apply(clip, effect, strength.unwrap_or(0.5), range);
                    done += 1;
                }
            }
            if done == 0 {
                return invalid("hier ligt geen beeld om een effect op te zetten");
            }
        }
        Command::SetTransition { clip_id, transition } => {
            let (t, c) = locate(tl, &clip_id)?;
            for id in sound_of(tl, &clip_id) {
                let (t, c) = locate(tl, &id)?;
                tl.tracks[t].clips[c].transition_in = transition.as_ref().map(sound_transition);
            }
            tl.tracks[t].clips[c].transition_in = transition;
        }
        Command::DetachAudio { clip_id, track_id } => {
            let (t, c) = locate(tl, &clip_id)?;
            let clip = &tl.tracks[t].clips[c];
            let audible = clip.media_id().and_then(|m| media.get(&m)).is_some_and(|m| m.has_audio);
            if !audible || clip.audio.muted || tl.tracks[t].kind != TrackKind::Video {
                return invalid("deze clip heeft geen geluid om los te koppelen");
            }
            separate(tl, &clip_id, track_id.as_deref(), half_frame)?;
        }
        Command::SetLink { clip_ids, linked } => {
            let used = links(tl);
            let link =
                clip_ids.first().filter(|_| linked).and_then(|id| relink(&used, &Some(id.clone()), 0.0));
            for id in clip_ids {
                let (t, c) = locate(tl, &id)?;
                tl.tracks[t].clips[c].link = link.clone();
            }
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
            let used = links(tl);
            for track in tl.tracks.iter_mut() {
                if track.locked || track_ids.as_ref().is_some_and(|ids| !ids.contains(&track.id)) {
                    continue;
                }
                // Right to left, so earlier ranges keep their position.
                for &(a, b) in merged.iter().rev() {
                    let (a, b) = (settings.seconds(a), settings.seconds(b));
                    carve(track, a, b, half_frame, &used, None);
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
                carve(track, clip.start, clip.end(), half_frame, &Links::new(), None);
                track.clips.push(clip);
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
