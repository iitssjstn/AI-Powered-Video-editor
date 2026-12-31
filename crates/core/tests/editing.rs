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
        });
    }
    let tl = apply_all(&tl, &cmds, &m).unwrap();
    let s = &tl.settings;
    assert_eq!(tl.tracks[0].clips.len(), 50);
    for f in 0..s.frame(tl.duration()) {
        assert_eq!(layers(&tl, &m, s.seconds(f)).len(), 1, "frame {f}");
    }
}
