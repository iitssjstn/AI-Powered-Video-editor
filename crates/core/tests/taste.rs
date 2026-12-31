//! Learning from what a user changes: the right conclusion, and no conclusion without a reason.

use cutline_core::{captions, command::*, effects::Preset, taste::*, *};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

const M: Uuid = Uuid::from_u128(1);

/// A recording of 200 seconds in which every ten seconds start with a sentence of seven seconds.
fn setup() -> (Timeline, Catalog) {
    let mut tl = Timeline::new(1920, 1080, 30, 1);
    tl.tracks[0].id = "v1".into();
    tl.tracks[1].id = "a1".into();
    let info =
        MediaInfo { kind: MediaKind::Video, duration: 200.0, width: 1920, height: 1080, has_audio: true };
    let media = HashMap::from([(M, info)]);
    let raw = apply_all(&tl, &[part(0.0, 0.0, 200.0)], &media).unwrap();
    (raw, media)
}
fn pause(_: Uuid, at: f64) -> Option<f64> {
    (at.rem_euclid(10.0) >= 7.0).then_some(3.0)
}
fn part(start: f64, from: f64, to: f64) -> Command {
    Command::AddMedia {
        track_id: "v1".into(),
        media_id: M,
        start: Some(start),
        source_in: from,
        source_out: Some(to),
        mode: PlaceMode::Overwrite,
        id: Some(format!("p{from}")),
        separate_audio: None,
    }
}
fn range(start: f64, end: f64) -> TimeRange {
    TimeRange { start, end }
}
fn delete(ranges: Vec<TimeRange>) -> Command {
    Command::DeleteRanges { ranges, ripple: true, track_ids: None }
}
fn effect(effect: Preset, start: f64, end: f64) -> Command {
    Command::ApplyEffect { effect, strength: Some(0.6), clip_ids: None, start: Some(start), end: Some(end) }
}
fn change(ids: Vec<String>, patch: Value) -> Command {
    Command::UpdateClips { clip_ids: ids, patch: patch.as_object().cloned().unwrap() }
}
fn captioned(kind: &str, vertical: bool, end: f64) -> Command {
    let (style, y, _) = captions::preset(kind, vertical).unwrap();
    let cues = (0..end as usize / 2).map(|i| Cue {
        start: i as f64 * 2.0,
        end: i as f64 * 2.0 + 1.8,
        text: "Hallo".into(),
        words: vec![],
    });
    Command::AddCaptions {
        track_id: None,
        cues: cues.collect(),
        style: Some(style),
        y: Some(y),
        replace: true,
    }
}
/// The recording without its pauses: twenty clips with 0.25 and 0.15 seconds of quiet.
fn without_pauses(raw: &Timeline, m: &Catalog) -> Timeline {
    let ranges = (0..19).map(|i| range(i as f64 * 10.0 + 7.25, i as f64 * 10.0 + 9.85)).collect();
    apply_all(raw, &[delete(ranges)], m).unwrap()
}
fn pictures(tl: &Timeline) -> Vec<&Clip> {
    tl.tracks[0].clips.iter().collect()
}

fn learn(m: &Catalog, taste: &Taste, versions: &[(By, &Timeline)]) -> Lesson {
    let steps: Vec<Step> =
        versions.windows(2).map(|w| Step { by: w[1].0, before: w[0].1, after: w[1].1 }).collect();
    compare(&Video { steps: &steps, media: m, taste, pause: &pause }).unwrap()
}
fn found<'a>(l: &'a Lesson, habit: &str) -> Option<(&'a Value, Proof)> {
    l.signals.iter().find(|s| s.habit == habit).map(|s| (&s.value, s.proof))
}
fn corrected(l: &Lesson) -> Vec<(&str, &Value)> {
    l.signals.iter().filter(|s| s.proof == Proof::Corrected).map(|s| (s.habit.as_str(), &s.value)).collect()
}

