import { ArrowDownToLine, Diamond, Eye, EyeOff, FoldHorizontal, Lock, Magnet, Merge, Plus, Scissors, Trash2, Unlock, Volume2, VolumeX, ZoomIn, ZoomOut, AudioLines, Flag, Link2, Unlink2, Radio, SkipForward } from "lucide-react";
import { memo, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Mark } from "../engine/live";
import { player } from "../engine/player";
import { clipEnd, dbToGain, durationOf, snap, speedOf } from "../engine/eval";
import { api, type Command } from "../lib/api";
import { clock } from "../lib/format";
import { LIVE_SPEEDS, type LiveSpeed, addMedia, edit, isLive, leaders, removeSelected, selection, setLiveSpeed, split, stopLive, toast, useStore, withLinked } from "../store";
import type { Clip, Media, Timeline as Doc, Track } from "../types";

const HEAD = 176;
const HEIGHT = { video: 58, audio: 48, subtitle: 34 };
const waves = new Map<string, Uint8Array | null>();

/** Picture on top with the highest layer first, sound below. */
export const displayOrder = (tracks: Track[]) => [...tracks.filter((t) => t.kind !== "audio").reverse(), ...tracks.filter((t) => t.kind === "audio")];

/** What a drag currently looks like; the server only hears about it on release. */
interface Drag {
  kind: "move" | "start" | "end";
  ids: string[];
  /** The clip that is dragged. */
  anchor: Clip;
  delta: number;
  track?: string;
}

function snapPoints(tl: Doc, skip: Set<string>, time: number) {
  const pts = [0, time, ...tl.markers.map((m) => m.time)];
  for (const t of tl.tracks) for (const c of t.clips) if (!skip.has(c.id)) pts.push(c.start, clipEnd(c));
  return pts;
}

function Waveform({ clip, width, height, left }: { clip: Clip; width: number; height: number; left: number }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const id = clip.content.type === "media" ? clip.content.media_id : "";
  const [data, setData] = useState(waves.get(id));
  useEffect(() => {
    if (!id || waves.get(id)) return setData(waves.get(id));
    let live = true;
    api
      .waveform(id)
      .then((w) => {
        waves.set(id, w);
        if (live) setData(w);
      })
      .catch(() => {});
    return () => void (live = false);
  }, [id]);
  useEffect(() => {
    const c = ref.current;
    if (!c || !data || clip.content.type !== "media") return;
    const dpr = devicePixelRatio;
    c.width = width * dpr;
    c.height = height * dpr;
    const g = c.getContext("2d")!;
    g.fillStyle = getComputedStyle(c).color;
    const total = clip.duration * speedOf(clip) * 50;
    const from = clip.content.source_in * 50;
    const whole = +c.dataset.whole!;
    const gain = clip.audio.muted ? 0 : dbToGain(clip.audio.volume_db);
    for (let x = 0; x < c.width; x++) {
      const a = from + ((left + x / dpr) / whole) * total;
      const b = Math.max(a + 1, from + ((left + (x + 1) / dpr) / whole) * total);
      let peak = 0;
      for (let i = Math.floor(a); i < b; i++) peak = Math.max(peak, data[i] ?? 0);
      const h = Math.max(dpr, Math.min(1, (peak / 255) * gain) * c.height);
      g.fillRect(x, c.height - h, 1, h);
    }
  });
  return <canvas ref={ref} data-whole={clip.duration * useStore((s) => s.zoom)} className="pointer-events-none absolute bottom-0 text-ink/45" style={{ left, width, height }} />;
}

function Filmstrip({ clip, media, zoom, from, to }: { clip: Clip; media: Media; zoom: number; from: number; to: number }) {
  const f = media.filmstrip;
  if (!f || clip.content.type !== "media") return null;
  const h = 40;
  const w = (f.tile_width / f.tile_height) * h;
  const rows = Math.ceil(f.count / f.columns);
  const out = [];
  for (let i = Math.max(0, Math.floor(from / w)); i * w < to; i++) {
    const at = clip.content.source_in + ((i * w) / zoom) * clip.content.speed;
    const n = Math.min(f.count - 1, Math.max(0, Math.floor(at / f.interval)));
    out.push(
      <div
        key={i}
        className="absolute top-4"
        style={{
          left: i * w,
          width: w,
          height: h,
          backgroundImage: `url(${api.file(media.id, "filmstrip")})`,
          backgroundSize: `${f.columns * w}px ${rows * h}px`,
          backgroundPosition: `${-(n % f.columns) * w}px ${-Math.floor(n / f.columns) * h}px`,
        }}
      />,
    );
  }
  return <>{out}</>;
}

