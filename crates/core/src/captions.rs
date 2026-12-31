//! Mapping source analysis onto the timeline, caption grouping and SRT/VTT.

use crate::{command::Cue, command::TimeRange, eval::track_audible, model::*};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CaptionOptions {
    pub max_chars: usize,
    pub max_seconds: f64,
    /// A pause longer than this starts a new cue.
    pub max_gap: f64,
}

impl Default for CaptionOptions {
    fn default() -> Self {
        Self { max_chars: 42, max_seconds: 4.0, max_gap: 0.6 }
    }
}

/// The standard caption styles: clean, bold and karaoke, which highlights the spoken word. Gives
/// the text style, the height on the canvas and how the words are grouped.
pub fn preset(kind: &str, vertical: bool) -> Option<(TextStyle, f64, CaptionOptions)> {
    let pick = |tall: f64, wide: f64| if vertical { tall } else { wide };
    let mut style = TextStyle::default();
    let mut options = CaptionOptions::default();
    let y = match kind {
        "clean" => {
            style.size = pick(58.0, 46.0);
            style.outline_width = 3.0;
            options.max_chars = pick(32.0, 60.0) as usize;
            pick(0.2, 0.38)
        }
        "bold" | "karaoke" => {
            (style.font, style.weight, style.uppercase) = ("Montserrat".into(), 900, true);
            style.size = pick(88.0, 72.0);
            style.outline_width = 8.0;
            style.animation = TextAnimation::Pop;
            (options.max_chars, options.max_seconds) = (pick(18.0, 28.0) as usize, 2.0);
            if kind == "karaoke" {
                style.highlight_color = "#ffd23f".into();
            }
            pick(0.18, 0.34)
        }
        _ => return None,
    };
    Some((style, y, options))
}

/// Clips that are heard: media with sound on an audible track.
pub fn audible_clips<'a>(tl: &'a Timeline, media: &'a Catalog) -> impl Iterator<Item = &'a Clip> {
    tl.clips()
        .filter(move |(t, c)| {
            track_audible(tl, t)
                && !c.audio.muted
                && c.media_id().and_then(|m| media.get(&m)).is_some_and(|m| m.has_audio)
        })
        .map(|(_, c)| c)
}

/// Clips that carry the spoken story: sound on video tracks, or sound that belongs to a picture.
/// Music on its own audio track is left out, unless there is nothing else.
pub fn voice_clips<'a>(tl: &'a Timeline, media: &'a Catalog) -> Vec<&'a Clip> {
    let on_video: Vec<&str> =
        tl.clips().filter(|(t, _)| t.kind == TrackKind::Video).map(|(_, c)| c.id.as_str()).collect();
    let all: Vec<&Clip> = audible_clips(tl, media).collect();
    let voice: Vec<&Clip> =
        all.iter().copied().filter(|c| c.link.is_some() || on_video.contains(&c.id.as_str())).collect();
    if voice.is_empty() {
        all
    } else {
        voice
    }
}

/// Parts of a source range that are visible/audible in `clip`, in timeline seconds.
pub fn source_to_timeline(clip: &Clip, start: f64, end: f64) -> Option<TimeRange> {
    let (a, b) = clip.source_range()?;
    let (s, e) = (start.max(a), end.min(b));
    (e > s).then(|| TimeRange {
        start: clip.start + (s - a) / clip.speed(),
        end: clip.start + (e - a) / clip.speed(),
    })
}

/// Build caption cues from source transcripts, following the edit.
pub fn captions_from_transcripts(
    tl: &Timeline,
    media: &Catalog,
    transcripts: &HashMap<Uuid, Vec<Word>>,
    opts: &CaptionOptions,
) -> Vec<Cue> {
    let mut words: Vec<Word> = vec![];
    for clip in audible_clips(tl, media) {
        let Some(list) = clip.media_id().and_then(|m| transcripts.get(&m)) else { continue };
        let (a, b) = clip.source_range().unwrap_or_default();
        for w in list {
            // A word belongs to the clip that contains its middle, so cuts never duplicate it.
            let mid = (w.start + w.end) / 2.0;
            if mid < a || mid >= b {
                continue;
            }
            if let Some(r) = source_to_timeline(clip, w.start, w.end) {
                words.push(Word { text: w.text.trim().into(), start: r.start, end: r.end });
            }
        }
    }
    words.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut cues = group_words(&words, opts);
    // The extra reading time of the last caption must not make the video longer.
    let end = audible_clips(tl, media).map(Clip::end).fold(0.0, f64::max);
    cues.iter_mut().for_each(|c| c.end = c.end.min(end));
    cues
}