#[test]
fn work_that_is_left_alone_teaches_nothing_new() {
    let (raw, m) = setup();
    let cut = without_pauses(&raw, &m);
    let ids = pictures(&cut).iter().skip(1).step_by(2).map(|c| c.id.clone()).collect();
    let done = apply_all(
        &cut,
        &[
            change(ids, json!({"transform": {"scale": 1.12}})),
            effect(Preset::Glitch, 20.0, 20.5),
            effect(Preset::Shake, 40.0, 40.6),
            effect(Preset::PunchIn, 60.0, 61.5),
            effect(Preset::Flash, 80.0, 80.4),
            Command::ApplyEffect {
                effect: Preset::Film,
                strength: None,
                clip_ids: None,
                start: None,
                end: None,
            },
            captioned("clean", false, 140.0),
        ],
        &m,
    )
    .unwrap();
    let versions = [(By::Ai, &raw), (By::Ai, &cut), (By::Ai, &done)];
    let l = learn(&m, &Taste::default(), &versions);
    assert_eq!((l.kept, corrected(&l), &l.changes), (Some(1.0), vec![], &vec![]));
    assert!(l.removed.is_empty() && l.added.is_empty());

    // Moving clips around and splitting them without removing anything is not a correction either.
    let clips = pictures(&done);
    let last = Command::MoveClip {
        clip_id: clips[19].id.clone(),
        track_id: None,
        start: 0.0,
        mode: PlaceMode::Insert,
    };
    let moved = apply_all(&done, &[last, Command::Split { time: 33.3, clip_ids: None }], &m).unwrap();
    let l = learn(&m, &Taste::default(), &[versions[0], versions[1], versions[2], (By::User, &moved)]);
    assert_eq!((l.kept, corrected(&l)), (Some(1.0), vec![]), "{:?}", l.changes);
}

#[test]
fn cuts_that_came_too_early_teach_more_room() {
    let (raw, m) = setup();
    let cut = without_pauses(&raw, &m);
    // Eight of the nineteen cuts are placed a bit later.
    let trims: Vec<Command> = pictures(&cut)
        .iter()
        .skip(2)
        .take(8)
        .rev()
        .map(|c| Command::TrimClip {
            clip_id: c.id.clone(),
            start: None,
            end: Some(c.end() + 0.2),
            ripple: true,
        })
        .collect();
    let better = apply_all(&cut, &trims, &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &cut), (By::User, &better)]);
    let (value, proof) = found(&l, "after").unwrap();
    assert_eq!((value, proof), (&json!(0.45), Proof::Corrected));
    assert_eq!(found(&l, "before").unwrap(), (&json!(0.15), Proof::Seen));
    assert_eq!(l.changes, ["8 van de 19 knippen later gezet (ongeveer 0,2 s)"]);
    assert_eq!(corrected(&l).len(), 1, "{:?}", l.signals);
    assert!(l.kept.unwrap() > 0.8 && l.kept.unwrap() < 1.0);

    // The other way round, measured from what the tools already did.
    let taste = Taste { after: 0.5, ..Default::default() };
    let trims: Vec<Command> = pictures(&cut)[..19]
        .iter()
        .rev()
        .map(|c| Command::TrimClip {
            clip_id: c.id.clone(),
            start: None,
            end: Some(c.end() - 0.1),
            ripple: true,
        })
        .collect();
    let tighter = apply_all(&cut, &trims, &m).unwrap();
    let l = learn(&m, &taste, &[(By::Ai, &raw), (By::Ai, &cut), (By::User, &tighter)]);
    assert_eq!(found(&l, "after").unwrap(), (&json!(0.4), Proof::Corrected));

    // Taking the last word off is about the word, not about the room after it.
    let trims: Vec<Command> = pictures(&cut)[..19]
        .iter()
        .rev()
        .map(|c| Command::TrimClip {
            clip_id: c.id.clone(),
            start: None,
            end: Some(c.end() - 0.7),
            ripple: true,
        })
        .collect();
    let shorter = apply_all(&cut, &trims, &m).unwrap();
    let l = learn(&m, &taste, &[(By::Ai, &raw), (By::Ai, &cut), (By::User, &shorter)]);
    assert_eq!(found(&l, "after").unwrap(), (&json!(0.5), Proof::Seen), "{:?}", l.changes);
}