const ClipView = memo(function ClipView(p: {
  clip: Clip;
  track: Track;
  media?: Media;
  zoom: number;
  selected: boolean;
  /** Visible part of the timeline in pixels. */
  view: [number, number];
  onDown: (e: React.PointerEvent, clip: Clip, kind: Drag["kind"]) => void;
  ghost?: { start: number; end: number };
  mark?: Mark;
  /** Milliseconds over which the clip slides to its place. */
  glide?: number;
}) {
  const { clip, track, media, zoom } = p;
  const start = p.ghost?.start ?? clip.start;
  const end = p.ghost?.end ?? clipEnd(clip);
  const left = start * zoom;
  const width = Math.max(2, (end - start) * zoom);
  const from = Math.max(0, p.view[0] - left);
  const to = Math.min(width, p.view[1] - left);
  const c = clip.content;
  const name = clip.name || (c.type === "text" ? c.text : c.type === "solid" ? "Kleurvlak" : (media?.name ?? "Ontbrekend bestand"));
  const color = c.type === "text" ? "bg-text" : track.kind === "audio" ? "bg-audio" : "bg-video";
  const wave = media?.probe.info.has_audio && (track.kind === "audio" || !clip.audio.muted);
  return (
    <div
      data-clip={clip.id}
      title={name}
      className={`absolute inset-y-0.5 overflow-hidden rounded-[5px] ${color} ${p.selected ? "z-10 ring-2 ring-accent" : "ring-1 ring-black/30"} ${track.locked ? "opacity-60" : "cursor-grab"}`}
      data-mark={p.mark}
      style={{ left, width, transition: p.glide ? `left ${p.glide}ms ease-in-out, width ${p.glide}ms ease-in-out` : undefined }}
      onPointerDown={(e) => p.onDown(e, clip, "move")}
    >
      {track.kind === "video" && media && <Filmstrip clip={clip} media={media} zoom={zoom} from={from} to={to} />}
      {wave && to > from && <Waveform clip={clip} left={Math.floor(from)} width={Math.ceil(to - from)} height={track.kind === "audio" ? 30 : 14} />}
      {width > 26 && (
        <div className={`pointer-events-none relative truncate px-1.5 text-[11px] leading-4 font-medium ${track.kind === "subtitle" ? "leading-[29px]" : ""}`} style={{ marginLeft: Math.min(from, Math.max(0, width - 60)) }}>
          {clip.link && <Link2 size={10} className="mr-1 inline opacity-60" />}
          {speedOf(clip) !== 1 && `${speedOf(clip)}× `}
          {name}
        </div>
      )}
      {clip.transition_in && (
        <div className="pointer-events-none absolute inset-y-0 left-0 border-r border-ink/50 bg-linear-to-br from-ink/45 from-50% to-transparent to-50%" style={{ width: clip.transition_in.duration * zoom }} />
      )}
      {p.selected &&
        [...new Set(Object.values(clip.keyframes ?? {}).flatMap((k) => k.map((x) => x.time)))].map((t) => (
          <Diamond key={t} className="pointer-events-none absolute bottom-0.5 size-2.5 -translate-x-1/2 fill-accent text-accent" style={{ left: t * zoom }} />
        ))}
      {!track.locked && width > 12 && (
        <>
          <div className="absolute inset-y-0 left-0 w-1.5 cursor-ew-resize hover:bg-ink/50" onPointerDown={(e) => p.onDown(e, clip, "start")} />
          <div className="absolute inset-y-0 right-0 w-1.5 cursor-ew-resize hover:bg-ink/50" onPointerDown={(e) => p.onDown(e, clip, "end")} />
        </>
      )}
    </div>
  );
});

