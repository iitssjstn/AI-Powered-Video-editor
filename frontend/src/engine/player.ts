// Realtime playback of a timeline: media elements for decoding, Web Audio for the mix and
// WebGL for the picture. The audio clock is the master clock.
import { api } from "../lib/api";
import type { AudioProcessing, Clip, Timeline, Track } from "../types";
import { Compositor, type Drawable } from "./compositor";
import {
  type Catalog,
  audioTail,
  clipEnd,
  clipGain,
  dbToGain,
  durationOf,
  fpsOf,
  layers,
  prop,
  speedOf,
  toFrame,
  toSeconds,
  trackAudible,
} from "./eval";

const PRELOAD = 2.5;
const MAX_SIDE = 1280;

interface Voice {
  /** Missing for clips on audio tracks: those only need sound. */
  video: HTMLVideoElement | null;
  /** Missing when the clip is silent. Its own element unless the picture's sound is used as is. */
  sound: { element: HTMLMediaElement; gain: GainNode; pan: StereoPannerNode; trackPan: StereoPannerNode } | null;
  /** Changes when the elements have to be made again. */
  key: string;
}

const elements = (v: Voice) => [...new Set([v.video, v.sound?.element])].filter((e) => e != null);

const isActive = (p: AudioProcessing) => p.denoise > 0 || p.voice_enhance || p.normalize;

function parseColor(s: string): [number, number, number, number] {
  const n = (i: number) => parseInt(s.slice(i, i + 2), 16);
  return [n(1), n(3), n(5), s.length > 7 ? n(7) : 255];
}

export class Player {
  time = 0;
  playing = false;
  rate = 1;
  onTime: (t: number) => void = () => {};
  onState: (playing: boolean) => void = () => {};
  levels: { master: number; tracks: Map<string, number> } = { master: 0, tracks: new Map() };

  private tl: Timeline | null = null;
  private media: Catalog = new Map();
  private compositor: Compositor | null = null;
  private audio: AudioContext | null = null;
  private master!: GainNode;
  private meter!: AnalyserNode;
  private tracks = new Map<string, { gain: GainNode; meter: AnalyserNode }>();
  private voices = new Map<string, Voice>();
  private images = new Map<string, HTMLImageElement>();
  private sprites = new Map<string, ImageBitmap | null>();
  private startedAt = 0;
  private startedFrom = 0;
  private raf = 0;
  private dirty = true;
  private pending = 0;

  attach(canvas: HTMLCanvasElement) {
    this.compositor = new Compositor(canvas);
    this.resize();
    const loop = () => {
      this.raf = requestAnimationFrame(loop);
      this.tick();
    };
    loop();
  }

  detach() {
    cancelAnimationFrame(this.raf);
    this.pause();
    for (const id of [...this.voices.keys()]) this.drop(id);
    void this.audio?.close();
    this.audio = null;
    this.tracks.clear();
    this.compositor = null;
  }

  load(tl: Timeline, media: Catalog) {
    const old = this.tl?.settings;
    this.tl = tl;
    this.media = media;
    if (!old || old.width !== tl.settings.width || old.height !== tl.settings.height) this.resize();
    this.dirty = true;
  }

  private resize() {
    if (!this.tl || !this.compositor) return;
    const { width, height } = this.tl.settings;
    const k = Math.min(1, MAX_SIDE / Math.max(width, height));
    this.compositor.canvas.width = Math.round(width * k);
    this.compositor.canvas.height = Math.round(height * k);
    this.dirty = true;
  }

  get duration() {
    return this.tl ? durationOf(this.tl) : 0;
  }

  private ensureAudio() {
    if (this.audio) return this.audio;
    const a = new AudioContext({ sampleRate: 48000 });
    this.master = a.createGain();
    this.meter = a.createAnalyser();
    this.meter.fftSize = 1024;
    // Same job as the limiter in the export: catch peaks, leave the rest alone.
    const limit = a.createDynamicsCompressor();
    limit.threshold.value = -1;
    limit.knee.value = 0;
    limit.ratio.value = 20;
    limit.attack.value = 0.002;
    limit.release.value = 0.06;
    this.master.connect(limit).connect(this.meter).connect(a.destination);
    this.audio = a;
    return a;
  }