#[test]
fn restored_pauses_teach_to_leave_them() {
    let (raw, m) = setup();
    let cut = without_pauses(&raw, &m);
    // Extending a clip over the pause heals the cut.
    let heal: Vec<Command> = pictures(&cut)[3..7]
        .iter()
        .rev()
        .map(|c| Command::TrimClip {
            clip_id: c.id.clone(),
            start: None,
            end: Some(c.end() + 2.6),
            ripple: true,
        })
        .collect();
    let calmer = apply_all(&cut, &heal, &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &cut), (By::User, &calmer)]);
    assert_eq!(found(&l, "pause").unwrap(), (&json!(3.05), Proof::Corrected), "{:?}", l.signals);
    assert_eq!(l.changes, ["4 van de 19 pauzes teruggezet"]);
    assert!(
        found(&l, "after").is_none_or(|a| a.1 == Proof::Seen),
        "a restored pause is not a cut that moved"
    );

    // Taking out pauses that were left means the limit may be lower.
    let short = |_: Uuid, at: f64| (at.rem_euclid(10.0) >= 9.4).then_some(0.6);
    let own = (0..6).map(|i| range(i as f64 * 10.0 + 9.45, i as f64 * 10.0 + 9.95)).collect();
    let tighter = apply_all(&raw, &[delete(own)], &m).unwrap();
    let steps = [
        Step { by: By::Ai, before: &raw, after: &raw },
        Step { by: By::User, before: &raw, after: &tighter },
    ];
    let l = compare(&Video { steps: &steps, media: &m, taste: &Taste::default(), pause: &short }).unwrap();
    assert_eq!(found(&l, "pause").unwrap(), (&json!(0.6), Proof::Corrected));
}

#[test]
fn only_the_effects_that_were_taken_off_are_avoided() {
    let (raw, m) = setup();
    let at = |p, i: usize| effect(p, i as f64 * 12.0 + 3.0, i as f64 * 12.0 + 3.6);
    let mut list: Vec<Command> = (0..5).map(|i| at(Preset::Glitch, i)).collect();
    list.extend((5..10).map(|i| at(Preset::Shake, i)));
    list.extend((10..14).map(|i| at(Preset::PunchIn, i)));
    let made = apply_all(&raw, &list, &m).unwrap();
    let id = pictures(&made)[0].id.clone();
    let off = |property: &str| Command::SetKeyframes {
        clip_id: id.clone(),
        property: property.into(),
        keyframes: vec![],
    };
    let calmer = apply_all(&made, &[off("glitch"), off("rgb_split")], &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &made), (By::User, &calmer)]);
    assert_eq!(corrected(&l), [("effect:glitch", &json!("avoid"))]);
    assert_eq!(found(&l, "effect:shake").unwrap().0, "fine");
    assert_eq!(l.changes, ["Alle glitch-effecten weggehaald"]);

    // Undoing everything says more than something about each of them.
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &made), (By::User, &raw)]);
    assert_eq!(corrected(&l), [("effects", &json!("none"))]);
    assert_eq!(l.kept, Some(0.0), "effects were all it made, and none are left");

    // A look over the whole video is one choice, also when it is cut into many clips.
    let film = |s| Command::ApplyEffect {
        effect: Preset::Film,
        strength: s,
        clip_ids: None,
        start: None,
        end: None,
    };
    let cut = without_pauses(&raw, &m);
    let own = apply_all(&cut, &[film(Some(0.5))], &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &cut), (By::User, &own)]);
    assert_eq!(corrected(&l), [("effect:film", &json!("like"))]);
    assert_eq!((l.changes.as_slice(), l.kept), (&["Zelf film-look toegevoegd".to_string()][..], Some(1.0)));
}

#[test]
fn transitions_and_zoom_are_judged_apart() {
    let (raw, m) = setup();
    let cut = without_pauses(&raw, &m);
    let ids: Vec<String> = pictures(&cut).iter().map(|c| c.id.clone()).collect();
    let set = |i: usize, kind: Option<TransitionKind>| Command::SetTransition {
        clip_id: ids[i].clone(),
        transition: kind.map(|kind| Transition { kind, duration: 0.3 }),
    };
    let zoomed: Vec<String> = ids.iter().skip(1).step_by(2).cloned().collect();
    let mut list: Vec<Command> = (1..5).map(|i| set(i, Some(TransitionKind::Whip))).collect();
    list.extend((5..9).map(|i| set(i, Some(TransitionKind::Flash))));
    list.push(change(zoomed.clone(), json!({"transform": {"scale": 1.12}})));
    let made = apply_all(&cut, &list, &m).unwrap();
    let mine = apply_all(
        &made,
        &[
            set(1, None),
            set(2, None),
            set(3, None),
            set(4, Some(TransitionKind::Crossfade)),
            change(zoomed[..6].to_vec(), json!({"transform": {"scale": 1.25}})),
        ],
        &m,
    )
    .unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &made), (By::User, &mine)]);
    assert_eq!(corrected(&l), [("transition:whip", &json!("avoid")), ("zoom_strength", &json!(0.25))]);
    let plain =
        apply_all(&made, &[change(zoomed.clone(), json!({"transform": {"scale": 1.0}}))], &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &made), (By::User, &plain)]);
    assert_eq!(corrected(&l), [("zoom", &json!("none"))]);
    assert_eq!(l.changes, ["Zoom weggehaald bij 10 van de 10 clips"]);
}