function TrackHead({ track }: { track: Track }) {
  const set = (patch: object) => void edit([{ type: "update_track", track_id: track.id, ...patch }]);
  const audible = track.kind !== "subtitle";
  return (
    <div className="flex items-center gap-0.5 border-b border-line bg-panel pr-1 pl-2" style={{ height: HEIGHT[track.kind] }}>
      <input
        key={track.name}
        defaultValue={track.name}
        aria-label="Naam van de track"
        className="min-w-0 flex-1 truncate rounded bg-transparent px-1 text-xs font-medium"
        onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
        onBlur={(e) => e.target.value.trim() && e.target.value !== track.name && set({ name: e.target.value })}
      />
      {track.kind !== "audio" && (
        <button className="tool size-6" title={track.hidden ? "Tonen" : "Verbergen"} aria-pressed={track.hidden} onClick={() => set({ hidden: !track.hidden })}>
          {track.hidden ? <EyeOff size={14} /> : <Eye size={14} />}
        </button>
      )}
      {audible && (
        <button className="tool size-6" title={track.muted ? "Geluid aan" : "Dempen"} aria-pressed={track.muted} onClick={() => set({ muted: !track.muted })}>
          {track.muted ? <VolumeX size={14} /> : <Volume2 size={14} />}
        </button>
      )}
      <button className="tool size-6" title={track.locked ? "Ontgrendelen" : "Vergrendelen"} aria-pressed={track.locked} onClick={() => set({ locked: !track.locked })}>
        {track.locked ? <Lock size={14} /> : <Unlock size={14} />}
      </button>
      <button
        className="tool size-6"
        title="Track verwijderen"
        onClick={() => {
          if (!track.clips.length || confirm(`Track “${track.name}” met ${track.clips.length} clips verwijderen?`)) void edit([{ type: "remove_track", track_id: track.id }]);
        }}
      >
        <Trash2 size={14} />
      </button>
    </div>
  );
}

function Ruler({ width, zoom, left }: { width: number; zoom: number; left: number }) {
  const step = [0.1, 0.5, 1, 2, 5, 10, 30, 60, 120, 300, 600, 1800, 3600].find((s) => s * zoom >= 70) ?? 7200;
  const out = [];
  for (let i = Math.floor(left / zoom / step); i * step * zoom < left + width; i++) {
    const t = i * step;
    out.push(
      <span key={i} className="pointer-events-none absolute bottom-0 border-l border-line pb-1.5 pl-1 font-mono text-[10px] text-dim" style={{ left: t * zoom }}>
        {step < 1 ? `${clock(Math.floor(t))}.${Math.round((t % 1) * 10)}` : clock(t)}
      </span>,
    );
  }
  return <>{out}</>;
}

function Playhead() {
  const time = useStore((s) => s.time);
  const zoom = useStore((s) => s.zoom);
  const live = useStore((s) => s.live);
  return (
    <div className="pointer-events-none absolute inset-y-0 z-20 w-px bg-accent" style={{ left: HEAD + time * zoom, transition: live ? `left ${Math.min(220, live.ms * 0.5)}ms ease-out` : undefined }}>
      <div className="sticky top-0 -ml-[5px] h-2.5 w-[11px] rounded-b-sm bg-accent" />
    </div>
  );
}

