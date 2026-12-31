// Turns "before" and "after" of an automatic edit into small steps, so the user can watch the
// editing happen: cut, mark what goes, close the gap, add titles one by one. Only for display;
// the project itself has already been changed.
import type { Clip, MediaInfo, Timeline, Track } from "../types";
import { clipEnd, durationOf, speedOf } from "./eval";

export type Mark = "gone" | "new" | "changed";

export interface Step {
  timeline: Timeline;
  /** Position of the playhead. */
  time: number;
  marks: Record<string, Mark>;
  /** Places where the razor cuts in this step. */
  cuts: number[];
  /** Clips slide to their place instead of jumping. */
  glide: boolean;
  label: string;
  ms: number;
}

export interface Show {
  steps: Step[];
  /** Length of the typical removed part, to choose a zoom level at which it is visible. */
  detail: number;
}

const EPS = 0.005;
const GROUPS = 30;
const BATCHES = 24;

type Media = Map<string, MediaInfo>;
interface Range {
  media: string;
  from: number;
  to: number;
}

function source(c: Clip): Range | null {
  const x = c.content;
  return x.type === "media" ? { media: x.media_id, from: x.source_in, to: x.source_in + c.duration * x.speed } : null;
}

/** The part of a clip between two timeline moments, as it looks in the clip itself. */
function part(c: Clip, from: number, to: number, id: string): Clip {
  const content = c.content.type === "media" ? { ...c.content, source_in: c.content.source_in + (from - c.start) * c.content.speed } : c.content;
  return { ...c, id, start: from, duration: to - from, content, transition_in: undefined, keyframes: undefined };
}

const inside = (a: Range, b: Range) => a.media === b.media && a.from >= b.from - 0.1 && a.to <= b.to + 0.1;

/** What a clip looks and sounds like, apart from where it is and which part it shows. */
const look = (c: Clip) =>
  JSON.stringify([c.transform, c.color, c.effects, c.audio, c.keyframes ?? {}, c.transition_in ?? null, speedOf(c), c.content.type === "media" ? null : c.content]);

/** A starting point that contains every source the result was cut from. */
function prepare(before: Timeline, after: Timeline, media: Media): { base: Timeline; fresh: string[] } {
  const old = before.tracks.flatMap((t) => t.clips.map((clip) => ({ clip, track: t })));
  const originOf = (c: Clip, kind: Track["kind"]) => {
    const s = source(c);
    return s && old.find((o) => o.track.kind === kind && source(o.clip) && inside(s, source(o.clip)!));
  };
  const used = after.tracks.flatMap((t) => t.clips.map((clip) => ({ clip, track: t }))).filter((x) => source(x.clip));
  const known = new Set(old.map((o) => o.clip.id));
  const clipsOf = (id: string) => before.tracks.find((t) => t.id === id)?.clips ?? [];
  const fresh: string[] = [];

  if (used.some((x) => !known.has(x.clip.id)) && !used.some((x) => originOf(x.clip, x.track.kind) || originOf(x.clip, "video"))) {
    // Assembled straight from the media: first put the whole recordings on the timeline.
    const starts = new Map<string, number>();
    let at = 0;
    for (const { clip } of [...used].sort((a, b) => a.clip.start - b.clip.start)) {
      const id = source(clip)!.media;
      const info = media.get(id);
      if (!info || info.kind === "image" || starts.has(id)) continue;
      starts.set(id, at);
      at += info.duration;
    }
    const tracks = after.tracks.map((t) => {
      const seen = new Set<string>();
      const clips: Clip[] = [];
      for (const c of t.clips) {
        const s = source(c);
        if (!s || seen.has(s.media) || !starts.has(s.media) || c.content.type !== "media") continue;
        seen.add(s.media);
        const id = `raw:${t.id}:${s.media}`;
        fresh.push(id);
        const whole = { ...c, start: starts.get(s.media)!, duration: media.get(s.media)!.duration, content: { ...c.content, source_in: 0, speed: 1 } };
        clips.push({ ...part(whole, whole.start, whole.start + whole.duration, id), link: `raw:${s.media}` });
      }
      return { ...t, clips: clips.sort((a, b) => a.start - b.start) };
    });
    return { base: { ...after, settings: before.settings, tracks }, fresh };
  }

  const split = new Set<string>();
  const tracks = after.tracks.map((t) => {
    const clips = [...clipsOf(t.id)];
    if (t.kind === "audio")
      for (const c of t.clips) {
        if (known.has(c.id) || originOf(c, "audio")) continue;
        // The sound used to be part of the picture clip.
        const from = originOf(c, "video");
        if (!from || from.clip.audio.muted || split.has(from.clip.id)) continue;
        split.add(from.clip.id);
        fresh.push(`${from.clip.id}~sound`);
        clips.push({ ...from.clip, id: `${from.clip.id}~sound` });
      }
    return { ...t, clips: clips.sort((a, b) => a.start - b.start) };
  });
  for (const t of tracks) t.clips = t.clips.map((c) => (split.has(c.id) ? { ...c, audio: { ...c.audio, muted: true } } : c));
  return { base: { ...before, tracks }, fresh };
}