#[test]
fn captions_are_remembered_the_way_the_user_made_them() {
    let (raw, m) = setup();
    let made = apply_all(&raw, &[captioned("karaoke", false, 190.0)], &m).unwrap();
    let ids: Vec<String> = made.tracks[2].clips.iter().map(|c| c.id.clone()).collect();
    let patch = json!({"style": {"font": "Anton", "highlight_color": "#00ff66", "size": 108.0}, "transform": {"y": -0.3}});
    let mine = apply_all(&made, &[change(ids, patch)], &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &made), (By::User, &mine)]);
    let (look, proof) = found(&l, "look@wide").unwrap();
    assert_eq!(proof, Proof::Corrected);
    assert_eq!(found(&l, "captions@wide").unwrap(), (&json!("karaoke"), Proof::Seen));
    let words = phrase("look@wide", look, false).unwrap();
    assert_eq!(words, "Ondertitels in eigen opmaak: Anton, actief woord groen, groter, bovenaan.");

    // The next captions look exactly like that, and in a vertical video at a sensible place.
    let taste = Taste::new(BTreeMap::from([("look@wide".to_string(), look.clone())]));
    let (style, y, _) = taste.captions("karaoke", Shape::Wide).unwrap();
    let Content::Text { style: want, .. } = &mine.tracks[2].clips[0].content else { panic!() };
    assert_eq!((&style, y), (want, -0.3));
    let (tall, y, _) = taste.captions("karaoke", Shape::Tall).unwrap();
    assert_eq!((tall.font.as_str(), tall.size, y), ("Anton", 88.0, 0.18));

    let (calm, ..) = taste.captions("clean", Shape::Wide).unwrap();
    assert_eq!((calm.font.as_str(), calm.highlight_color.as_str()), ("Anton", ""), "calm captions stay calm");

    // Left like that with the rule in force: still the same layout.
    let again = apply_all(
        &raw,
        &[Command::AddCaptions {
            track_id: None,
            cues: vec![Cue { start: 1.0, end: 2.0, text: "Hoi".into(), words: vec![] }],
            style: Some(style),
            y: Some(-0.3),
            replace: true,
        }],
        &m,
    )
    .unwrap();
    let l = learn(&m, &taste, &[(By::Ai, &raw), (By::Ai, &again)]);
    assert_eq!(found(&l, "look@wide").unwrap(), (look, Proof::Confirmed));

    // Removed, and asked for afterwards.
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &made), (By::User, &raw)]);
    assert_eq!(corrected(&l), [("captions@wide", &json!("none"))]);
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &raw), (By::Asked, &made)]);
    assert_eq!(corrected(&l), [("captions@wide", &json!("karaoke"))]);
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &made)]);
    assert_eq!(corrected(&l), [], "the AI did it and the user left it");
}