function Toolbar() {
  const { snapping, zoom, selected } = useStore();
  const none = !selected.length;
  const chosen = selection();
  const media = useStore((s) => s.media);
  const embedded = chosen.filter(
    ({ track, clip: c }) => track.kind === "video" && c.content.type === "media" && !c.audio.muted && media.find((m) => c.content.type === "media" && m.id === c.content.media_id)?.probe.info.has_audio,
  );
  const linked = chosen.length > 0 && chosen.every((x) => x.clip.link);
  const add = (kind: string) => void edit([{ type: "add_track", kind }]);
  const setZoom = (z: number) => useStore.setState({ zoom: Math.min(800, Math.max(0.5, z)) });
  return (
    <div className="flex h-10 items-center gap-0.5 border-b border-line bg-panel px-2">
      <button className="tool" title="Splitsen (S)" onClick={split}>
        <Scissors size={16} />
      </button>
      <button className="tool" title="Verwijderen (Delete)" disabled={none} onClick={() => removeSelected(false)}>
        <Trash2 size={16} />
      </button>
      <button className="tool" title="Verwijderen en gat sluiten (Shift+Delete)" disabled={none} onClick={() => removeSelected(true)}>
        <FoldHorizontal size={16} />
      </button>
      <button className="tool" title="Samenvoegen" disabled={selected.length < 2} onClick={() => void edit([{ type: "merge_clips", clip_ids: selected }])}>
        <Merge size={16} />
      </button>
      <button className="tool" title="Geluid op een eigen track zetten" disabled={!embedded.length} onClick={() => void edit(embedded.map(({ clip }) => ({ type: "detach_audio", clip_id: clip.id })))}>
        <AudioLines size={16} />
      </button>
      <button
        className="tool"
        title={linked ? "Beeld en geluid ontkoppelen" : "Clips koppelen, zodat ze samen bewegen"}
        disabled={!linked && selected.length < 2}
        aria-pressed={linked}
        onClick={() => void edit([{ type: "set_link", clip_ids: selected, linked: !linked }])}
      >
        {linked ? <Unlink2 size={16} /> : <Link2 size={16} />}
      </button>
      <button className="tool" title="Marker plaatsen (M)" onClick={addMarker}>
        <Flag size={16} />
      </button>
      <button className="tool" title="Magnetisch uitlijnen (N)" aria-pressed={snapping} onClick={() => useStore.setState({ snapping: !snapping })}>
        <Magnet size={16} />
      </button>
      <div className="mx-2 h-5 w-px bg-line" />
      {[["video", "Video"], ["audio", "Audio"], ["subtitle", "Ondertitels"]].map(([k, l]) => (
        <button key={k} className="flex h-7 items-center gap-1 rounded-md px-2 text-xs text-dim hover:bg-raised hover:text-ink" title={`${l}track toevoegen`} onClick={() => add(k)}>
          <Plus size={13} />
          {l}
        </button>
      ))}
      <div className="flex-1" />
      <LiveControl />
      <button className="tool" title="Uitzoomen (-)" onClick={() => setZoom(zoom / 1.5)}>
        <ZoomOut size={16} />
      </button>
      <input type="range" aria-label="Zoom van de tijdlijn" className="w-28" min={Math.log(0.5)} max={Math.log(800)} step={0.01} value={Math.log(zoom)} onChange={(e) => setZoom(Math.exp(+e.target.value))} />
      <button className="tool" title="Inzoomen (+)" onClick={() => setZoom(zoom * 1.5)}>
        <ZoomIn size={16} />
      </button>
    </div>
  );
}

function LiveControl() {
  const live = useStore((s) => s.live);
  const speed = useStore((s) => s.liveSpeed);
  return (
    <div className="mr-2 flex min-w-0 items-center gap-2 text-xs">
      {live && (
        <>
          <span className="max-w-80 truncate font-medium" role="status" data-testid="live">
            {live.label}
          </span>
          <button className="btn h-7 px-2 text-xs" onClick={() => void stopLive()}>
            <SkipForward size={13} /> Overslaan
          </button>
        </>
      )}
      <label className="flex items-center gap-1 text-dim" title="Laat zien hoe de AI monteert">
        <Radio size={14} className={live ? "animate-pulse text-bad" : ""} />
        <span className="hidden xl:inline">Live meekijken</span>
        <select className="h-7 rounded-md bg-raised px-1 text-ink" aria-label="Live meekijken" value={speed} onChange={(e) => setLiveSpeed(e.target.value as LiveSpeed)}>
          {Object.entries(LIVE_SPEEDS).map(([k, [l]]) => (
            <option key={k} value={k}>
              {l}
            </option>
          ))}
        </select>
      </label>
    </div>
  );
}

export function addMarker() {
  const label = prompt("Naam van de marker");
  if (label !== null) void edit([{ type: "add_marker", time: useStore.getState().time, label }]);
}

