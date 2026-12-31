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
        invalid(format!("{what} moet tussen {lo} en {hi} liggen, niet {v}"))
    }
}

fn color(what: &str, s: &str, optional: bool) -> Result<(), EditError> {
    if (optional && s.is_empty()) || parse_color(s).is_some() {
        Ok(())
    } else {
        invalid(format!("{what} moet een kleur als #rrggbb zijn, niet '{s}'"))
    }
}

/// Checks every invariant of the document. Runs after each batch of commands, so an invalid
/// timeline can never be stored, whoever produced it.
pub fn validate(tl: &Timeline, media: &Catalog) -> Result<(), EditError> {
    let s = &tl.settings;
    if !(16..=8192).contains(&s.width) || !(16..=8192).contains(&s.height) {
        return invalid("het beeldformaat moet tussen 16 en 8192 pixels liggen");
    }
    if !s.width.is_multiple_of(2) || !s.height.is_multiple_of(2) {
        return invalid("breedte en hoogte moeten even getallen zijn");
    }
    if s.fps_num == 0 || s.fps_den == 0 {
        return invalid("ongeldige beeldsnelheid");
    }
    range("de beeldsnelheid", s.fps(), 1.0, 240.0)?;
    color("de achtergrond", &s.background, false)?;
    range("het totaalvolume", tl.master_volume_db, -60.0, 24.0)?;
    if tl.tracks.len() > MAX_TRACKS {
        return invalid(format!("er zijn hooguit {MAX_TRACKS} tracks mogelijk"));
    }
    if tl.clips().count() > MAX_CLIPS {
        return invalid(format!("er zijn hooguit {MAX_CLIPS} clips mogelijk"));
    }
    let mut ids = HashSet::new();
    for m in &tl.markers {
        range("de tijd van de marker", m.time, 0.0, 1e6)?;
        color("de kleur van de marker", &m.color, false)?;
        if !ids.insert(m.id.as_str()) {
            return invalid(format!("id '{}' komt dubbel voor", m.id));
        }
    }
    for track in &tl.tracks {
        if track.id.is_empty() || !ids.insert(&track.id) {
            return invalid(format!("track-id '{}' is leeg of komt dubbel voor", track.id));
        }
        range("het trackvolume", track.volume_db, -60.0, 24.0)?;
        range("de trackbalans", track.pan, -1.0, 1.0)?;
        let mut prev_end = i64::MIN;
        for clip in &track.clips {
            if clip.id.is_empty() || !ids.insert(&clip.id) {
                return invalid(format!("clip-id '{}' is leeg of komt dubbel voor", clip.id));
            }
            check_clip(clip, track, s, media)
                .map_err(|e| EditError::Invalid(format!("clip '{}': {e}", clip.id)))?;
            if s.frame(clip.start) < prev_end {
                return invalid(format!("clip '{}' overlapt de vorige clip op '{}'", clip.id, track.name));
            }
            prev_end = s.frame(clip.end());
        }
    }
    Ok(())
}

