// Port of crates/core/src/eval.rs for the realtime preview. eval.test.ts compares the two.
import type { Clip, ColorAdjust, Keyframe, Easing, MediaInfo, Settings, Timeline, Track, TransitionKind } from "../types";

const EPS = 1e-6;
const TEXT_ANIM = 0.2;

export type Catalog = Map<string, MediaInfo>;

export const fpsOf = (s: Settings) => s.fps_num / s.fps_den;
export const toFrame = (s: Settings, t: number) => Math.round(t * fpsOf(s));
export const toSeconds = (s: Settings, f: number) => (f * s.fps_den) / s.fps_num;
export const snap = (s: Settings, t: number) => toSeconds(s, toFrame(s, t));
export const clipEnd = (c: Clip) => c.start + c.duration;
export const speedOf = (c: Clip) => (c.content.type === "media" ? c.content.speed : 1);
export const durationOf = (tl: Timeline) =>
  tl.tracks.reduce((m, t) => t.clips.reduce((n, c) => Math.max(n, clipEnd(c)), m), 0);

const clamp = (v: number, lo = 0, hi = 1) => Math.min(hi, Math.max(lo, v));

export function ease(e: Easing, p: number): number {
  switch (e) {
    case "hold":
      return 0;
    case "ease_in":
      return p * p;
    case "ease_out":
      return 1 - (1 - p) * (1 - p);
    case "ease_in_out":
      return p * p * (3 - 2 * p);
    default:
      return p;
  }
}

export function interpolate(keys: Keyframe[], t: number): number | undefined {
  if (!keys.length) return undefined;
  if (t <= keys[0].time) return keys[0].value;
  for (let i = 0; i + 1 < keys.length; i++) {
    const a = keys[i];
    const b = keys[i + 1];
    if (t < b.time) {
      const p = (t - a.time) / Math.max(b.time - a.time, 1e-9);
      return a.value + (b.value - a.value) * ease(a.easing ?? "linear", p);
    }
  }
  return keys[keys.length - 1].value;
}

export function baseValue(c: Clip, name: string): number {
  switch (name) {
    case "x":
    case "y":
    case "scale":
    case "rotation":
    case "opacity":
      return c.transform[name];
    case "exposure":
    case "brightness":
    case "contrast":
    case "saturation":
    case "temperature":
      return c.color[name];
    case "blur":
      return c.effects.blur;
    case "volume_db":
    case "pan":
      return c.audio[name];
    default:
      return 0;
  }
}

export function prop(c: Clip, name: string, local: number): number {
  const keys = c.keyframes?.[name];
  return (keys && interpolate(keys, local)) ?? baseValue(c, name);
}

export interface Layer {
  clip_id: string;
  source_time: number;
  active_word: number | null;
  cx: number;
  cy: number;
  w: number;
  h: number;
  scale: number;
  rotation: number;
  opacity: number;
  window: [number, number, number, number];
  color: ColorAdjust;
  blur: number;
  vignette: number;
}

type Role = { incoming: boolean; kind: TransitionKind; p: number } | null;

function adjacentBefore(track: Track, i: number, s: Settings): number | null {
  return i > 0 && toFrame(s, clipEnd(track.clips[i - 1])) === toFrame(s, track.clips[i].start) ? i - 1 : null;
}

export function activeClips(track: Track, t: number, s: Settings): [number, Role][] {
  let i = -1;
  for (let k = 0; k < track.clips.length && track.clips[k].start <= t + EPS; k++) i = k;
  if (i < 0) return [];
  const clip = track.clips[i];
  if (t >= clipEnd(clip) - EPS) return [];
  const tr = clip.transition_in;
  if (tr) {
    const p = (t - clip.start) / Math.max(tr.duration, 1e-9);
    if (p < 1 - EPS) {
      const out: [number, Role][] = [];
      const prev = adjacentBefore(track, i, s);
      if (prev !== null) out.push([prev, { incoming: false, kind: tr.kind, p }]);
      out.push([i, { incoming: true, kind: tr.kind, p }]);
      return out;
    }
  }
  return [[i, null]];
}

export function layers(tl: Timeline, media: Catalog, t: number): Layer[] {
  const out: Layer[] = [];
  for (const track of tl.tracks) {
    if (track.hidden || track.kind === "audio") continue;
    for (const [i, role] of activeClips(track, t, tl.settings)) {
      const l = layer(tl, media, track.clips[i], t, role);
      if (l && l.opacity > 0) out.push(l);
    }
  }
  return out;
}