export function Timeline() {
  const project = useStore((s) => s.project)!;
  const media = useStore((s) => s.media);
  const zoom = useStore((s) => s.zoom);
  const selected = useStore((s) => s.selected);
  const playing = useStore((s) => s.playing);
  const live = useStore((s) => s.live);
  const tl = live?.timeline ?? project.timeline;
  const scroller = useRef<HTMLDivElement>(null);
  const [view, setView] = useState<[number, number]>([0, 2000]);
  const [drag, setDrag] = useState<Drag | null>(null);
  const [line, setLine] = useState<number | null>(null);
  const tracks = displayOrder(tl.tracks);
  const total = Math.max(durationOf(tl) + 30, view[1] / zoom);
  const byId = new Map(media.map((m) => [m.id, m]));

  const measure = () => {
    const e = scroller.current;
    if (!e) return;
    setView([Math.max(0, e.scrollLeft - 200), e.scrollLeft + e.clientWidth - HEAD + 200]);
    if (useStore.getState().viewWidth !== e.clientWidth - HEAD) useStore.setState({ viewWidth: e.clientWidth - HEAD });
  };
  useEffect(() => {
    const o = new ResizeObserver(measure);
    o.observe(scroller.current!);
    return () => o.disconnect();
  }, []);

  // Zooming keeps the playhead in place on screen.
  const before = useRef(zoom);
  useLayoutEffect(() => {
    const e = scroller.current!;
    const t = useStore.getState().time;
    e.scrollLeft += t * (zoom - before.current);
    before.current = zoom;
    measure();
  }, [zoom]);

  // The camera follows the razor.
  useEffect(() => {
    const e = scroller.current!;
    if (!live) return;
    const x = live.time * useStore.getState().zoom - e.scrollLeft;
    const width = e.clientWidth - HEAD;
    if (durationOf(live.timeline) * useStore.getState().zoom <= width) return void (e.scrollLeft = 0);
    if (x < width * 0.1 || x > width * 0.85) e.scrollTo({ left: live.time * useStore.getState().zoom - width * 0.4, behavior: live.ms > 250 ? "smooth" : "auto" });
  }, [live]);

  useEffect(() => {
    if (!playing) return;
    return useStore.subscribe((s) => {
      const e = scroller.current!;
      const x = s.time * s.zoom;
      if (x < e.scrollLeft || x > e.scrollLeft + e.clientWidth - HEAD - 40) e.scrollLeft = x - 60;
    });
  }, [playing]);

  useEffect(() => {
    const e = scroller.current!;
    const wheel = (ev: WheelEvent) => {
      if (!ev.ctrlKey && !ev.metaKey) return;
      ev.preventDefault();
      useStore.setState((s) => ({ zoom: Math.min(800, Math.max(0.5, s.zoom * Math.exp(-ev.deltaY / 300))) }));
    };
    e.addEventListener("wheel", wheel, { passive: false });
    return () => e.removeEventListener("wheel", wheel);
  }, []);

  const timeAt = (clientX: number) => {
    const e = scroller.current!;
    return Math.max(0, (clientX - e.getBoundingClientRect().left - HEAD + e.scrollLeft) / useStore.getState().zoom);
  };

  const scrub = (e: React.PointerEvent) => {
    if (e.button) return;
    if (isLive()) return void stopLive();
    player.pause();
    player.seek(timeAt(e.clientX));
    const move = (m: PointerEvent) => player.seek(timeAt(m.clientX));
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  const onDown = useRef((e: React.PointerEvent, clip: Clip, kind: Drag["kind"]) => {
    if (e.button) return;
    e.stopPropagation();
    if (isLive()) return void stopLive();
    const st = useStore.getState();
    const doc = st.project!.timeline;
    const track = doc.tracks.find((t) => t.clips.some((c) => c.id === clip.id))!;
    let ids = st.selected;
    // Linked clips are selected together; the clicked one comes first.
    const group = withLinked([clip.id]);
    if (e.shiftKey || e.ctrlKey || e.metaKey) ids = ids.includes(clip.id) ? ids.filter((i) => !group.includes(i)) : [...ids, ...group];
    else if (!ids.includes(clip.id) || kind !== "move") ids = group;
    useStore.setState({ selected: ids });
    if (track.locked || !ids.includes(clip.id)) return;

    const list = doc.tracks.flatMap((t) => (t.locked ? [] : t.clips.filter((c) => ids.includes(c.id))));
    const points = snapPoints(doc, new Set(ids), st.time);
    const x0 = e.clientX;
    let now: Drag | null = null;
    const move = (m: PointerEvent) => {
      if (!now && Math.abs(m.clientX - x0) < 4 && Math.abs(m.clientY - e.clientY) < 6) return;
      const { zoom, snapping } = useStore.getState();
      let delta = (m.clientX - x0) / zoom;
      const edges = kind === "move" ? list.flatMap((c) => [c.start, clipEnd(c)]) : [kind === "start" ? clip.start : clipEnd(clip)];
      let guide: number | null = null;
      if (snapping && !m.altKey) {
        let best = 8 / zoom;
        for (const p of points)
          for (const edge of edges) {
            const d = p - (edge + delta);
            if (Math.abs(d) < Math.abs(best)) {
              best = d;
              guide = p;
            }
          }
        if (guide !== null) delta += best;
      }
      if (kind === "move") delta = Math.max(delta, -Math.min(...list.map((c) => c.start)));
      const over = document.elementsFromPoint(m.clientX, m.clientY).find((n) => (n as HTMLElement).dataset?.track) as HTMLElement | undefined;
      const target = doc.tracks.find((t) => t.id === over?.dataset.track);
      const fits = kind === "move" && ids.length === group.length && target && !target.locked && (target.kind === track.kind || (track.kind === "subtitle" && target.kind === "video" && clip.content.type === "text"));
      setLine(guide);
      setDrag((now = { kind, ids, anchor: clip, delta, track: fits ? target.id : undefined }));
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      setLine(null);
      if (!now) return;
      const { delta, track: to } = now;
      const s = doc.settings;
      let cmds: Command[];
      if (kind === "move") {
        // Towards the movement first, so moved clips do not overwrite each other.
        // For linked clips one command is enough, given for the clip that was dragged.
        cmds = leaders([clip, ...list.filter((c) => c !== clip)].map((c) => ({ clip: c })))
          .map((x) => x.clip)
          .sort((a, b) => (delta > 0 ? b.start - a.start : a.start - b.start))
          .map((c) => ({ type: "move_clip", clip_id: c.id, start: snap(s, c.start + delta), ...(to ? { track_id: to } : {}) }));
        if (!to && Math.abs(delta) < 0.4 / (s.fps_num / s.fps_den)) cmds = [];
      } else cmds = [{ type: "trim_clip", clip_id: clip.id, [kind]: snap(s, Math.max(0, (kind === "start" ? clip.start : clipEnd(clip)) + delta)) }];
      void edit(cmds).finally(() => setDrag(null));
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  }).current;

  const drop = (e: React.DragEvent, track: Track) => {
    e.preventDefault();
    const m = byId.get(e.dataTransfer.getData("cutline/media"));
    if (!m) return;
    if (track.locked) return toast("Deze track is vergrendeld.", true);
    const fits = (m.probe.info.kind === "audio") === (track.kind === "audio") || (track.kind === "audio" && m.probe.info.has_audio);
    if (!fits || track.kind === "subtitle") return toast("Dit bestand past niet op deze track.", true);
    const at = timeAt(e.clientX);
    if (track.kind === "audio") void edit([{ type: "add_media", track_id: track.id, media_id: m.id, start: snap(tl.settings, at) }]);
    else void addMedia(m, track.id, track.clips.length ? at : 0, e.shiftKey);
  };

  const ghost = (c: Clip) => {
    if (!drag?.ids.includes(c.id)) return undefined;
    const end = clipEnd(c);
    // Linked clips only follow at the edge they share.
    const shared = (a: number, b: number) => Math.abs(a - b) < 0.02;
    if (drag.kind === "start" && !shared(c.start, drag.anchor.start)) return undefined;
    if (drag.kind === "end" && !shared(end, clipEnd(drag.anchor))) return undefined;
    if (drag.kind === "move") return { start: c.start + drag.delta, end: end + drag.delta };
    if (drag.kind === "start") return { start: Math.min(end - 0.03, Math.max(0, c.start + drag.delta)), end };
    return { start: c.start, end: Math.max(c.start + 0.03, end + drag.delta) };
  };

  return (
    <section className="flex min-h-0 min-w-0 flex-col bg-bg" aria-label="Tijdlijn">
      <Toolbar />
      <div ref={scroller} className="relative min-h-0 flex-1 overflow-auto" onScroll={measure}>
        <div className="relative min-h-full" style={{ width: HEAD + total * zoom }}>
          <div className="sticky top-0 z-30 flex h-7 border-b border-line bg-panel">
            <div className="sticky left-0 z-10 shrink-0 border-r border-line bg-panel" style={{ width: HEAD }} />
            <div className="relative flex-1 cursor-col-resize" onPointerDown={scrub} data-testid="ruler">
              <Ruler zoom={zoom} left={view[0]} width={view[1] - view[0]} />
              {tl.markers.map((m) => (
                <button
                  key={m.id}
                  title={`${m.label} — dubbelklik om te verwijderen`}
                  className="absolute top-0.5 z-10 -ml-1.5"
                  style={{ left: m.time * zoom, color: m.color }}
                  onPointerDown={(e) => {
                    e.stopPropagation();
                    player.seek(m.time);
                  }}
                  onDoubleClick={() => void edit([{ type: "remove_marker", marker_id: m.id }])}
                >
                  <Flag size={12} fill="currentColor" />
                </button>
              ))}
            </div>
          </div>
          {tracks.map((t) => (
            <div key={t.id} className="flex">
              <div className="sticky left-0 z-20 shrink-0 border-r border-line" style={{ width: HEAD }}>
                <TrackHead track={t} />
              </div>
              <div
                data-track={t.id}
                className={`relative flex-1 border-b border-line ${drag?.track === t.id ? "bg-raised" : ""} ${t.hidden || t.muted ? "opacity-50" : ""}`}
                style={{ height: HEIGHT[t.kind] }}
                onPointerDown={(e) => {
                  if (e.target === e.currentTarget) {
                    useStore.setState({ selected: [] });
                    scrub(e);
                  }
                }}
                onDragOver={(e) => e.dataTransfer.types.includes("cutline/media") && e.preventDefault()}
                onDrop={(e) => drop(e, t)}
              >
                {t.clips
                  .filter((c) => drag?.ids.includes(c.id) || (clipEnd(c) * zoom >= view[0] && c.start * zoom <= view[1]))
                  .map((c) => (
                    <ClipView
                      key={c.id}
                      clip={c}
                      track={t}
                      media={c.content.type === "media" ? byId.get(c.content.media_id) : undefined}
                      zoom={zoom}
                      selected={selected.includes(c.id)}
                      view={view}
                      onDown={onDown}
                      ghost={ghost(c)}
                      mark={live?.marks[c.id]}
                      glide={live?.glide ? live.ms * 0.85 : undefined}
                    />
                  ))}
              </div>
            </div>
          ))}
          {!tl.tracks.some((t) => t.clips.length) && (
            <p className="sticky left-0 flex w-screen max-w-full items-center justify-center gap-2 py-8 text-dim">
              <ArrowDownToLine size={16} /> Sleep media naar een track om te beginnen
            </p>
          )}
          {line !== null && <div className="pointer-events-none absolute inset-y-0 z-20 w-px bg-ink/70" style={{ left: HEAD + line * zoom }} />}
          {live?.cuts.map((t) => (
            <div key={`${t}:${live.label}`} className="razor pointer-events-none absolute inset-y-0 z-20" style={{ left: HEAD + t * zoom }}>
              <Scissors size={14} className="sticky top-8 -ml-[7px] text-ink" />
            </div>
          ))}
          <Playhead />
        </div>
      </div>
    </section>
  );
}