  private trackNode(id: string) {
    let t = this.tracks.get(id);
    if (!t) {
      const a = this.ensureAudio();
      t = { gain: a.createGain(), meter: a.createAnalyser() };
      t.meter.fftSize = 512;
      t.gain.connect(t.meter).connect(this.master);
      this.tracks.set(id, t);
    }
    return t;
  }

  async play() {
    if (this.playing || !this.tl) return;
    const a = this.ensureAudio();
    if (this.time >= this.duration - 0.01) this.time = 0;
    await a.resume();
    this.playing = true;
    this.startedAt = a.currentTime;
    this.startedFrom = this.time;
    this.onState(true);
  }

  pause() {
    if (!this.playing) return;
    this.playing = false;
    for (const v of this.voices.values()) for (const e of elements(v)) e.pause();
    if (this.tl) this.time = toSeconds(this.tl.settings, toFrame(this.tl.settings, this.time));
    this.dirty = true;
    this.onState(false);
    this.onTime(this.time);
  }

  toggle() {
    if (this.playing) this.pause();
    else void this.play();
  }

  setRate(rate: number) {
    if (this.playing && this.audio) {
      this.startedFrom = this.time;
      this.startedAt = this.audio.currentTime;
    }
    this.rate = rate;
  }

  seek(t: number) {
    if (!this.tl) return;
    const s = this.tl.settings;
    this.time = Math.max(0, toSeconds(s, toFrame(s, Math.min(t, Math.max(this.duration, t)))));
    if (this.audio) {
      this.startedAt = this.audio.currentTime;
      this.startedFrom = this.time;
    }
    this.dirty = true;
    this.onTime(this.time);
  }

  /** Resolves when the paused picture is complete. */
  async settled() {
    for (let i = 0; i < 600; i++) {
      await new Promise((r) => requestAnimationFrame(r));
      if (!this.dirty && !this.pending) return;
    }
    throw new Error("het beeld werd niet volledig geladen");
  }

  private voice(clip: Clip, track: Track): Voice | null {
    if (clip.content.type !== "media") return null;
    const id = clip.content.media_id;
    const p = clip.audio.processing;
    const audible = !!this.media.get(id)?.has_audio && !clip.audio.muted;
    const url = audible && isActive(p) ? api.processedAudio(id, p) : "";
    const picture = track.kind !== "audio";
    const key = `${id}|${picture}|${audible}|${url}|${track.id}`;
    const old = this.voices.get(clip.id);
    if (old?.key === key) return old;
    if (old) this.drop(clip.id);
    let video: HTMLVideoElement | null = null;
    if (picture) {
      video = document.createElement("video");
      video.preload = "auto";
      video.playsInline = true;
      video.muted = !audible || !!url;
      video.src = api.file(id, "preview");
      video.addEventListener("seeked", () => (this.dirty = true));
      video.addEventListener("loadeddata", () => (this.dirty = true));
    }
    let sound: Voice["sound"] = null;
    if (audible) {
      const a = this.ensureAudio();
      // An audio element does not decode the picture, which saves a lot of work.
      const element = video && !url ? video : new Audio(url || api.file(id, "preview"));
      element.preload = "auto";
      sound = { element, gain: a.createGain(), pan: a.createStereoPanner(), trackPan: a.createStereoPanner() };
      sound.gain.gain.value = 0;
      a.createMediaElementSource(element).connect(sound.gain).connect(sound.pan).connect(sound.trackPan).connect(this.trackNode(track.id).gain);
    }
    const v = { video, sound, key };
    this.voices.set(clip.id, v);
    return v;
  }

