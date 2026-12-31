use crate::{eval::PROPERTIES, invalid, model::*, EditError};
use std::collections::HashSet;

pub const MAX_TRACKS: usize = 100;
pub const MAX_CLIPS: usize = 20_000;
/// Containers often report a duration a few frames off from the decodable content.
const SOURCE_TOLERANCE: f64 = 0.15;

fn range(what: &str, v: f64, lo: f64, hi: f64) -> Result<(), EditError> {
    if v.is_finite() && v >= lo && v <= hi {
        Ok(())
    } else {
        invalid(format!("{what} must be between {lo} and {hi}, got {v}"))
    }
}

fn color(what: &str, s: &str, optional: bool) -> Result<(), EditError> {
    if (optional && s.is_empty()) || parse_color(s).is_some() {
        Ok(())
    } else {
        invalid(format!("{what} must be #rrggbb or #rrggbbaa, got '{s}'"))
    }
}

/// Checks every invariant of the document. Runs after each batch of commands, so an invalid
/// timeline can never be stored, whoever produced it.
pub fn validate(tl: &Timeline, media: &Catalog) -> Result<(), EditError> {
    let s = &tl.settings;
    if !(16..=8192).contains(&s.width) || !(16..=8192).contains(&s.height) {
        return invalid("canvas size must be between 16 and 8192 pixels");
    }
    if !s.width.is_multiple_of(2) || !s.height.is_multiple_of(2) {
        return invalid("canvas width and height must be even");
    }
    if s.fps_num == 0 || s.fps_den == 0 {
        return invalid("invalid frame rate");
    }
    range("frame rate", s.fps(), 1.0, 240.0)?;
    color("background", &s.background, false)?;
    range("master_volume_db", tl.master_volume_db, -60.0, 24.0)?;
    if tl.tracks.len() > MAX_TRACKS {
        return invalid(format!("at most {MAX_TRACKS} tracks"));
    }
    if tl.clips().count() > MAX_CLIPS {
        return invalid(format!("at most {MAX_CLIPS} clips"));
    }
    let mut ids = HashSet::new();
    for m in &tl.markers {
        range("marker time", m.time, 0.0, 1e6)?;
        color("marker color", &m.color, false)?;
        if !ids.insert(m.id.as_str()) {
            return invalid(format!("duplicate id '{}'", m.id));
        }
    }
    for track in &tl.tracks {
        if track.id.is_empty() || !ids.insert(&track.id) {
            return invalid(format!("duplicate or empty track id '{}'", track.id));
        }
        range("track volume_db", track.volume_db, -60.0, 24.0)?;
        range("track pan", track.pan, -1.0, 1.0)?;
        let mut prev_end = i64::MIN;
        for clip in &track.clips {
            if clip.id.is_empty() || !ids.insert(&clip.id) {
                return invalid(format!("duplicate or empty clip id '{}'", clip.id));
            }
            check_clip(clip, track, s, media)
                .map_err(|e| EditError::Invalid(format!("clip '{}': {e}", clip.id)))?;
            if s.frame(clip.start) < prev_end {
                return invalid(format!("clip '{}' overlaps the previous clip on '{}'", clip.id, track.name));
            }
            prev_end = s.frame(clip.end());
        }
    }
    Ok(())
}