#[test]
fn opening_ending_length_and_content() {
    let (raw, m) = setup();
    let cut = apply_all(&raw, &[delete(vec![range(50.0, 100.0), range(150.0, 200.0)])], &m).unwrap();
    // The user drops the first 12 seconds and a sentence halfway, and lets it run on at the end.
    let mut mine = apply_all(&cut, &[delete(vec![range(0.0, 12.0), range(60.0, 67.0)])], &m).unwrap();
    let last = pictures(&mine).last().unwrap().id.clone();
    let end = mine.duration();
    mine = apply_all(
        &mine,
        &[Command::TrimClip { clip_id: last, start: None, end: Some(end + 6.0), ripple: true }],
        &m,
    )
    .unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &cut), (By::User, &mine)]);
    assert_eq!(found(&l, "opening").unwrap(), (&json!("shorter"), Proof::Corrected));
    assert_eq!(found(&l, "ending").unwrap(), (&json!("longer"), Proof::Corrected));
    assert_eq!(found(&l, "length").unwrap(), (&json!(0.87), Proof::Corrected));
    let at = |p: &[Part]| p.iter().map(|p| (p.from.round(), p.to.round())).collect::<Vec<_>>();
    assert_eq!((at(&l.removed), at(&l.added)), (vec![(0.0, 12.0), (110.0, 117.0)], vec![(150.0, 156.0)]));
    assert_eq!(
        l.changes,
        ["19 s weggehaald", "6 s toegevoegd", "Begin 12 s ingekort", "Einde 6 s langer gemaakt"]
    );
    let sound = json!({"audio": {"processing": {"denoise": 0.5, "voice_enhance": true, "normalize": true}}});
    let voices = cut.tracks[1].clips.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
    let clear = apply_all(&cut, &[change(voices, sound)], &m).unwrap();
    let tall = Command::SetSettings {
        width: Some(1080),
        height: Some(1920),
        fps_num: None,
        fps_den: None,
        background: None,
        master_volume_db: None,
    };
    let tall = apply_all(&clear, &[tall], &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &cut), (By::User, &tall)]);
    assert_eq!(corrected(&l), [("voice", &json!("on")), ("format", &json!("1080x1920"))]);
    assert_eq!(l.shape, Shape::Tall);
}

/// Working on after asking for something small is not criticism.
#[test]
fn the_users_own_work_is_not_a_correction() {
    let (raw, m) = setup();
    let own = apply_all(
        &raw,
        &[delete((0..6).map(|i| range(i as f64 * 20.0 + 7.1, i as f64 * 20.0 + 9.9)).collect())],
        &m,
    )
    .unwrap();
    let titled = apply_all(&own, &[captioned("clean", false, 150.0)], &m).unwrap();
    let mut list: Vec<Command> = pictures(&titled)[1..5]
        .iter()
        .rev()
        .map(|c| Command::TrimClip {
            clip_id: c.id.clone(),
            start: None,
            end: Some(c.end() + 0.3),
            ripple: true,
        })
        .collect();
    list.push(delete(vec![range(0.0, 15.0), range(100.0, 120.0)]));
    let done = apply_all(&titled, &list, &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &own), (By::Ai, &titled), (By::User, &done)]);
    assert_eq!(corrected(&l), [], "{:?}", l.changes);
    assert!(
        ["opening", "ending", "length", "after"].iter().all(|h| found(&l, h).is_none()),
        "{:?}",
        l.signals
    );
    assert_eq!((l.kept, l.changes.len()), (Some(1.0), 0));

    // Asking for something else afterwards is.
    let made =
        apply_all(&raw, &[delete(vec![range(30.0, 60.0)]), captioned("clean", false, 150.0)], &m).unwrap();
    let ids: Vec<String> = made.tracks[2].clips.iter().map(|c| c.id.clone()).collect();
    let yellow = apply_all(&made, &[change(ids, json!({"style": {"color": "#ffdd00"}}))], &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &made), (By::Asked, &yellow)]);
    assert_eq!(
        corrected(&l),
        [("look@wide", &json!({"style": {"color": "#ffdd00"}, "size": null, "y": null}))]
    );
}