  private drop(id: string) {
    const v = this.voices.get(id);
    if (!v) return;
    v.sound?.trackPan.disconnect();
    for (const e of elements(v)) {
      e.pause();
      e.removeAttribute("src");
      e.load();
    }
    this.voices.delete(id);
  }

  private image(id: string) {
    let img = this.images.get(id);
    if (!img) {
      img = new Image();
      img.src = api.file(id, "preview");
      img.onload = () => (this.dirty = true);
      this.images.set(id, img);
    }
    return img.complete && img.naturalWidth ? img : null;
  }

  /** Text drawn by the export engine at the resolution of this canvas. */
  private sprite(clip: Clip, active: number | null): { key: string; bitmap: ImageBitmap } | null {
    const c = clip.content;
    if (c.type !== "text" || !this.compositor) return null;
    const { width, height } = this.compositor.canvas;
    const scale = Math.min(6, Math.max(0.1, clip.transform.scale));
    const body = { text: c.text, style: c.style, words: active === null ? [] : (c.words ?? []), active, width, height, scale };
    const key = JSON.stringify(body);
    const hit = this.sprites.get(key);
    if (hit) return { key, bitmap: hit };
    if (hit === undefined) {
      this.sprites.set(key, null);
      this.pending++;
      api
        .sprite(body)
        .then((b) => createImageBitmap(b, { premultiplyAlpha: "premultiply", colorSpaceConversion: "none" }))
        .then((b) => {
          if (this.sprites.size > 400) for (const k of [...this.sprites.keys()].slice(0, 100)) this.sprites.delete(k);
          this.sprites.set(key, b);
        })
        .catch(() => this.sprites.delete(key))
        .finally(() => {
          this.pending--;
          this.dirty = true;
        });
    }
    return null;
  }

  private tick() {
    const { tl, compositor } = this;
    if (!tl || !compositor) return;
    if (this.playing) {
      this.time = this.startedFrom + (this.audio!.currentTime - this.startedAt) * this.rate;
      if (this.time >= this.duration) {
        this.time = this.duration;
        this.pause();
        return;
      }
      this.onTime(this.time);
    }
    this.syncMedia(tl);
    this.readLevels();
    if (this.playing || this.dirty) this.draw(tl, compositor);
  }

  /** Keeps the media elements that are needed now or soon, at the right position. */
  private syncMedia(tl: Timeline) {
    const t = this.time;
    const wanted = new Set<string>();
    const half = 0.5 / fpsOf(tl.settings);
    for (const track of tl.tracks) {
      if (track.kind === "subtitle") continue;
      const audible = trackAudible(tl, track);
      track.clips.forEach((clip, i) => {
        if (clip.content.type !== "media") return;
        const end = clipEnd(clip) + audioTail(tl, track, i);
        if (t < clip.start - PRELOAD || t >= end) return;
        const info = this.media.get(clip.content.media_id);
        if (!info || info.kind === "image") return;
        if ((track.kind === "audio" || track.hidden) && !audible) return;
        const v = this.voice(clip, track);
        if (!v) return;
        wanted.add(clip.id);
        const speed = speedOf(clip);
        const active = t >= clip.start - 1e-6;
        // Just under half a frame in: the export picks the source frame nearest to the output
        // frame, and the earlier one when two are equally near.
        const offset = this.playing && active ? 0 : half * speed - 0.001;
        const target = Math.min(clip.content.source_in + (Math.max(t, clip.start) - clip.start) * speed + offset, info.duration - 0.001);
        for (const e of elements(v)) {
          if (e.readyState < 1) continue;
          const rate = Math.min(16, Math.max(0.0625, speed * this.rate));
          if (this.playing && active) {
            const drift = target - e.currentTime;
            if (e.paused) {
              if (Math.abs(drift) > 0.03) e.currentTime = target;
              e.playbackRate = rate;
              if (target < info.duration - 0.05) void e.play().catch(() => {});
            } else if (Math.abs(drift) > 0.25 && !e.seeking) e.currentTime = target;
            // Small differences are corrected by playing slightly faster or slower: a picture can
            // take more of that than sound, where it would be heard.
            else {
              const most = e === v.sound?.element ? 0.04 : 0.2;
              e.playbackRate = Math.abs(drift) > 0.012 ? rate * (1 + Math.max(-most, Math.min(most, drift * 4))) : rate;
            }
          } else {
            if (!e.paused) e.pause();
            if (Math.abs(e.currentTime - target) > 0.001 && !e.seeking) {
              e.currentTime = target;
              this.dirty = true;
            }
          }
        }
        if (!v.sound) return;
        const g = audible && active ? clipGain(tl, track, i, t) : 0;
        v.sound.gain.gain.setTargetAtTime(this.playing ? g : 0, this.audio!.currentTime, 0.008);
        v.sound.pan.pan.value = prop(clip, "pan", t - clip.start);
        v.sound.trackPan.pan.value = track.pan;
      });
      const node = this.tracks.get(track.id);
      if (node) node.gain.gain.value = dbToGain(track.volume_db);
    }
    if (this.audio) this.master.gain.value = dbToGain(tl.master_volume_db);
    for (const id of [...this.voices.keys()]) if (!wanted.has(id)) this.drop(id);
  }