fn check_clip(c: &Clip, track: &Track, s: &Settings, media: &Catalog) -> Result<(), EditError> {
    range("start", c.start, 0.0, 1e6)?;
    range("duration", c.duration, 0.0, 1e6)?;
    if s.frame(c.duration) < 1 {
        return invalid("must be at least one frame long");
    }
    match &c.content {
        Content::Media { media_id, source_in, speed } => {
            let Some(info) = media.get(media_id) else {
                return invalid(format!("media {media_id} is not part of this project"));
            };
            range("speed", *speed, 0.1, 16.0)?;
            range("source_in", *source_in, 0.0, 1e6)?;
            match (track.kind, info.kind) {
                (TrackKind::Video, MediaKind::Video | MediaKind::Image) => {}
                (TrackKind::Audio, MediaKind::Video | MediaKind::Audio) => {
                    if !info.has_audio {
                        return invalid("source has no audio");
                    }
                }
                _ => return invalid(format!("{:?} media cannot be on a {:?} track", info.kind, track.kind)),
            }
            if info.kind != MediaKind::Image {
                let end = source_in + c.duration * speed;
                if end > info.duration + SOURCE_TOLERANCE {
                    return invalid(format!(
                        "uses source up to {end:.2}s but the media is {:.2}s long",
                        info.duration
                    ));
                }
            }
        }
        Content::Text { text, style, words } => {
            if track.kind == TrackKind::Audio {
                return invalid("text cannot be on an audio track");
            }
            if text.len() > 5000 {
                return invalid("text is longer than 5000 bytes");
            }
            if !FONTS.contains(&style.font.as_str()) {
                return invalid(format!("unknown font '{}', choose from {FONTS:?}", style.font));
            }
            range("text size", style.size, 4.0, 1000.0)?;
            range("text weight", style.weight as f64, 100.0, 900.0)?;
            range("outline_width", style.outline_width, 0.0, 60.0)?;
            range("max_width", style.max_width, 0.05, 1.0)?;
            color("text color", &style.color, false)?;
            color("highlight_color", &style.highlight_color, true)?;
            color("outline_color", &style.outline_color, false)?;
            color("box_color", &style.box_color, true)?;
            for w in words {
                range("word start", w.start, 0.0, c.duration + 1.0)?;
                range("word end", w.end, w.start, c.duration + 1.0)?;
            }
        }
        Content::Solid { color: col } => {
            if track.kind != TrackKind::Video {
                return invalid("solids belong on video tracks");
            }
            color("color", col, false)?;
        }
    }
    let t = &c.transform;
    for (name, v) in
        [("x", t.x), ("y", t.y), ("scale", t.scale), ("rotation", t.rotation), ("opacity", t.opacity)]
    {
        prop_range(name, v)?;
    }
    for v in [t.crop_left, t.crop_top, t.crop_right, t.crop_bottom] {
        range("crop", v, 0.0, 0.95)?;
    }
    if t.crop_left + t.crop_right > 0.95 || t.crop_top + t.crop_bottom > 0.95 {
        return invalid("crop removes the whole picture");
    }
    let k = &c.color;
    for v in
        [k.exposure, k.brightness, k.contrast, k.saturation, k.temperature, k.tint, k.shadows, k.highlights]
    {
        range("color adjustment", v, -1.0, 1.0)?;
    }
    prop_range("blur", c.effects.blur)?;
    range("vignette", c.effects.vignette, 0.0, 1.0)?;
    prop_range("volume_db", c.audio.volume_db)?;
    prop_range("pan", c.audio.pan)?;
    range("denoise", c.audio.processing.denoise, 0.0, 1.0)?;
    for v in [c.effects.fade_in, c.effects.fade_out, c.audio.fade_in, c.audio.fade_out] {
        range("fade", v, 0.0, 3600.0)?;
    }
    if let Some(tr) = &c.transition_in {
        range("transition duration", tr.duration, 0.0, c.duration)?;
        if s.frame(tr.duration) < 1 {
            return invalid("transition must be at least one frame long");
        }
    }
    for (name, keys) in &c.keyframes {
        for k in keys {
            range("keyframe time", k.time, 0.0, 1e6)?;
            prop_range(name, k.value)?;
        }
        if keys.windows(2).any(|p| p[1].time <= p[0].time) {
            return invalid(format!("keyframes of '{name}' must have increasing times"));
        }
    }
    Ok(())
}

fn prop_range(name: &str, v: f64) -> Result<(), EditError> {
    match PROPERTIES.iter().find(|p| p.0 == name) {
        Some((_, lo, hi)) => range(name, v, *lo, *hi),
        None => invalid(format!("'{name}' cannot be keyframed")),
    }
}