/// Effects and transitions sit on cuts, and move along when those are adjusted.
#[test]
fn what_moves_along_with_a_cut_is_not_new() {
    let (raw, m) = setup();
    let cut = without_pauses(&raw, &m);
    let ends: Vec<f64> = pictures(&cut).iter().map(|c| c.end()).collect();
    let ids: Vec<String> = pictures(&cut).iter().map(|c| c.id.clone()).collect();
    let mut list: Vec<Command> = vec![];
    for i in 0..15 {
        // From just before to just after a cut, with only a hair in the first clip.
        list.push(effect(Preset::Glitch, ends[i] - [0.034, 0.1, 0.35][i % 3], ends[i] + 0.4));
        list.push(Command::SetTransition {
            clip_id: ids[i + 1].clone(),
            transition: Some(Transition { kind: TransitionKind::Whip, duration: 0.3 }),
        });
    }
    list.push(change(ids[3..8].to_vec(), json!({"transform": {"scale": 1.12}})));
    let made = apply_all(&cut, &list, &m).unwrap();
    for (start, end) in [(0.0, 0.2), (0.0, 0.7), (-0.1, 0.0), (0.6, 0.0), (0.3, -0.3)] {
        let trims: Vec<Command> = pictures(&made)[1..14]
            .iter()
            .rev()
            .map(|c| Command::TrimClip {
                clip_id: c.id.clone(),
                start: (start != 0.0).then_some(c.start + start),
                end: (end != 0.0).then_some(c.end() + end),
                ripple: true,
            })
            .collect();
        let mine = apply_all(&made, &trims, &m).unwrap();
        let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &made), (By::User, &mine)]);
        let about = |s: &&Signal| ["effect", "transition", "zoom"].iter().any(|h| s.habit.starts_with(h));
        let wrong: Vec<&Signal> = l.signals.iter().filter(about).filter(|s| s.proof != Proof::Seen).collect();
        assert!(
            wrong.is_empty() && !l.changes.iter().any(|c| c.contains("effect") || c.contains("overgang")),
            "{start} {end}: {wrong:?} {:?}",
            l.changes
        );
    }
}

/// The same moment of a recording can be in a video more than once.
#[test]
fn repeated_material_is_not_mixed_up() {
    let (raw, m) = setup();
    let empty = apply_all(&raw, &[delete(vec![range(0.0, 200.0)])], &m).unwrap();
    // Thirty times three seconds, all from the same nineteen seconds.
    let from = |i: usize| (i as f64 * 3.7) % 16.0;
    let list: Vec<Command> = (0..30)
        .map(|i| match part(i as f64 * 3.0, from(i), from(i) + 3.0) {
            Command::AddMedia { track_id, media_id, start, source_in, source_out, mode, .. } => {
                Command::AddMedia {
                    track_id,
                    media_id,
                    start,
                    source_in,
                    source_out,
                    mode,
                    id: Some(format!("c{i}")),
                    separate_audio: None,
                }
            }
            _ => unreachable!(),
        })
        .collect();
    let cut = apply_all(&empty, &list, &m).unwrap();
    let mut extra: Vec<Command> = (0..30)
        .step_by(3)
        .map(|i| {
            effect(
                if i % 2 == 0 { Preset::Glitch } else { Preset::Shake },
                i as f64 * 3.0 + 1.0,
                i as f64 * 3.0 + 1.6,
            )
        })
        .collect();
    extra.extend((1..30).step_by(4).map(|i| Command::SetTransition {
        clip_id: format!("c{i}"),
        transition: Some(Transition { kind: TransitionKind::Whip, duration: 0.3 }),
    }));
    extra.push(change(
        (0..30).step_by(5).map(|i| format!("c{i}")).collect(),
        json!({"transform": {"scale": 1.12}}),
    ));
    let made = apply_all(&cut, &extra, &m).unwrap();
    let trims: Vec<Command> = (0..29)
        .rev()
        .step_by(4)
        .map(|i| Command::TrimClip {
            clip_id: format!("c{i}"),
            start: None,
            end: Some((i + 1) as f64 * 3.0 + 0.2),
            ripple: true,
        })
        .collect();
    let n = trims.len();
    let mine = apply_all(&made, &trims, &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &empty), (By::Ai, &made), (By::User, &mine)]);
    assert_eq!(l.changes, [format!("{n} van de 29 knippen later gezet (ongeveer 0,2 s)")]);

    // Taking out one of the repetitions says nothing about the effect that happened to be on it.
    let gone = Command::RemoveClips { clip_ids: vec!["c6".into(), "c12".into(), "c18".into()], ripple: true };
    let mine = apply_all(&made, &[gone], &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &empty), (By::Ai, &made), (By::User, &mine)]);
    assert_eq!((corrected(&l), &l.changes), (vec![], &vec![]));
}

