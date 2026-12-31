use cutline_core::{captions::*, command::*, eval::*, *};
use std::collections::HashMap;
use uuid::Uuid;

const M: Uuid = Uuid::from_u128(1);
const SILENT: Uuid = Uuid::from_u128(2);

fn setup() -> (Timeline, Catalog) {
    let mut tl = Timeline::new(1920, 1080, 30, 1);
    tl.tracks[0].id = "v1".into();
    tl.tracks[1].id = "a1".into();
    let info =
        MediaInfo { kind: MediaKind::Video, duration: 60.0, width: 1920, height: 1080, has_audio: true };
    let media = HashMap::from([(M, info.clone()), (SILENT, MediaInfo { has_audio: false, ..info })]);
    (tl, media)
}

fn add(id: &str, start: f64, from: f64, to: f64) -> Command {
    Command::AddMedia {
        track_id: "v1".into(),
        media_id: M,
        start: Some(start),
        source_in: from,
        source_out: Some(to),
        mode: PlaceMode::Overwrite,
        id: Some(id.into()),
        separate_audio: Some(false),
    }
}

fn spans(tl: &Timeline, track: usize) -> Vec<(f64, f64, f64)> {
    let r = |v: f64| (v * 1000.0).round() / 1000.0;
    tl.tracks[track]
        .clips
        .iter()
        .map(|c| (r(c.start), r(c.end()), r(c.source_range().map_or(0.0, |s| s.0))))
        .collect()
}

#[test]
fn overwrite_splits_what_is_underneath() {
    let (tl, m) = setup();
    let tl = apply_all(&tl, &[add("a", 0.0, 0.0, 10.0), add("b", 4.0, 20.0, 22.0)], &m).unwrap();
    assert_eq!(spans(&tl, 0), [(0.0, 4.0, 0.0), (4.0, 6.0, 20.0), (6.0, 10.0, 6.0)]);
}

#[test]
fn insert_pushes_later_material() {
    let (tl, m) = setup();
    let ins = Command::AddMedia {
        track_id: "v1".into(),
        media_id: M,
        start: Some(4.0),
        source_in: 20.0,
        source_out: Some(22.0),
        mode: PlaceMode::Insert,
        id: None,
        separate_audio: Some(false),
    };
    let tl = apply_all(&tl, &[add("a", 0.0, 0.0, 10.0), ins], &m).unwrap();
    assert_eq!(spans(&tl, 0), [(0.0, 4.0, 0.0), (4.0, 6.0, 20.0), (6.0, 12.0, 4.0)]);
}

#[test]
fn trim_split_merge_round_trip() {
    let (tl, m) = setup();
    let base = apply_all(&tl, &[add("a", 0.0, 5.0, 15.0)], &m).unwrap();
    let cut = apply_all(&base, &[Command::Split { time: 3.0, clip_ids: None }], &m).unwrap();
    assert_eq!(spans(&cut, 0), [(0.0, 3.0, 5.0), (3.0, 10.0, 8.0)]);
    let ids = cut.tracks[0].clips.iter().map(|c| c.id.clone()).collect();
    let merged = apply_all(&cut, &[Command::MergeClips { clip_ids: ids }], &m).unwrap();
    assert_eq!(merged, base);
    let trimmed = apply_all(
        &cut,
        &[Command::TrimClip { clip_id: "a".into(), start: Some(1.0), end: None, ripple: true }],
        &m,
    )
    .unwrap();
    assert_eq!(spans(&trimmed, 0), [(0.0, 2.0, 6.0), (2.0, 9.0, 8.0)]);
}

#[test]
fn delete_ranges_ripples_all_tracks_in_sync() {
    let (tl, m) = setup();
    let tl = apply_all(
        &tl,
        &[
            add("a", 0.0, 0.0, 10.0),
            Command::DetachAudio { clip_id: "a".into(), track_id: None },
            Command::DeleteRanges {
                ranges: vec![TimeRange { start: 2.0, end: 3.0 }, TimeRange { start: 5.0, end: 7.0 }],
                ripple: true,
                track_ids: None,
            },
        ],
        &m,
    )
    .unwrap();
    let want = [(0.0, 2.0, 0.0), (2.0, 4.0, 3.0), (4.0, 7.0, 7.0)];
    assert_eq!(spans(&tl, 0), want);
    assert_eq!(spans(&tl, 1), want);
}

