import { describe, expect, test } from "vitest";
import type { Clip, MediaInfo, Timeline, Track } from "../types";
import { clipEnd } from "./eval";
import { type Step, choreograph } from "./live";

const info: MediaInfo = { kind: "video", duration: 60, width: 1920, height: 1080, has_audio: true };
const media = new Map([["m", info], ["n", info]]);
const look = {
  name: "",
  transform: { x: 0, y: 0, scale: 1, rotation: 0, opacity: 1, fit: "contain", flip_h: false, flip_v: false, crop_left: 0, crop_top: 0, crop_right: 0, crop_bottom: 0 },
  color: { exposure: 0, brightness: 0, contrast: 0, saturation: 0, temperature: 0, tint: 0, shadows: 0, highlights: 0 },
  effects: { blur: 0, vignette: 0, fade_in: 0, fade_out: 0, flash: 0, glitch: 0, shake: 0, rgb_split: 0, pixelate: 0, grain: 0, sharpen: 0, scanlines: 0, sepia: 0, invert: 0, posterize: 0, mirror: 0, blur_background: false },
} as const;
const clip = (id: string, start: number, from: number, to: number, muted = false, source = "m"): Clip => ({
  ...look,
  id,
  start,
  duration: to - from,
  content: { type: "media", media_id: source, source_in: from, speed: 1 },
  audio: { muted, volume_db: 0, pan: 0, fade_in: 0, fade_out: 0, processing: { denoise: 0, voice_enhance: false, normalize: false } },
});
const text = (id: string, start: number, end: number): Clip => ({ ...clip(id, start, 0, end - start), content: { type: "text", text: id, style: {} as never } });
const track = (id: string, kind: Track["kind"], clips: Clip[]): Track => ({ id, kind, name: id, muted: false, solo: false, hidden: false, locked: false, volume_db: 0, pan: 0, clips });
const doc = (video: Clip[], audio: Clip[] = [], subs: Clip[] = []): Timeline => ({
  settings: { width: 1920, height: 1080, fps_num: 30, fps_den: 1, background: "#000000" },
  tracks: [track("v", "video", video), track("a", "audio", audio), track("s", "subtitle", subs)],
  markers: [],
  master_volume_db: 0,
});
/** Picture and sound with the same parts: [start on the timeline, from, to in the source]. */
const pairs = (...parts: [string, number, number, number][]): [Clip[], Clip[]] => [
  parts.map(([id, at, a, b]) => ({ ...clip(id, at, a, b, true), link: `l${id}` })),
  parts.map(([id, at, a, b]) => ({ ...clip(`${id}s`, at, a, b), link: `l${id}` })),
];

/** What must hold for every show, whatever the edit was. */
function check(steps: Step[], after: Timeline) {
  expect(steps.at(-1)!.timeline).toEqual(after);
  for (const [n, s] of steps.entries()) {
    for (const t of s.timeline.tracks) {
      const ids = t.clips.map((c) => c.id);
      expect(new Set(ids).size, `step ${n}: ids on ${t.id} are unique`).toBe(ids.length);
      t.clips.forEach((c, i) => {
        expect(c.duration, `step ${n}: ${c.id}`).toBeGreaterThan(0);
        if (i) expect(c.start, `step ${n}: ${c.id} overlaps ${t.clips[i - 1].id}`).toBeGreaterThanOrEqual(clipEnd(t.clips[i - 1]) - 0.02);
      });
    }
    for (const id of Object.keys(s.marks)) if (s.marks[id] === "gone") expect(id).toMatch(/^gone:/);
    // Picture and sound stay side by side.
    const [v, a] = s.timeline.tracks.map((t) => t.clips.filter((c) => c.content.type === "media").map((c) => `${c.start.toFixed(2)}-${clipEnd(c).toFixed(2)}`));
    if (a.length === v.length) expect(a).toEqual(v);
  }
}
const total = (s: Step) => Math.max(...s.timeline.tracks[0].clips.map(clipEnd));
const label = (steps: Step[]) => steps.map((s) => s.label);