pub fn group_words(words: &[Word], opts: &CaptionOptions) -> Vec<Cue> {
    let mut cues: Vec<Cue> = vec![];
    let mut current: Vec<Word> = vec![];
    let flush = |current: &mut Vec<Word>, cues: &mut Vec<Cue>| {
        if let (Some(first), Some(last)) = (current.first(), current.last()) {
            let start = first.start;
            let end = last.end.max(start + 0.2);
            cues.push(Cue {
                start,
                end,
                text: current.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "),
                words: current
                    .iter()
                    .map(|w| Word { text: w.text.clone(), start: w.start - start, end: w.end - start })
                    .collect(),
            });
            current.clear();
        }
    };
    for w in words.iter().filter(|w| !w.text.is_empty()) {
        if let (Some(first), Some(last)) = (current.first(), current.last()) {
            let chars: usize = current.iter().map(|x| x.text.chars().count() + 1).sum();
            let sentence_end = last.text.ends_with(['.', '?', '!']);
            // The last word of a sentence may stick out a little rather than stand alone.
            let last_word = w.text.ends_with(['.', '?', '!']);
            let limit = if last_word { opts.max_chars * 13 / 10 } else { opts.max_chars };
            if chars + w.text.chars().count() > limit
                || w.end - first.start > opts.max_seconds
                || w.start - last.end > opts.max_gap
                || sentence_end
            {
                flush(&mut current, &mut cues);
            }
        }
        current.push(w.clone());
    }
    flush(&mut current, &mut cues);
    // Hold each cue until the next one when the gap is short, so captions do not flicker.
    for i in 0..cues.len() {
        let next = cues.get(i + 1).map_or(f64::MAX, |c| c.start);
        let c = &mut cues[i];
        c.end = if next - c.end < 0.3 { next } else { c.end + 0.15 };
        c.end = c.end.min(next).max(c.start + 0.05);
    }
    cues
}

/// Cues on visible subtitle tracks.
pub fn timeline_cues(tl: &Timeline) -> Vec<Cue> {
    let mut cues: Vec<Cue> = tl
        .clips()
        .filter(|(t, _)| t.kind == TrackKind::Subtitle && !t.hidden)
        .filter_map(|(_, c)| match &c.content {
            Content::Text { text, .. } => {
                Some(Cue { start: c.start, end: c.end(), text: text.clone(), words: vec![] })
            }
            _ => None,
        })
        .collect();
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    cues
}

fn stamp(t: f64, sep: char) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02}{sep}{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

pub fn to_srt(cues: &[Cue]) -> String {
    cues.iter()
        .enumerate()
        .map(|(i, c)| {
            format!("{}\n{} --> {}\n{}\n\n", i + 1, stamp(c.start, ','), stamp(c.end, ','), c.text.trim())
        })
        .collect()
}

pub fn to_vtt(cues: &[Cue]) -> String {
    let body: String = cues
        .iter()
        .map(|c| format!("{} --> {}\n{}\n\n", stamp(c.start, '.'), stamp(c.end, '.'), c.text.trim()))
        .collect();
    format!("WEBVTT\n\n{body}")
}

/// Parses SRT or WebVTT.
pub fn parse_subtitles(input: &str) -> Vec<Cue> {
    fn time(s: &str) -> Option<f64> {
        let s = s.split_whitespace().next()?.replace(',', ".");
        s.split(':').try_fold(0.0, |acc, p| p.parse::<f64>().ok().map(|v| acc * 60.0 + v))
    }
    let input = input.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    input
        .split("\n\n")
        .filter_map(|block| {
            let mut lines = block.lines().skip_while(|l| !l.contains("-->"));
            let (a, b) = lines.next()?.split_once("-->")?;
            let (start, end) = (time(a)?, time(b)?);
            let text = lines.collect::<Vec<_>>().join("\n").trim().to_string();
            (end > start && !text.is_empty()).then(|| Cue { start, end, text, words: vec![] })
        })
        .collect()
}