  private draw(tl: Timeline, comp: Compositor) {
    const clips = new Map(tl.tracks.flatMap((t) => t.clips.map((c) => [c.id, c] as const)));
    const ratio = comp.canvas.width / tl.settings.width;
    const items: Drawable[] = [];
    let complete = true;
    for (const l of layers(tl, this.media, this.time)) {
      const clip = clips.get(l.clip_id)!;
      const tf = clip.transform;
      const flip: [boolean, boolean] = [tf.flip_h, tf.flip_v];
      const c = clip.content;
      if (c.type === "solid") items.push({ layer: l, key: c.color, source: parseColor(c.color), crop: [0, 0, 1, 1], flip, key_color: clip.effects.chroma_key });
      else if (c.type === "text") {
        const s = this.sprite(clip, l.active_word);
        if (!s) {
          complete = false;
          continue;
        }
        const k = l.scale / Math.min(6, Math.max(0.1, tf.scale)) / ratio;
        items.push({ layer: { ...l, w: s.bitmap.width * k, h: s.bitmap.height * k }, key: s.key, source: s.bitmap, crop: [0, 0, 1, 1], flip });
      } else {
        const crop: Drawable["crop"] = [tf.crop_left, tf.crop_top, 1 - tf.crop_left - tf.crop_right, 1 - tf.crop_top - tf.crop_bottom];
        if (this.media.get(c.media_id)?.kind === "image") {
          const img = this.image(c.media_id);
          if (img) items.push({ layer: l, key: c.media_id, source: img, crop, flip, key_color: clip.effects.chroma_key });
          else complete = false;
        } else {
          const v = this.voices.get(clip.id)?.video;
          if (v && v.readyState >= 2) items.push({ layer: l, key: null, source: v, crop, flip, key_color: clip.effects.chroma_key });
          if (!v || v.readyState < 2 || (!this.playing && v.seeking)) complete = false;
        }
      }
    }
    const bg = parseColor(tl.settings.background);
    // While seeking, keep the previous picture instead of flashing black.
    if (complete || this.playing || !items.length) comp.render(items, [bg[0], bg[1], bg[2]], ratio);
    if (complete) this.dirty = false;
  }

  private readLevels() {
    if (!this.audio) return;
    const read = (n: AnalyserNode) => {
      const d = new Float32Array(n.fftSize);
      n.getFloatTimeDomainData(d);
      return d.reduce((m, v) => Math.max(m, Math.abs(v)), 0);
    };
    this.levels.master = read(this.meter);
    for (const [id, t] of this.tracks) this.levels.tracks.set(id, read(t.meter));
  }
}

export const player = new Player();