describe("live editing", () => {
  test("silences are cut, marked and closed one after the other", () => {
    const before = doc(...pairs(["x", 0, 0, 30]));
    const after = doc(...pairs(["x", 0, 0, 5], ["y", 5, 8, 15], ["z", 12, 17, 28]));
    const { steps } = choreograph(before, after, media, "Stiltes");
    check(steps, after);
    const cutting = steps.filter((s) => s.label.includes("knip"));
    expect(cutting[0].cuts).toEqual([5]);
    expect(Object.values(cutting[1].marks)).toEqual(["gone", "gone"]);
    expect(cutting[1].cuts).toEqual([8]);
    // 30 s, then 3 s, 2 s and 2 s less.
    expect(cutting.filter((s) => s.glide).map(total).map((t) => Math.round(t * 10) / 10)).toEqual([27, 25, 23]);
    // The second silence starts at 15 s in the recording, which by then has moved to 12 s.
    expect(cutting[3].time).toBeCloseTo(12, 5);
    expect(label(steps)).toContain("Stiltes: knip 2 van 3");
  });

  test("a montage from an empty timeline starts with the whole recording", () => {
    const after = doc(...pairs(["x", 0, 10, 14], ["y", 4, 40, 45]));
    const { steps } = choreograph(doc([]), after, media, "Montage");
    check(steps, after);
    expect(steps[0].label).toBe("De hele opname klaarleggen");
    expect(steps[0].timeline.tracks[0].clips.map((c) => [c.start, c.duration])).toEqual([[0, 60]]);
    expect(steps[0].timeline.tracks[1].clips).toHaveLength(1);
    expect(steps.filter((s) => s.glide && s.label.includes("knip"))).toHaveLength(3);
  });

  test("parts in a different order and from several sources end in the right place", () => {
    const [v, a] = pairs(["x", 0, 40, 45], ["y", 5, 10, 14], ["z", 9, 41, 43]);
    const other = [{ ...clip("n1", 11, 20, 25, true, "n"), link: "ln" }, { ...clip("n1s", 11, 20, 25, false, "n"), link: "ln" }];
    const after = doc([...v, other[0]], [...a, other[1]]);
    const { steps } = choreograph(doc([]), after, media, "Montage");
    check(steps, after);
    expect(label(steps)).toContain("Montage: op volgorde zetten");
    // z uses a moment that x already uses, so it comes in as a copy.
    expect(steps.some((s) => s.marks.z === "new")).toBe(true);
  });

  test("sound that was part of the picture is first put on its own track", () => {
    const before = doc([clip("x", 0, 0, 30)]);
    const after = doc(...pairs(["x", 0, 0, 5], ["y", 5, 8, 30]));
    const { steps } = choreograph(before, after, media, "Stiltes");
    check(steps, after);
    expect(steps[0].label).toBe("Geluid apart zetten");
  });

  test("captions appear one by one and move along with a cut", () => {
    const [v, a] = pairs(["x", 0, 0, 30]);
    const subs = [text("a", 0, 2), text("b", 3, 5), text("c", 20, 22)];
    const { steps } = choreograph(doc(v, a), doc(v, a, subs), media, "Ondertiteling");
    check(steps, doc(v, a, subs));
    expect(steps.map((s) => s.timeline.tracks[2].clips.length)).toEqual([1, 2, 3, 3]);
    const cut = doc(...pairs(["x", 0, 0, 10], ["y", 10, 15, 30]), [subs[0], subs[1], { ...subs[2], start: 15 }]);
    check(choreograph(doc(v, a, subs), cut, media, "Knip").steps, cut);
  });

  test("a new look and a new format are shown as changes", () => {
    const [v, a] = pairs(["x", 0, 0, 10], ["y", 10, 10, 20]);
    const zoomed = [v[0], { ...v[1], transform: { ...v[1].transform, scale: 1.2 } }];
    const { steps } = choreograph(doc(v, a), doc(zoomed, a), media, "Inzoomen");
    check(steps, doc(zoomed, a));
    expect(steps[0].marks).toEqual({ y: "changed" });
    const tall = { ...doc(zoomed, a), settings: { ...doc([]).settings, width: 1080, height: 1920 } };
    const show = choreograph(doc(v, a), tall, media, "Formaat").steps;
    check(show, tall);
    expect(show[0].label).toContain("1080×1920");
  });

  test("hundreds of cuts stay a short show", () => {
    const parts = Array.from({ length: 300 }, (_, i) => [`p${i}`, i * 0.1, i * 0.2, i * 0.2 + 0.1] as [string, number, number, number]);
    const after = doc(...pairs(...parts));
    const { steps } = choreograph(doc(...pairs(["p0", 0, 0, 60])), after, media, "Stiltes");
    check(steps, after);
    expect(steps.length).toBeLessThan(110);
  });

  test("nothing to see gives only the result", () => {
    const same = doc(...pairs(["x", 0, 0, 10]));
    expect(choreograph(same, same, media, "").steps).toHaveLength(1);
  });
});