#[test]
fn speed_keeps_source_range() {
    let (tl, m) = setup();
    let tl = apply_all(
        &tl,
        &[
            add("a", 0.0, 0.0, 10.0),
            add("b", 10.0, 10.0, 12.0),
            Command::SetSpeed { clip_id: "a".into(), speed: 2.0, ripple: true },
        ],
        &m,
    )
    .unwrap();
    assert_eq!(spans(&tl, 0), [(0.0, 5.0, 0.0), (5.0, 7.0, 10.0)]);
    assert_eq!(tl.tracks[0].clips[0].source_range(), Some((0.0, 10.0)));
}

#[test]
fn invalid_batches_change_nothing_and_explain_why() {
    let (tl, m) = setup();
    let cases: Vec<(Command, &str)> = vec![
        (add("a", 0.0, 0.0, 90.0), "60.00 s lang"),
        (add("a", -3.0, 0.0, 1.0), "het begin"),
        (Command::RemoveClips { clip_ids: vec!["nope".into()], ripple: false }, "bestaat niet"),
        (
            Command::SetSettings {
                width: Some(1081),
                height: None,
                fps_num: None,
                fps_den: None,
                background: None,
                master_volume_db: None,
            },
            "even getallen",
        ),
        (
            Command::AddMedia {
                track_id: "a1".into(),
                media_id: SILENT,
                start: None,
                source_in: 0.0,
                source_out: None,
                mode: PlaceMode::Overwrite,
                id: None,
                separate_audio: Some(false),
            },
            "geen geluid",
        ),
        (
            Command::AddMedia {
                track_id: "v1".into(),
                media_id: Uuid::from_u128(9),
                start: None,
                source_in: 0.0,
                source_out: None,
                mode: PlaceMode::Overwrite,
                id: None,
                separate_audio: Some(false),
            },
            "bestaat niet",
        ),
    ];
    for (c, want) in cases {
        let err = apply_all(&tl, std::slice::from_ref(&c), &m).unwrap_err().to_string();
        assert!(err.contains(want), "{c:?} -> {err}");
    }
    let nan = Command::UpdateClips {
        clip_ids: vec!["a".into()],
        patch: serde_json::from_str(r#"{"transform":{"scale":999}}"#).unwrap(),
    };
    assert!(apply_all(&tl, &[add("a", 0.0, 0.0, 1.0), nan], &m).is_err());
}

#[test]
fn unknown_fields_are_rejected() {
    let bad = r#"{"type":"split","time":1.0,"path":"/etc/passwd"}"#;
    assert!(serde_json::from_str::<Command>(bad).is_err());
    let (tl, m) = setup();
    let c = Command::UpdateClips {
        clip_ids: vec!["a".into()],
        patch: serde_json::from_str(r#"{"color":{"sharpness":1}}"#).unwrap(),
    };
    assert!(apply_all(&tl, &[add("a", 0.0, 0.0, 1.0), c], &m).unwrap_err().to_string().contains("sharpness"));
}

#[test]
fn locked_tracks_are_protected() {
    let (tl, m) = setup();
    let lock = Command::UpdateTrack {
        track_id: "v1".into(),
        name: None,
        muted: None,
        solo: None,
        hidden: None,
        locked: Some(true),
        volume_db: None,
        pan: None,
    };
    let tl = apply_all(&tl, &[add("a", 0.0, 0.0, 1.0), lock], &m).unwrap();
    assert!(
        apply_all(&tl, &[Command::RemoveClips { clip_ids: vec!["a".into()], ripple: false }], &m).is_err()
    );
}

#[test]
fn split_preserves_animation() {
    let (tl, m) = setup();
    let k = |time, value| Keyframe { time, value, easing: Easing::Linear };
    let tl = apply_all(
        &tl,
        &[
            add("a", 0.0, 0.0, 10.0),
            Command::SetKeyframes {
                clip_id: "a".into(),
                property: "scale".into(),
                keyframes: vec![k(0.0, 1.0), k(10.0, 2.0)],
            },
        ],
        &m,
    )
    .unwrap();
    let cut = apply_all(&tl, &[Command::Split { time: 4.0, clip_ids: None }], &m).unwrap();
    for t in [0.0, 2.0, 3.9, 4.0, 7.0, 9.9] {
        let (a, b) = (layers(&tl, &m, t), layers(&cut, &m, t));
        assert!((a[0].scale - b[0].scale).abs() < 1e-9, "t={t}");
        assert!((a[0].source_time - b[0].source_time).abs() < 1e-9);
    }
}

#[test]
fn crossfade_shows_both_clips_and_keeps_length() {
    let (tl, m) = setup();
    let tr = Transition { kind: TransitionKind::Crossfade, duration: 1.0 };
    let tl = apply_all(
        &tl,
        &[
            add("a", 0.0, 0.0, 5.0),
            add("b", 5.0, 20.0, 25.0),
            Command::SetTransition { clip_id: "b".into(), transition: Some(tr) },
        ],
        &m,
    )
    .unwrap();
    assert_eq!(tl.duration(), 10.0);
    let l = layers(&tl, &m, 5.25);
    assert_eq!(l.len(), 2);
    assert!((l[0].source_time - 5.25).abs() < 1e-9 && (l[1].opacity - 0.25).abs() < 1e-9);
    let (a, b) = (clip_gain(&tl, &tl.tracks[0], 0, 5.5), clip_gain(&tl, &tl.tracks[0], 1, 5.5));
    assert!((a * a + b * b - 1.0).abs() < 1e-9, "equal power");
}

#[test]
fn captions_follow_the_edit() {
    let (tl, m) = setup();
    let words = |v: &[(&str, f64, f64)]| {
        v.iter().map(|w| Word { text: w.0.into(), start: w.1, end: w.2 }).collect::<Vec<_>>()
    };
    let t = HashMap::from([(
        M,
        words(&[("weg", 1.0, 1.4), ("Hallo", 10.0, 10.4), ("wereld.", 10.5, 11.0), ("Nieuw", 11.1, 11.5)]),
    )]);
    let tl = apply_all(&tl, &[add("a", 0.0, 9.0, 12.0)], &m).unwrap();
    let cues = captions_from_transcripts(&tl, &m, &t, &CaptionOptions::default());
    assert_eq!(cues.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["Hallo wereld.", "Nieuw"]);
    assert!((cues[0].start - 1.0).abs() < 1e-9);
    let tl = apply_all(
        &tl,
        &[Command::AddCaptions { track_id: None, cues, style: None, y: None, replace: false }],
        &m,
    )
    .unwrap();
    let srt = to_srt(&timeline_cues(&tl));
    assert!(srt.starts_with("1\n00:00:01,000 --> 00:00:02,100\nHallo wereld."), "{srt}");
    assert_eq!(parse_subtitles(&srt).len(), 2);
    let short = apply_all(&setup().0, &[add("a", 0.0, 9.0, 11.05)], &m).unwrap();
    let cues = captions_from_transcripts(&short, &m, &t, &CaptionOptions::default());
    assert!(cues.last().unwrap().end <= short.duration(), "captions never outlast the video");
    assert_eq!(parse_subtitles(&to_vtt(&timeline_cues(&tl))).len(), 2);
}

#[test]
fn ntsc_frame_rates_stay_gapless() {
    let (mut tl, m) = setup();
    tl.settings.fps_num = 30000;
    tl.settings.fps_den = 1001;
    let mut cmds = vec![];
    for i in 0..50 {
        cmds.push(Command::AddMedia {
            track_id: "v1".into(),
            media_id: M,
            start: None,
            source_in: i as f64,
            source_out: Some(i as f64 + 0.77),
            mode: PlaceMode::Overwrite,
            id: None,
            separate_audio: Some(false),
        });
    }
    let tl = apply_all(&tl, &cmds, &m).unwrap();
    let s = &tl.settings;
    assert_eq!(tl.tracks[0].clips.len(), 50);
    for f in 0..s.frame(tl.duration()) {
        assert_eq!(layers(&tl, &m, s.seconds(f)).len(), 1, "frame {f}");
    }
}

// --- a picture and its sound as linked clips ----------------------------------------------------

fn pair(id: &str, start: f64, from: f64, to: f64) -> Command {
    match add(id, start, from, to) {
        Command::AddMedia { track_id, media_id, start, source_in, source_out, mode, id, .. } => {
            Command::AddMedia {
                track_id,
                media_id,
                start,
                source_in,
                source_out,
                mode,
                id,
                separate_audio: None,
            }
        }
        _ => unreachable!(),
    }
}

/// Every linked pair must stay exactly in sync: same source moment at the same time.
fn assert_in_sync(tl: &Timeline) {
    for (t, c) in tl.clips().filter(|(t, c)| t.kind == TrackKind::Video && c.link.is_some()) {
        let sounds: Vec<&Clip> = tl
            .clips()
            .filter(|(t, s)| t.kind == TrackKind::Audio && s.link == c.link)
            .map(|(_, s)| s)
            .collect();
        assert_eq!(sounds.len(), 1, "'{}' on {} has one sound clip", c.id, t.name);
        let offset = |c: &Clip| c.source_range().unwrap().0 - c.start * c.speed();
        assert!((offset(c) - offset(sounds[0])).abs() < 1e-6, "'{}' is out of sync", c.id);
    }
}

#[test]
fn video_arrives_as_linked_picture_and_sound() {
    let (tl, m) = setup();
    let tl = apply_all(&tl, &[pair("a", 0.0, 5.0, 15.0)], &m).unwrap();
    assert_eq!(spans(&tl, 0), [(0.0, 10.0, 5.0)]);
    assert_eq!(spans(&tl, 1), [(0.0, 10.0, 5.0)]);
    let (v, a) = (&tl.tracks[0].clips[0], &tl.tracks[1].clips[0]);
    assert!(v.link.is_some() && v.link == a.link && v.audio.muted && !a.audio.muted);
    assert_in_sync(&tl);
    // A source without sound stays a single clip.
    let silent = Command::AddMedia {
        track_id: "v1".into(),
        media_id: SILENT,
        start: None,
        source_in: 0.0,
        source_out: Some(1.0),
        mode: PlaceMode::Overwrite,
        id: None,
        separate_audio: None,
    };
    let tl = apply_all(&tl, &[silent], &m).unwrap();
    assert_eq!((tl.tracks[0].clips.len(), tl.tracks[1].clips.len()), (2, 1));
}

#[test]
fn a_pair_is_cut_moved_trimmed_and_removed_as_one() {
    let (tl, m) = setup();
    let base = apply_all(&tl, &[pair("a", 0.0, 0.0, 10.0), pair("b", 10.0, 20.0, 30.0)], &m).unwrap();
    let id = |tl: &Timeline, t: usize, i: usize| tl.tracks[t].clips[i].id.clone();
    let check = |c: Command, want: &[(f64, f64, f64)]| {
        let tl = apply_all(&base, std::slice::from_ref(&c), &m).unwrap_or_else(|e| panic!("{c:?}: {e}"));
        assert_eq!(spans(&tl, 0), want, "{c:?}");
        assert_eq!(spans(&tl, 1), want, "{c:?}");
        assert_in_sync(&tl);
        tl
    };
    let sound = id(&base, 1, 0);
    let cut = check(
        Command::Split { time: 4.0, clip_ids: Some(vec!["a".into()]) },
        &[(0.0, 4.0, 0.0), (4.0, 10.0, 4.0), (10.0, 20.0, 20.0)],
    );
    assert_ne!(
        cut.tracks[0].clips[0].link, cut.tracks[0].clips[1].link,
        "both halves are pairs of their own"
    );
    check(
        Command::Split { time: 4.0, clip_ids: None },
        &[(0.0, 4.0, 0.0), (4.0, 10.0, 4.0), (10.0, 20.0, 20.0)],
    );
    // From the picture or from the sound: the same result.
    for clip_id in ["a".to_string(), sound.clone()] {
        check(Command::RemoveClips { clip_ids: vec![clip_id.clone()], ripple: true }, &[(0.0, 10.0, 20.0)]);
        check(
            Command::TrimClip { clip_id: clip_id.clone(), start: Some(2.0), end: Some(9.0), ripple: true },
            &[(0.0, 7.0, 2.0), (7.0, 17.0, 20.0)],
        );
        check(
            Command::TrimClip { clip_id: clip_id.clone(), start: None, end: Some(12.0), ripple: false },
            &[(0.0, 12.0, 0.0), (12.0, 20.0, 22.0)],
        );
        check(
            Command::SetSpeed { clip_id: clip_id.clone(), speed: 2.0, ripple: true },
            &[(0.0, 5.0, 0.0), (5.0, 15.0, 20.0)],
        );
        check(
            Command::MoveClip { clip_id, track_id: None, start: 12.0, mode: PlaceMode::Overwrite },
            &[(10.0, 12.0, 20.0), (12.0, 22.0, 0.0)],
        );
    }
    check(
        Command::MoveClip { clip_id: "b".into(), track_id: None, start: 0.0, mode: PlaceMode::Insert },
        &[(0.0, 10.0, 20.0), (10.0, 20.0, 0.0)],
    );
    check(
        Command::DeleteRanges {
            ranges: vec![TimeRange { start: 1.0, end: 2.0 }, TimeRange { start: 8.0, end: 12.0 }],
            ripple: true,
            track_ids: None,
        },
        &[(0.0, 1.0, 0.0), (1.0, 7.0, 2.0), (7.0, 15.0, 22.0)],
    );
    // Selecting both halves of a pair does not do things twice.
    check(Command::RemoveClips { clip_ids: vec!["a".into(), sound], ripple: true }, &[(0.0, 10.0, 20.0)]);
    let ids = cut.tracks[0].clips[..2].iter().map(|c| c.id.clone()).collect();
    let joined = apply_all(&cut, &[Command::MergeClips { clip_ids: ids }], &m).unwrap();
    assert_eq!(joined, base);
}

#[test]
fn inserting_and_overwriting_keep_pairs_together() {
    let (tl, m) = setup();
    let base = apply_all(&tl, &[pair("a", 0.0, 0.0, 10.0)], &m).unwrap();
    let over = apply_all(&base, &[pair("b", 4.0, 20.0, 22.0)], &m).unwrap();
    let want = [(0.0, 4.0, 0.0), (4.0, 6.0, 20.0), (6.0, 10.0, 6.0)];
    assert_eq!((spans(&over, 0), spans(&over, 1)), (want.to_vec(), want.to_vec()));
    assert_in_sync(&over);
    let mut insert = pair("b", 4.0, 20.0, 22.0);
    if let Command::AddMedia { mode, .. } = &mut insert {
        *mode = PlaceMode::Insert;
    }
    let ins = apply_all(&base, &[insert], &m).unwrap();
    let want = [(0.0, 4.0, 0.0), (4.0, 6.0, 20.0), (6.0, 12.0, 4.0)];
    assert_eq!((spans(&ins, 0), spans(&ins, 1)), (want.to_vec(), want.to_vec()));
    assert_in_sync(&ins);
}

#[test]
fn music_is_never_overwritten_by_linked_sound() {
    let (tl, m) = setup();
    let music = |start: f64, to: f64| Command::AddMedia {
        track_id: "a1".into(),
        media_id: M,
        start: Some(start),
        source_in: 0.0,
        source_out: Some(to),
        mode: PlaceMode::Overwrite,
        id: Some(format!("music{start}")),
        separate_audio: None,
    };
    let base =
        apply_all(&tl, &[music(0.0, 30.0), pair("a", 0.0, 0.0, 10.0), pair("b", 10.0, 20.0, 30.0)], &m)
            .unwrap();
    assert_eq!(spans(&base, 1), [(0.0, 30.0, 0.0)], "the music is untouched");
    assert_eq!(base.tracks.len(), 3, "the sound has its own track");
    assert_in_sync(&base);
    // Closing a gap would push the sound of b into music that stays where it is.
    let base =
        apply_all(&tl, &[pair("a", 0.0, 0.0, 10.0), pair("b", 20.0, 20.0, 30.0), music(12.0, 5.0)], &m)
            .unwrap();
    let tl =
        apply_all(&base, &[Command::RemoveClips { clip_ids: vec!["a".into()], ripple: true }], &m).unwrap();
    assert_eq!(tl.tracks[0].clips[0].start, 10.0);
    assert!(tl.tracks[1].clips.iter().any(|c| c.id == "music12" && c.start == 12.0));
    assert_in_sync(&tl);
}

#[test]
fn sound_settings_reach_the_separate_clip() {
    let (tl, m) = setup();
    let patch = serde_json::from_str(r#"{"audio":{"volume_db":-6}}"#).unwrap();
    let key = Keyframe { time: 0.0, value: -3.0, easing: Easing::Linear };
    let tr = Transition { kind: TransitionKind::WipeLeft, duration: 1.0 };
    let tl = apply_all(
        &tl,
        &[
            pair("a", 0.0, 0.0, 5.0),
            pair("b", 5.0, 20.0, 25.0),
            Command::UpdateClips { clip_ids: vec!["b".into()], patch },
            Command::SetKeyframes {
                clip_id: "b".into(),
                property: "pan".into(),
                keyframes: vec![Keyframe { value: 0.5, ..key }],
            },
            Command::SetTransition { clip_id: "b".into(), transition: Some(tr) },
        ],
        &m,
    )
    .unwrap();
    let (v, a) = (&tl.tracks[0].clips[1], &tl.tracks[1].clips[1]);
    assert!(v.audio.muted && a.audio.volume_db == -6.0 && a.keyframes.contains_key("pan"));
    assert_eq!(a.transition_in, Some(Transition { kind: TransitionKind::Crossfade, duration: 1.0 }));
    let (x, y) =
        (clip_gain(&tl, &tl.tracks[1], 0, 5.5), clip_gain(&tl, &tl.tracks[1], 1, 5.5) / db_to_gain(-6.0));
    assert!((x * x + y * y - 1.0).abs() < 1e-9, "the sound fades over with equal power");
}

#[test]
fn unlinked_clips_move_on_their_own() {
    let (tl, m) = setup();
    let base = apply_all(&tl, &[pair("a", 0.0, 0.0, 10.0)], &m).unwrap();
    let ids: Vec<String> = base.clips().map(|(_, c)| c.id.clone()).collect();
    let free = apply_all(&base, &[Command::SetLink { clip_ids: ids.clone(), linked: false }], &m).unwrap();
    let step =
        |start| Command::MoveClip { clip_id: "a".into(), track_id: None, start, mode: PlaceMode::Overwrite };
    let tl = apply_all(&free, &[step(3.0)], &m).unwrap();
    assert_eq!((spans(&tl, 0)[0].0, spans(&tl, 1)[0].0), (3.0, 0.0));
    let tl = apply_all(&tl, &[Command::SetLink { clip_ids: ids, linked: true }, step(5.0)], &m).unwrap();
    assert_eq!((spans(&tl, 0)[0].0, spans(&tl, 1)[0].0), (5.0, 2.0), "the offset between them is kept");
}

#[test]
fn many_random_edits_never_break_a_pair() {
    let (tl, m) = setup();
    let mut tl = apply_all(&tl, &[pair("a", 0.0, 0.0, 20.0), pair("b", 20.0, 30.0, 50.0)], &m).unwrap();
    let mut seed = 7u64;
    let mut next = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    let mut done = 0;
    for _ in 0..600 {
        let all: Vec<String> = tl.clips().map(|(_, c)| c.id.clone()).collect();
        let total = tl.duration().max(1.0);
        let at = next(1000) as f64 / 1000.0 * total;
        let id = if all.is_empty() { continue } else { all[next(all.len() as u64) as usize].clone() };
        let ripple = next(2) == 0;
        let mode = if next(2) == 0 { PlaceMode::Insert } else { PlaceMode::Overwrite };
        let c = match next(7) {
            0 | 1 => Command::Split { time: at, clip_ids: if ripple { None } else { Some(vec![id]) } },
            2 if all.len() > 6 => Command::RemoveClips { clip_ids: vec![id], ripple },
            3 => Command::MoveClip { clip_id: id, track_id: None, start: at, mode },
            4 => Command::DeleteRanges {
                ranges: vec![TimeRange { start: at, end: at + 0.4 }],
                ripple,
                track_ids: None,
            },
            5 => Command::TrimClip { clip_id: id, start: None, end: Some(at), ripple },
            _ => pair(&format!("n{}", next(1 << 30)), at, 10.0, 13.0),
        };
        // Some random edits are impossible; those must leave everything as it was.
        if let Ok(new) = apply_all(&tl, &[c], &m) {
            tl = new;
            done += 1;
        }
        assert_in_sync(&tl);
    }
    assert!(done > 300, "only {done} edits were possible");
}

// --- effects --------------------------------------------------------------------------------------

#[test]
fn every_effect_is_valid_and_stays_within_its_moment() {
    let (tl, m) = setup();
    let base = apply_all(&tl, &[pair("a", 0.0, 0.0, 10.0)], &m).unwrap();
    let all = serde_json::json!(schemars::schema_for!(effects::Preset));
    let mut names: Vec<String> = vec![];
    let mut collect = |v: &serde_json::Value| {
        names.extend(v.as_array().into_iter().flatten().map(|x| x.as_str().unwrap().to_string()))
    };
    collect(&all["enum"]);
    for o in all["oneOf"].as_array().into_iter().flatten() {
        collect(&o["enum"]);
    }
    assert!(names.len() > 25, "{names:?}");
    for name in names {
        let effect: effects::Preset = serde_json::from_value(serde_json::json!(name)).unwrap();
        let go =
            |start, end| Command::ApplyEffect { effect, strength: Some(1.0), clip_ids: None, start, end };
        let whole = apply_all(&base, &[go(None, None)], &m).unwrap_or_else(|e| panic!("{name}: {e}"));
        let part =
            apply_all(&base, &[go(Some(4.0), Some(6.0))], &m).unwrap_or_else(|e| panic!("{name}: {e}"));
        let differs = |tl: &Timeline, t: f64| {
            let strip = |tl: &Timeline| {
                let mut l = layers(tl, &m, t);
                l.iter_mut().for_each(|l| l.fx.tick = 0);
                (l, tl.tracks[0].clips[0].effects.chroma_key.clone())
            };
            strip(tl) != strip(&base)
        };
        if name == "none" {
            assert_eq!(whole, base);
            continue;
        }
        assert!((0..20).any(|i| differs(&whole, i as f64 / 2.0)), "{name} changes the picture");
        // These belong to a whole clip.
        if ["blur_background", "green_screen"].contains(&name.as_str()) {
            continue;
        }
        assert!((0..20).any(|i| differs(&part, 4.0 + i as f64 / 10.0)), "{name} changes its moment");
        for t in [0.0, 2.0, 3.9, 6.0, 8.0, 9.9] {
            assert!(!differs(&part, t), "{name} at {t} s leaves the rest alone");
        }
        // Taking it off gives the original back.
        let clean = Command::ApplyEffect {
            effect: effects::Preset::None,
            strength: None,
            clip_ids: None,
            start: None,
            end: None,
        };
        assert_eq!(apply_all(&whole, &[clean], &m).unwrap().tracks[0], base.tracks[0], "{name}");
    }
}

#[test]
fn effects_at_several_moments_do_not_disturb_each_other() {
    let (tl, m) = setup();
    let at = |effect, start: f64, end: f64| Command::ApplyEffect {
        effect,
        strength: Some(1.0),
        clip_ids: None,
        start: Some(start),
        end: Some(end),
    };
    use effects::Preset::{Glitch, PunchIn, Shake};
    let zoom = Command::SetKeyframes {
        clip_id: "a".into(),
        property: "scale".into(),
        keyframes: vec![
            Keyframe { time: 0.0, value: 1.0, easing: Easing::Linear },
            Keyframe { time: 10.0, value: 2.0, easing: Easing::Linear },
        ],
    };
    let tl = apply_all(
        &tl,
        &[
            pair("a", 0.0, 0.0, 10.0),
            zoom,
            at(Glitch, 1.0, 1.5),
            at(PunchIn, 2.0, 3.0),
            at(Glitch, 7.0, 7.5),
            at(Shake, 7.2, 7.8),
        ],
        &m,
    )
    .unwrap();
    let see = |t: f64| layers(&tl, &m, t).remove(0);
    assert_eq!([0.5, 1.2, 1.6, 7.2, 7.6].map(|t| see(t).fx.glitch), [0.0, 1.0, 0.0, 1.0, 0.0]);
    // The slow zoom that was already there continues before and after the punch-in.
    for (t, want) in [(1.0, 1.1), (3.5, 1.35), (6.0, 1.6)] {
        assert!((see(t).scale - want).abs() < 1e-6, "scale at {t}: {}", see(t).scale);
    }
    assert!(see(2.5).scale > 1.6);
    // The effect also survives a cut through the middle.
    let cut = apply_all(&tl, &[Command::Split { time: 7.3, clip_ids: None }], &m).unwrap();
    for t in [7.1, 7.25, 7.35, 7.45, 7.6] {
        let (a, b) = (see(t), layers(&cut, &m, t).remove(0));
        assert!(
            (a.fx.glitch - b.fx.glitch).abs() < 1e-9
                && (a.cx - b.cx).abs() < 1e-6
                && (a.scale - b.scale).abs() < 1e-6,
            "{t}"
        );
    }
}

#[test]
fn effects_are_recognised_afterwards() {
    let (tl, m) = setup();
    let base = apply_all(&tl, &[pair("a", 0.0, 0.0, 10.0)], &m).unwrap();
    let all = serde_json::json!(schemars::schema_for!(effects::Preset)).to_string();
    let names: Vec<&str> =
        all.split('"').filter(|n| n.chars().all(|c| c.is_ascii_lowercase() || c == '_')).collect();
    let mut known = 0;
    for name in names {
        let Ok(effect) = serde_json::from_value::<effects::Preset>(serde_json::json!(name)) else { continue };
        if effect == effects::Preset::None {
            continue;
        }
        known += 1;
        let go = |strength, start, end| Command::ApplyEffect {
            effect,
            strength: Some(strength),
            clip_ids: None,
            start,
            end,
        };
        for strength in [0.3, 0.55, 1.0] {
            let whole = apply_all(&base, &[go(strength, None, None)], &m).unwrap();
            let found = effects::find(&whole.tracks[0].clips[0]);
            assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), [effect], "{name} at {strength}");
            // These belong to a whole clip.
            if ["blur_background", "green_screen"].contains(&name) {
                continue;
            }
            let part = apply_all(&base, &[go(strength, Some(4.0), Some(5.5))], &m).unwrap();
            let found = effects::find(&part.tracks[0].clips[0]);
            assert_eq!(
                found.iter().map(|f| f.0).collect::<Vec<_>>(),
                [effect],
                "part of {name} at {strength}"
            );
            assert!(
                (found[0].1 - 4.0).abs() < 0.03 && found[0].2 > 4.2 && found[0].2 < 5.6,
                "{name}: {found:?}"
            );
            // A look on top of it does not hide it, and a cut leaves it recognisable.
            let film = Command::ApplyEffect {
                effect: effects::Preset::Warm,
                strength: Some(0.5),
                clip_ids: None,
                start: None,
                end: None,
            };
            let cut = apply_all(&part, &[Command::Split { time: 4.1, clip_ids: None }], &m).unwrap();
            let halves: Vec<_> = cut.tracks[0].clips.iter().flat_map(effects::find).map(|f| f.0).collect();
            assert!(
                halves.contains(&effect) && halves.iter().all(|h| *h == effect),
                "{name} after a cut: {halves:?}"
            );
            if ["shake", "flash", "pixelate", "punch_in", "glitch", "spin"].contains(&name) {
                let both = apply_all(&base, &[film, go(strength, Some(4.0), Some(5.5))], &m).unwrap();
                let found: Vec<_> =
                    effects::find(&both.tracks[0].clips[0]).into_iter().map(|f| f.0).collect();
                assert!(
                    found.contains(&effect) && found.contains(&effects::Preset::Warm),
                    "{name} over a look: {found:?}"
                );
            }
        }
    }
    assert!(known > 25, "{known}");
    assert!(effects::find(&base.tracks[0].clips[0]).is_empty());
}

#[test]
fn adjusting_the_start_of_a_clip_keeps_its_transition() {
    let (tl, m) = setup();
    let whip = Transition { kind: TransitionKind::Whip, duration: 0.4 };
    let set = Command::SetTransition { clip_id: "b".into(), transition: Some(whip.clone()) };
    let tl = apply_all(&tl, &[pair("a", 0.0, 0.0, 4.0), pair("b", 4.0, 10.0, 14.0), set], &m).unwrap();
    let trim = |start, ripple| {
        let c = Command::TrimClip { clip_id: "b".into(), start: Some(start), end: None, ripple };
        apply_all(&tl, &[c], &m).unwrap()
    };
    for start in [4.5, 3.5] {
        let closer = trim(start, true);
        assert_eq!(closer.tracks[0].clips[1].transition_in, Some(whip.clone()), "{start}");
        assert!(closer.tracks[1].clips[1].transition_in.is_some(), "the sound as well");
        assert_in_sync(&closer);
    }
    let short = trim(7.8, true);
    assert!((short.tracks[0].clips[1].transition_in.as_ref().unwrap().duration - 0.2).abs() < 1e-9);
    // With a gap in between there is nothing to come from.
    assert_eq!(trim(5.0, false).tracks[0].clips[1].transition_in, None);
    // The second half of a clip that is cut in two starts without one.
    let halves = apply_all(&tl, &[Command::Split { time: 6.0, clip_ids: None }], &m).unwrap();
    let kinds: Vec<bool> = halves.tracks[0].clips.iter().map(|c| c.transition_in.is_some()).collect();
    assert_eq!(kinds, [false, true, false]);
}