fn check_clip(c: &Clip, track: &Track, s: &Settings, media: &Catalog) -> Result<(), EditError> {
    range("het begin", c.start, 0.0, 1e6)?;
    range("de duur", c.duration, 0.0, 1e6)?;
    if s.frame(c.duration) < 1 {
        return invalid("moet minstens één beeld lang zijn");
    }
    match &c.content {
        Content::Media { media_id, source_in, speed } => {
            let Some(info) = media.get(media_id) else {
                return invalid(format!("bestand {media_id} hoort niet bij dit project"));
            };
            range("de snelheid", *speed, 0.1, 16.0)?;
            range("het beginpunt in de bron", *source_in, 0.0, 1e6)?;
            match (track.kind, info.kind) {
                (TrackKind::Video, MediaKind::Video | MediaKind::Image) => {}
                (TrackKind::Audio, MediaKind::Video | MediaKind::Audio) => {
                    if !info.has_audio {
                        return invalid("dit bestand heeft geen geluid");
                    }
                }
                _ => return invalid(format!("{:?} media cannot be on a {:?} track", info.kind, track.kind)),
            }
            if info.kind != MediaKind::Image {
                let end = source_in + c.duration * speed;
                if end > info.duration + SOURCE_TOLERANCE {
                    return invalid(format!(
                        "gebruikt de bron tot {end:.2} s, maar het bestand is {:.2} s lang",
                        info.duration
                    ));
                }
            }
        }
        Content::Text { text, style, words } => {
            if track.kind == TrackKind::Audio {
                return invalid("tekst kan niet op een audiotrack");
            }
            if text.len() > 5000 {
                return invalid("de tekst is te lang");
            }
            if !FONTS.contains(&style.font.as_str()) {
                return invalid(format!("onbekend lettertype '{}', kies uit {FONTS:?}", style.font));
            }
            range("de tekstgrootte", style.size, 4.0, 1000.0)?;
            range("de letterdikte", style.weight as f64, 100.0, 900.0)?;
            range("de randdikte", style.outline_width, 0.0, 60.0)?;
            range("de tekstbreedte", style.max_width, 0.05, 1.0)?;
            color("de tekstkleur", &style.color, false)?;
            color("de markeerkleur", &style.highlight_color, true)?;
            color("de randkleur", &style.outline_color, false)?;
            color("de vlakkleur", &style.box_color, true)?;
            for w in words {
                range("het begin van een woord", w.start, 0.0, c.duration + 1.0)?;
                range("het einde van een woord", w.end, w.start, c.duration + 1.0)?;
            }
        }
        Content::Solid { color: col } => {
            if track.kind != TrackKind::Video {
                return invalid("kleurvlakken horen op een videotrack");
            }
            color("de kleur", col, false)?;
        }
    }
    let t = &c.transform;
    for (name, v) in
        [("x", t.x), ("y", t.y), ("scale", t.scale), ("rotation", t.rotation), ("opacity", t.opacity)]
    {
        prop_range(name, v)?;
    }
    for v in [t.crop_left, t.crop_top, t.crop_right, t.crop_bottom] {
        range("bijsnijden", v, 0.0, 0.95)?;
    }
    if t.crop_left + t.crop_right > 0.95 || t.crop_top + t.crop_bottom > 0.95 {
        return invalid("zo wordt het hele beeld weggesneden");
    }
    let k = &c.color;
    for v in
        [k.exposure, k.brightness, k.contrast, k.saturation, k.temperature, k.tint, k.shadows, k.highlights]
    {
        range("de kleurcorrectie", v, -1.0, 1.0)?;
    }
    prop_range("blur", c.effects.blur)?;
    let e = &c.effects;
    for (name, v) in [
        ("vignette", e.vignette),
        ("flash", e.flash),
        ("glitch", e.glitch),
        ("shake", e.shake),
        ("rgb_split", e.rgb_split),
        ("pixelate", e.pixelate),
        ("grain", e.grain),
        ("sharpen", e.sharpen),
        ("scanlines", e.scanlines),
        ("sepia", e.sepia),
        ("invert", e.invert),
        ("posterize", e.posterize),
        ("mirror", e.mirror),
    ] {
        prop_range(name, v)?;
    }
    if let Some(k) = &e.chroma_key {
        color("de green-screenkleur", &k.color, false)?;
        range("tolerance", k.tolerance, 0.0, 1.0)?;
        range("softness", k.softness, 0.0, 1.0)?;
    }
    prop_range("volume_db", c.audio.volume_db)?;
    prop_range("pan", c.audio.pan)?;
    range("de ruisonderdrukking", c.audio.processing.denoise, 0.0, 1.0)?;
    for v in [c.effects.fade_in, c.effects.fade_out, c.audio.fade_in, c.audio.fade_out] {
        range("de fade", v, 0.0, 3600.0)?;
    }
    if let Some(tr) = &c.transition_in {
        range("de duur van de overgang", tr.duration, 0.0, c.duration)?;
        if s.frame(tr.duration) < 1 {
            return invalid("een overgang moet minstens één beeld lang zijn");
        }
    }
    for (name, keys) in &c.keyframes {
        for k in keys {
            range("de tijd van een keyframe", k.time, 0.0, 1e6)?;
            prop_range(name, k.value)?;
        }
        if keys.windows(2).any(|p| p[1].time <= p[0].time) {
            return invalid(format!("de keyframes van '{name}' moeten op volgorde staan"));
        }
    }
    Ok(())
}

fn prop_range(name: &str, v: f64) -> Result<(), EditError> {
    match PROPERTIES.iter().find(|p| p.0 == name) {
        Some((_, lo, hi)) => range(name, v, *lo, *hi),
        None => invalid(format!("'{name}' kan niet worden geanimeerd")),
    }
}