function layer(tl: Timeline, media: Catalog, clip: Clip, t: number, role: Role): Layer | null {
  const { width: cw, height: ch } = tl.settings;
  const local = t - clip.start;
  let cx = 0.5 + prop(clip, "x", local);
  let cy = 0.5 + prop(clip, "y", local);
  let scale = prop(clip, "scale", local);
  let opacity = prop(clip, "opacity", local);
  const window: Layer["window"] = [0, 0, 1, 1];
  const fx = clip.effects;
  if (fx.fade_in > 0) opacity *= clamp(local / fx.fade_in);
  if (fx.fade_out > 0) opacity *= clamp((clip.duration - local) / fx.fade_out);
  if (role) {
    const { p, incoming, kind } = role;
    if (incoming) {
      if (kind === "crossfade") opacity *= p;
      else if (kind === "dip") opacity *= Math.max(2 * p - 1, 0);
      else if (kind === "wipe_left") window[0] = 1 - p;
      else if (kind === "wipe_right") window[2] = p;
      else if (kind === "slide_left") cx += 1 - p;
      else if (kind === "slide_right") cx -= 1 - p;
      else if (kind === "zoom") {
        opacity *= p;
        scale *= 1.3 - 0.3 * p;
      }
    } else {
      if (kind === "dip") opacity *= Math.max(1 - 2 * p, 0);
      else if (kind === "slide_left") cx -= p;
      else if (kind === "slide_right") cx += p;
      else if (kind === "zoom") scale *= 1 + 0.3 * p;
    }
  }
  const tf = clip.transform;
  let source_time = local;
  let active_word: number | null = null;
  let w = 0;
  let h = 0;
  const c = clip.content;
  if (c.type === "media") {
    const info = media.get(c.media_id);
    if (!info || !info.width || !info.height) return null;
    source_time = c.source_in + local * c.speed;
    const sw = info.width * (1 - tf.crop_left - tf.crop_right);
    const sh = info.height * (1 - tf.crop_top - tf.crop_bottom);
    const fit = tf.fit === "contain" ? Math.min(cw / sw, ch / sh) : Math.max(cw / sw, ch / sh);
    w = sw * fit * scale;
    h = sh * fit * scale;
  } else if (c.type === "solid") {
    w = cw * scale;
    h = ch * scale;
  } else {
    if (c.style.highlight_color && c.words) {
      const n = c.words.findLastIndex((x) => x.start <= local + EPS);
      if (n >= 0) active_word = n;
    }
    const p = clamp(local / TEXT_ANIM);
    const e = ease("ease_out", p);
    if (c.style.animation === "fade") opacity *= p;
    else if (c.style.animation === "pop") {
      opacity *= Math.min(p * 3, 1);
      scale *= 0.7 + 0.3 * e;
    } else if (c.style.animation === "slide_up") {
      opacity *= p;
      cy += 0.03 * (1 - e);
    }
  }
  return {
    clip_id: clip.id,
    source_time,
    active_word,
    cx,
    cy,
    w,
    h,
    scale,
    rotation: prop(clip, "rotation", local),
    opacity,
    window,
    color: {
      exposure: prop(clip, "exposure", local),
      brightness: prop(clip, "brightness", local),
      contrast: prop(clip, "contrast", local),
      saturation: prop(clip, "saturation", local),
      temperature: prop(clip, "temperature", local),
      tint: clip.color.tint,
      shadows: clip.color.shadows,
      highlights: clip.color.highlights,
    },
    blur: prop(clip, "blur", local),
    vignette: fx.vignette,
  };
}

export const dbToGain = (db: number) => (db <= -60 ? 0 : 10 ** (db / 20));

export function trackAudible(tl: Timeline, track: Track): boolean {
  const solo = tl.tracks.some((t) => t.solo);
  return !track.muted && (!solo || track.solo) && track.kind !== "subtitle";
}

export function audioTail(tl: Timeline, track: Track, i: number): number {
  const next = track.clips[i + 1];
  return next?.transition_in && adjacentBefore(track, i + 1, tl.settings) === i ? next.transition_in.duration : 0;
}

export function clipGain(tl: Timeline, track: Track, i: number, t: number): number {
  const clip = track.clips[i];
  const a = clip.audio;
  if (a.muted) return 0;
  const local = t - clip.start;
  const tail = audioTail(tl, track, i);
  if (local < -EPS || local >= clip.duration + tail - EPS) return 0;
  let g = dbToGain(prop(clip, "volume_db", local));
  if (a.fade_in > 0) g *= clamp(local / a.fade_in);
  if (a.fade_out > 0) g *= clamp((clip.duration - local) / a.fade_out);
  if (clip.transition_in) g *= Math.sin((clamp(local / Math.max(clip.transition_in.duration, 1e-9)) * Math.PI) / 2);
  if (local > clip.duration && tail > 0) g *= Math.max(Math.cos(((local - clip.duration) / tail) * (Math.PI / 2)), 0);
  return g;
}