interface Piece {
  clip: Clip;
  origin: Clip;
  /** Where this part sits in the starting point. */
  from: number;
  to: number;
}
interface Origin {
  clip: Clip;
  track: string;
  pieces: Piece[];
}
interface Region {
  from: number;
  to: number;
}

/** What starts at the same moment, such as a picture and its sound, is handled together. */
function together(clips: Clip[]): Clip[][] {
  const groups = new Map<string, Clip[]>();
  for (const c of [...clips].sort((a, b) => a.start - b.start)) {
    const key = c.start.toFixed(2);
    groups.set(key, [...(groups.get(key) ?? []), c]);
  }
  return [...groups.values()];
}

export function choreograph(before: Timeline, after: Timeline, media: Media, title: string): Show {
  const { base, fresh } = prepare(before, after, media);
  const steps: Step[] = [];
  const add = (s: Partial<Step> & Pick<Step, "timeline" | "ms">) => steps.push({ time: steps.at(-1)?.time ?? 0, marks: {}, cuts: [], glide: false, label: title, ...s });
  const marked = (ids: string[], m: Mark) => Object.fromEntries(ids.map((id) => [id, m]));

  // --- which clips of the result come from where ---
  const origins: Origin[] = base.tracks.flatMap((t) => t.clips.filter(source).map((clip) => ({ clip, track: t.id, pieces: [] as Piece[] })));
  const baseIds = new Map(base.tracks.flatMap((t) => t.clips.map((c) => [c.id, c] as const)));
  const pieces = new Map<string, Piece>();
  const carried = new Map<string, Clip>();
  const added: Clip[] = [];
  for (const t of after.tracks)
    for (const clip of t.clips) {
      const s = source(clip);
      if (!s) {
        const same = baseIds.get(clip.id);
        if (same) carried.set(clip.id, same);
        else added.push(clip);
        continue;
      }
      const kind = (o: Origin) => base.tracks.find((x) => x.id === o.track)!.kind === t.kind;
      const fits = origins.filter((o) => kind(o) && inside(s, source(o.clip)!));
      const best = fits.find((o) => o.clip.id === clip.id) ?? fits.find((o) => o.track === t.id) ?? fits[0];
      if (!best) {
        added.push(clip);
        continue;
      }
      const o = source(best.clip)!;
      const at = (x: number) => best.clip.start + (x - o.from) / speedOf(best.clip);
      best.pieces.push({ clip, origin: best.clip, from: Math.max(at(s.from), best.clip.start), to: Math.min(at(s.to), clipEnd(best.clip)) });
    }
  for (const o of origins) {
    o.pieces.sort((a, b) => a.from - b.from);
    let end = -Infinity;
    o.pieces = o.pieces.filter((p) => {
      // The same moment used twice: the second time it is a copy that comes in later.
      if (p.from < end - 0.05) {
        added.push(p.clip);
        return false;
      }
      end = p.to;
      pieces.set(p.clip.id, p);
      return true;
    });
  }

  // --- the parts that go, and the bare cuts, merged over the tracks ---
  const regions = new Map<string, Region>();
  const mark = (from: number, to: number) => regions.set(`${from.toFixed(2)}:${to.toFixed(2)}`, { from, to });
  for (const { clip, pieces: list } of origins) {
    let at = clip.start;
    list.forEach((p, i) => {
      if (p.from - at > 0.02) mark(at, p.from);
      else if (i > 0) mark(p.from, p.from);
      at = p.to;
    });
    if (clipEnd(clip) - at > 0.02) mark(at, clipEnd(clip));
  }
  const cuts = [...regions.values()].sort((a, b) => a.from - b.from || a.to - b.to);

  // --- how far everything has moved once the first k regions are gone ---
  const lead = [...origins].filter((o) => o.pieces.length).sort((a, b) => b.pieces.length - a.pieces.length)[0]?.track;
  const line = origins.filter((o) => o.track === lead).flatMap((o) => o.pieces).sort((a, b) => a.from - b.from);
  const ordered = line.every((p, i) => !i || p.clip.start > line[i - 1].clip.start);
  const gone = (until: number) => cuts.reduce((n, r) => (r.to <= until + EPS ? n + r.to - r.from : n), 0);
  const moved = (t: number) => {
    if (!ordered) return -gone(t);
    const p = line.findLast((x) => x.from <= t + EPS) ?? line[0];
    return p ? p.clip.start - p.from : 0;
  };
  const ahead = (k: number) => {
    if (!k) return 0;
    const limit = cuts[k - 1].to;
    if (!ordered) return -gone(limit);
    const next = line.find((p) => p.from >= limit - EPS) ?? line.at(-1);
    return next ? next.clip.start - next.from : 0;
  };
  const place = (t: number, k: number) => Math.max(0, k && t < cuts[k - 1].to - EPS ? t + moved(t) : t + ahead(k));

  // Unchanged clips keep their identity between steps, so they are not drawn again.
  const cache = new Map<string, Clip>();
  const keep = (c: Clip, name: string) => {
    const key = `${name}|${c.id}|${c.start.toFixed(4)}|${c.duration.toFixed(4)}`;
    if (!cache.has(key)) cache.set(key, c);
    return cache.get(key)!;
  };

  /** Regions before `k` are gone, those up to `m` are cut loose, and `cut` is one extra cut. */
  const scene = (k: number, m: number, cut?: number): { timeline: Timeline; gone: string[] } => {
    const front = cut ?? (m ? Math.max(...cuts.slice(0, m).map((r) => r.to)) : -Infinity);
    const loose: string[] = [];
    const tracks = base.tracks.map((t) => {
      const clips: Clip[] = [];
      for (const o of origins.filter((x) => x.track === t.id)) {
        const { clip } = o;
        const end = clipEnd(clip);
        let at = clip.start;
        const show = (from: number, to: number, id: string) => clips.push(keep({ ...part(clip, from, to, id), start: place(from, k) }, "part"));
        const trash = (from: number, to: number) => {
          const r = cuts.findIndex((x) => Math.abs(x.from - from) < 0.02 && Math.abs(x.to - to) < 0.02);
          if (r < k || r >= m) return r < k;
          const id = `gone:${clip.id}:${from.toFixed(2)}`;
          loose.push(id);
          show(from, to, id);
          return true;
        };
        let open = true;
        for (const p of o.pieces) {
          if (p.from - at > 0.02) {
            if (!trash(at, p.from)) {
              open = false;
              break;
            }
          }
          at = p.from;
          const last = p === o.pieces.at(-1) && end - p.to <= 0.02;
          if (p.to > front + EPS && !last) {
            open = false;
            break;
          }
          show(p.from, p.to, p.clip.id);
          at = p.to;
        }
        if (open && end - at > 0.02 && trash(at, end)) continue;
        // The part of the recording that has not been worked on yet.
        if (end - at > 0.02) show(at, end, `rest:${clip.id}`);
      }
      for (const c of t.clips) if (!source(c)) clips.push(keep({ ...c, start: place(c.start, k) }, "text"));
      return { ...t, clips: clips.sort((a, b) => a.start - b.start) };
    });
    return { timeline: { ...base, tracks }, gone: loose };
  };

  if (fresh.length) {
    const raw = fresh[0].startsWith("raw:");
    add({ timeline: scene(0, 0).timeline, marks: marked(raw ? [...fresh, ...fresh.map((id) => `rest:${id}`)] : [...fresh, ...fresh.map((id) => `rest:${id}`)], "new"), label: raw ? "De hele opname klaarleggen" : "Geluid apart zetten", ms: 1000 });
  }

  // --- cutting ---
  const size = Math.max(1, Math.ceil(cuts.length / GROUPS));
  const real = cuts.filter((r) => r.to > r.from).length;
  for (let k = 0; k < cuts.length; k += size) {
    const m = Math.min(cuts.length, k + size);
    const group = cuts.slice(k, m);
    const label = `${title}: knip ${m} van ${cuts.length}`;
    const at = (t: number) => t + ahead(k);
    const edge = (t: number) => origins.some((o) => t > o.clip.start + EPS && t < clipEnd(o.clip) - EPS);
    if (size === 1 && edge(group[0].from)) {
      const s = scene(k, k, group[0].from);
      add({ timeline: s.timeline, time: at(group[0].from), cuts: [at(group[0].from)], label, ms: 380 });
    }
    if (!group.some((r) => r.to > r.from)) continue;
    const s = scene(k, m);
    add({ timeline: s.timeline, time: at(group.at(-1)!.to), marks: marked(s.gone, "gone"), cuts: group.map((r) => r.to).filter(edge).map(at), label, ms: 420 });
    add({ timeline: scene(m, m).timeline, time: at(group[0].from), glide: true, label, ms: 480 });
  }

  // --- from here on every remaining part has its final place ---
  const done = new Set<string>();
  const shown = new Set<string>();
  const final = (): Timeline => ({
    ...after,
    settings: steps.length && !done.has("settings") ? base.settings : after.settings,
    tracks: after.tracks.map((t) => ({
      ...t,
      clips: t.clips.flatMap((c) => {
        if (done.has(c.id) || shown.has(c.id)) return [c];
        const p = pieces.get(c.id);
        if (p) return [keep({ ...part(p.origin, p.from, p.to, c.id), link: c.link, start: c.start, duration: c.duration }, "placed")];
        const old = carried.get(c.id);
        return old ? [keep({ ...old, start: c.start, duration: c.duration }, "carried")] : [];
      }),
    })),
  });
  if (!ordered) add({ timeline: final(), time: 0, glide: true, label: `${title}: op volgorde zetten`, ms: 800 });

  // --- what is new ---
  const news = together(added);
  const batch = Math.ceil(news.length / BATCHES) || 1;
  const kindOf = new Map(after.tracks.flatMap((t) => t.clips.map((c) => [c.id, t.kind] as const)));
  for (let i = 0; i < news.length; i += batch) {
    const now = news.slice(i, i + batch).flat();
    for (const c of now) shown.add(c.id);
    const kind = kindOf.get(now[0].id);
    const what = kind === "subtitle" ? "ondertitel" : now[0].content.type === "text" ? "tekst" : kind === "audio" ? "geluid" : "clip";
    add({ timeline: final(), time: now[0].start, marks: marked(now.map((c) => c.id), "new"), label: `${title}: ${what} ${Math.min(news.length, i + batch)} van ${news.length}`, ms: news.length > 6 ? 170 : 450 });
  }

  // --- what looks or sounds different ---
  const size0 = base.settings;
  const resized = size0.width !== after.settings.width || size0.height !== after.settings.height;
  const changed = after.tracks.flatMap((t) => t.clips).filter((c) => {
    const old = pieces.get(c.id)?.origin ?? carried.get(c.id);
    return old && !shown.has(c.id) && look(old) !== look(c);
  });
  if (resized) {
    done.add("settings");
    for (const c of changed) done.add(c.id);
    add({ timeline: final(), marks: marked(changed.map((c) => c.id), "changed"), label: `${title}: beeld ${after.settings.width}×${after.settings.height}`, ms: 900 });
  } else {
    done.add("settings");
    const groups = together(changed);
    const by = Math.ceil(groups.length / 12) || 1;
    for (let i = 0; i < groups.length; i += by) {
      const now = groups.slice(i, i + by).flat();
      for (const c of now) done.add(c.id);
      add({ timeline: final(), time: now[0].start, marks: marked(now.map((c) => c.id), "changed"), ms: groups.length > 6 ? 260 : 480 });
    }
  }
  add({ timeline: after, time: 0, glide: true, ms: 450 });

  const lengths = cuts.filter((r) => r.to > r.from).map((r) => r.to - r.from).sort((a, b) => a - b);
  return { steps, detail: real ? lengths[lengths.length >> 1] : Math.max(durationOf(after) / 20, 0.5) };
}