/// In a short video every effect may appear only once.
#[test]
fn small_things_count_when_they_keep_happening() {
    let (raw, m) = setup();
    let zoomed = change(vec!["p0".into()], json!({"transform": {"scale": 1.12}}));
    let made =
        apply_all(&raw, &[zoomed, effect(Preset::Shake, 3.0, 3.6), effect(Preset::PunchIn, 20.0, 21.0)], &m)
            .unwrap();
    let still = Command::SetKeyframes { clip_id: "p0".into(), property: "shake".into(), keyframes: vec![] };
    let calmer = apply_all(&made, &[still], &m).unwrap();
    let l = learn(&m, &Taste::default(), &[(By::Ai, &raw), (By::Ai, &made), (By::User, &calmer)]);
    assert_eq!(corrected(&l), [("effect:shake", &json!("avoid"))]);
    assert!(
        l.changes.iter().all(|c| !c.contains("Zoom")),
        "a punch-in does not hide the zoom: {:?}",
        l.changes
    );
    let video = || Past { shape: l.shape, signals: l.signals.clone() };
    let sure = |list: &[Past]| derive(list).into_iter().find(|f| f.habit == "effect:shake").map(|f| f.sure);
    assert_eq!((sure(&[video()]), sure(&[video(), video()])), (Some(false), Some(true)));
}

fn past(shape: Shape, list: &[(&str, Value, Proof)]) -> Past {
    let signals =
        list.iter().map(|(h, v, p)| Signal { habit: h.to_string(), value: v.clone(), proof: *p }).collect();
    Past { shape, signals }
}
/// Newest first, as (habit, value, sure).
fn rules(list: &[Past]) -> Vec<(String, Value, bool)> {
    derive(list).into_iter().map(|f| (f.habit, f.value, f.sure)).collect()
}

#[test]
fn a_rule_needs_more_than_one_video() {
    use Proof::*;
    let wide = |h: &str, v: Value, p| past(Shape::Wide, &[(h, v, p)]);
    let avoid = || wide("effect:glitch", json!("avoid"), Corrected);
    let rule = |sure| vec![("effect:glitch".to_string(), json!("avoid"), sure)];
    assert_eq!(rules(&[avoid()]), rule(false));
    assert_eq!(rules(&[avoid(), avoid()]), rule(true));
    assert_eq!(rules(&[wide("effect:glitch", json!("avoid"), Told)]), rule(true), "saying it once is enough");
    let fine = || wide("effect:glitch", json!("fine"), Seen);
    assert_eq!(rules(&[fine(), fine(), avoid()]), [], "an exception is not a habit");
    // Taste may change: the newest videos count the most.
    let like = || wide("effect:glitch", json!("like"), Corrected);
    let changed = rules(&[like(), like(), like(), avoid(), avoid()]);
    assert_eq!(changed, [("effect:glitch".to_string(), json!("like"), true)]);
    // What keeps coming back counts, but not that something never happens.
    let film = |v: &str| wide("captions@wide", json!(v), Seen);
    assert_eq!(rules(&[film("clean"), film("clean"), film("clean")]).len(), 1);
    assert_eq!(rules(&[film("none"), film("none"), film("none")]), []);
    // A layout someone made is taken over at once, and the newest one counts.
    let look = |c: &str| wide("look@wide", json!({"style": {"color": c}}), Corrected);
    assert_eq!(
        rules(&[look("#ff0000"), look("#00ff00")])[0],
        ("look@wide".into(), json!({"style": {"color": "#ff0000"}}), true)
    );
}

#[test]
fn numbers_settle_on_what_the_user_wants() {
    use Proof::*;
    // Someone who wants 0.6 seconds and corrects what is off, halfway each time.
    let mut history: Vec<Past> = vec![];
    let mut now = AFTER;
    let mut seen = vec![];
    for _ in 0..12 {
        let off = 0.6 - now;
        let ruled = now != AFTER;
        let signal = match off.abs() > 0.07 {
            true => ("after", json!(now + off * 0.7), Corrected),
            false => ("after", json!(now), if ruled { Confirmed } else { Seen }),
        };
        history.insert(0, past(Shape::Wide, &[signal]));
        let found = derive(&history);
        now = found.iter().find(|f| f.sure).and_then(|f| f.value.as_f64()).unwrap_or(AFTER);
        seen.push(now);
    }
    assert_eq!(seen[0], AFTER, "not after one video: {seen:?}");
    assert!(seen[2..].iter().all(|v| (v - 0.6).abs() <= 0.15), "{seen:?}");
    assert!(
        seen[6..].iter().all(|v| (v - 0.6).abs() <= 0.07),
        "a rule that works is not forgotten: {seen:?}"
    );
}

#[test]
fn vertical_videos_have_their_own_captions() {
    use Proof::*;
    let tall = || past(Shape::Tall, &[("captions@tall", json!("karaoke"), Corrected)]);
    let wide = || past(Shape::Wide, &[("captions@wide", json!("none"), Corrected)]);
    let found = derive(&[tall(), wide(), tall(), wide()]);
    let words: Vec<_> = found.iter().map(|f| phrase(&f.habit, &f.value, true).unwrap()).collect();
    assert_eq!(
        words,
        [
            "Verticale video's: ondertiteling erbij, in karaokestijl.",
            "Horizontale video's: geen ondertiteling, tenzij erom is gevraagd."
        ]
    );
    assert!(found.iter().all(|f| f.sure));
}

#[test]
fn rules_change_what_the_tools_do() {
    let rules = [
        ("after", json!(0.4)),
        ("pause", json!(1.2)),
        ("zoom_strength", json!(0.2)),
        ("effects", json!("fewer")),
        ("effect:glitch", json!("avoid")),
        ("effect:pan", json!("avoid")),
        ("effect:shake", json!("like")),
        ("transition:wipe", json!("avoid")),
    ];
    let t = Taste::new(rules.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    assert_eq!((t.after, t.before, t.pause, t.zoom, t.spacing), (0.4, BEFORE, 1.2, 0.2, 2.0));
    assert_eq!(t.avoid, [Preset::Glitch, Preset::PanLeft, Preset::PanRight]);
    assert_eq!(t.avoid_transitions, [TransitionKind::WipeLeft, TransitionKind::WipeRight]);
    assert_eq!(serde_json::from_value::<Taste>(json!(t)).unwrap(), t);
    assert_eq!(Taste::new(BTreeMap::new()), Taste::default());
    // Every rule can be read.
    for (habit, value) in &t.rules {
        assert!(phrase(habit, value, false).unwrap().ends_with('.'), "{habit}");
    }
    assert_eq!(
        phrase("after", &json!(0.4), false).unwrap(),
        "Laat na een zin 0,4 seconde ruimte voor de knip."
    );
}

/// Whatever someone does to a video, the outcome is sensible.
#[test]
fn any_edit_can_be_learned_from() {
    let (raw, m) = setup();
    let mut seed = 7u64;
    let mut dice = move |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let cut = without_pauses(&raw, &m);
    for round in 0..60 {
        let mut versions = vec![(By::Ai, raw.clone()), (By::Ai, cut.clone())];
        for _ in 0..5 {
            let now = &versions.last().unwrap().1;
            let clips = pictures(now);
            if clips.is_empty() {
                break;
            }
            let c = clips[dice(clips.len())];
            let at = c.start + c.duration * 0.4;
            let command = match dice(9) {
                0 => Command::RemoveClips { clip_ids: vec![c.id.clone()], ripple: true },
                1 => Command::TrimClip { clip_id: c.id.clone(), start: None, end: Some(at), ripple: true },
                2 => Command::Split { time: at, clip_ids: None },
                3 => effect([Preset::Glitch, Preset::PunchIn, Preset::Film][dice(3)], at, at + 0.7),
                4 => captioned(["clean", "karaoke"][dice(2)], false, now.duration()),
                5 => delete(vec![range(at, at + dice(30) as f64 + 0.5)]),
                6 => Command::SetSpeed { clip_id: c.id.clone(), speed: 1.5, ripple: true },
                7 => change(vec![c.id.clone()], json!({"transform": {"scale": 1.2}})),
                _ => Command::MoveClip {
                    clip_id: c.id.clone(),
                    track_id: None,
                    start: 0.0,
                    mode: PlaceMode::Insert,
                },
            };
            if let Ok(next) = apply_all(now, &[command], &m) {
                versions.push(([By::Ai, By::Asked, By::User, By::User][dice(4)], next));
            }
        }
        let list: Vec<(By, &Timeline)> = versions.iter().map(|(b, t)| (*b, t)).collect();
        let l = learn(&m, &Taste::default(), &list);
        assert!(l.kept.is_none_or(|k| (0.0..=1.0).contains(&k)), "{round}: {l:?}");
        for f in derive(&[Past { shape: l.shape, signals: l.signals.clone() }]) {
            assert!(phrase(&f.habit, &f.value, true).is_some());
        }
    }
}
