import { create } from "zustand";
import { player } from "./engine/player";
import { clipEnd, durationOf, snap, toSeconds } from "./engine/eval";
import { type Step, choreograph } from "./engine/live";
import { ApiError, api, connect, get, post, put, type Command } from "./lib/api";
import type { ChatMessage, Clip, Media, Profile, Project, Style, SystemInfo, Task, Timeline, Track, UserInfo, UserSettings } from "./types";

export interface Toast {
  id: number;
  text: string;
  bad: boolean;
}
export interface UploadItem {
  id: number;
  name: string;
  progress: number;
}

interface State {
  user: UserInfo | null;
  settings: UserSettings | null;
  system: SystemInfo | null;
  profiles: Profile[];
  /** What was learned about the user's taste. */
  style: Style | null;
  project: Project | null;
  media: Media[];
  tasks: Task[];
  chat: ChatMessage[];
  selected: string[];
  time: number;
  playing: boolean;
  saving: number;
  snapping: boolean;
  /** Pixels per second on the timeline. */
  zoom: number;
  uploads: UploadItem[];
  toasts: Toast[];
  dialog: null | "settings" | "export" | "history";
  /** Part of the settings to open. */
  settingsTab: string | null;
  /** The step of an automatic edit that is being shown. */
  live: Step | null;
  liveSpeed: LiveSpeed;
  /** Visible width of the timeline in pixels. */
  viewWidth: number;
}

/** How fast automatic edits are shown. */
export const LIVE_SPEEDS = { off: ["Uit", 0, 0], fast: ["Snel", 0.45, 6_000], normal: ["Normaal", 1, 16_000], slow: ["Rustig", 2, 45_000] } as const;
export type LiveSpeed = keyof typeof LIVE_SPEEDS;

export const useStore = create<State>(() => ({
  user: null,
  settings: null,
  system: null,
  profiles: [],
  style: null,
  project: null,
  media: [],
  tasks: [],
  chat: [],
  selected: [],
  time: 0,
  playing: false,
  saving: 0,
  snapping: true,
  zoom: 40,
  uploads: [],
  toasts: [],
  dialog: null,
  settingsTab: null,
  live: null,
  liveSpeed: (localStorage.getItem("live-speed") as LiveSpeed) in LIVE_SPEEDS ? (localStorage.getItem("live-speed") as LiveSpeed) : "normal",
  viewWidth: 1000,
}));

const { setState: set, getState } = useStore;
let counter = 0;

export function toast(text: string, bad = false) {
  const id = ++counter;
  set((s) => ({ toasts: [...s.toasts.slice(-3), { id, text, bad }] }));
  setTimeout(() => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })), bad ? 9000 : 4000);
}

/** Runs an action and shows a readable message when it fails. */
export async function attempt<T>(f: () => Promise<T>): Promise<T | undefined> {
  try {
    return await f();
  } catch (e) {
    if (e instanceof ApiError && e.status === 401) set({ user: null, project: null });
    toast(e instanceof Error ? e.message : String(e), true);
    return undefined;
  }
}

player.onTime = (time) => set({ time });
player.onState = (playing) => set({ playing });

function show(project: Project) {
  const ids = new Set(project.timeline.tracks.flatMap((t) => t.clips.map((c) => c.id)));
  set((s) => ({ project, selected: s.selected.filter((id) => ids.has(id)) }));
  syncPlayer();
}

function syncPlayer() {
  const { project, media } = getState();
  if (project) player.load(project.timeline, new Map(media.map((m) => [m.id, m.probe.info])));
}

// --- watching automatic edits happen --------------------------------------------------------------

/** Version last put in the queue; the next edit is shown as a change from there. */
let liveFrom: Timeline | null = null;
let liveRun = 0;
let liveQueue: Promise<void> = Promise.resolve();
let waiting = 0;

const catalog = () => new Map(getState().media.map((m) => [m.id, m.probe.info]));

function watch(project: string, revision: number, title: string) {
  const run = liveRun;
  waiting++;
  liveQueue = liveQueue.then(async () => {
    if (run !== liveRun) return;
    try {
      const before = liveFrom ?? getState().project!.timeline;
      const after = await get<Timeline>(`/projects/${project}/revisions/${revision}/timeline`);
      liveFrom = after;
      await perform(before, after, title, run);
    } catch {
      // Without the steps the result is still shown below.
    }
    if (run !== liveRun) return;
    waiting--;
    if (!waiting) await stopLive();
  });
}

async function perform(before: Timeline, after: Timeline, title: string, run: number) {
  const { steps, detail } = choreograph(before, after, catalog(), title);
  const [, factor, limit] = LIVE_SPEEDS[getState().liveSpeed];
  if (!factor) return;
  // Long series go faster, and so does everything when more edits are waiting.
  const total = steps.reduce((n, s) => n + s.ms, 0) * factor;
  const pace = factor * Math.min(1, (waiting > 1 ? limit / 2 : limit) / total);
  const width = getState().viewWidth - 40;
  const longest = Math.max(...steps.map((s) => durationOf(s.timeline)), 1);
  // Zoomed out to see everything, but close enough to see what is cut.
  set({ zoom: Math.min(300, Math.max(width / longest, Math.min(30 / detail, 80))), selected: [] });
  for (const step of steps) {
    if (run !== liveRun) return;
    const ms = Math.max(45, step.ms * pace);
    set({ live: { ...step, ms } });
    if (ms >= 200 || step === steps.at(-1)) player.load(step.timeline, catalog());
    player.seek(step.time);
    await new Promise((r) => setTimeout(r, ms));
  }
}

export const isLive = () => waiting > 0;

/** Ends the show and displays the project as it really is. */
export async function stopLive() {
  if (!waiting && !getState().live && !liveFrom) return;
  liveRun++;
  waiting = 0;
  liveFrom = null;
  const id = getState().project?.id;
  if (!id) return void set({ live: null });
  const project = await attempt(() => get<Project>(`/projects/${id}`));
  if (project && getState().project?.id === id) {
    show(project);
    const { zoom, viewWidth } = getState();
    const width = durationOf(project.timeline) * zoom;
    if (width > viewWidth * 3 || width < viewWidth * 0.4) set({ zoom: Math.min(120, (viewWidth - 40) / Math.max(1, durationOf(project.timeline))) });
  }
  set({ live: null });
}

/** Windows show the project as it really is, not a step of the show. */
export async function openDialog(dialog: NonNullable<State["dialog"]>, settingsTab: string | null = null) {
  await stopLive();
  set({ dialog, settingsTab });
}

export async function loadStyle() {
  const style = await attempt(() => get<Style>("/style"));
  if (style) set({ style });
}

export function setLiveSpeed(liveSpeed: LiveSpeed) {
  localStorage.setItem("live-speed", liveSpeed);
  set({ liveSpeed });
  if (liveSpeed === "off") void stopLive();
}

export async function togglePlay() {
  await stopLive();
  player.toggle();
}

let disconnect: (() => void) | null = null;

export async function openProject(id: string) {
  liveRun++;
  waiting = 0;
  liveFrom = null;
  set({ live: null });
  await attempt(async () => {
    const [project, media, tasks, chat] = await Promise.all([
      get<Project>(`/projects/${id}`),
      get<Media[]>(`/projects/${id}/media`),
      get<Task[]>("/tasks"),
      get<ChatMessage[]>(`/projects/${id}/messages`),
    ]);
    set({ project, media, tasks, chat, selected: [], time: 0 });
    player.seek(0);
    syncPlayer();
    history.replaceState(null, "", `#${id}`);
    disconnect?.();
    disconnect = connect(onEvent, () => void refresh());
  });
}

export function closeProject() {
  liveRun++;
  waiting = 0;
  liveFrom = null;
  player.pause();
  disconnect?.();
  disconnect = null;
  set({ project: null, chat: [], selected: [], dialog: null, live: null });
  history.replaceState(null, "", "#");
}

export async function refresh() {
  const id = getState().project?.id;
  if (!id) return;
  await attempt(async () => {
    const [project, media, tasks, chat] = await Promise.all([
      get<Project>(`/projects/${id}`),
      get<Media[]>(`/projects/${id}/media`),
      get<Task[]>("/tasks"),
      get<ChatMessage[]>(`/projects/${id}/messages`),
    ]);
    if (getState().project?.id !== id) return;
    set({ media, tasks, chat });
    if (!isLive()) show(project);
  });
}

export async function refreshMedia() {
  const id = getState().project?.id;
  if (!id) return;
  const media = await attempt(() => get<Media[]>(`/projects/${id}/media`));
  if (media) {
    set({ media });
    syncPlayer();
  }
}

function onEvent(e: { type: string; data: any }) {
  const { project } = getState();
  switch (e.type) {
    case "task.updated":
      set((s) => {
        const rest = s.tasks.filter((t) => t.id !== e.data.id);
        return { tasks: [e.data, ...rest].sort((a, b) => b.created_at - a.created_at) };
      });
      if (e.data.kind === "import" && e.data.status === "failed") void refreshMedia();
      break;
    case "task.removed":
      set((s) => ({ tasks: s.tasks.filter((t) => t.id !== e.data.id) }));
      break;
    case "media.updated":
      void refreshMedia();
      break;
    case "ai.message":
      if (e.data.project_id === project?.id)
        set((s) => ({ chat: s.chat.some((m) => m.id === e.data.message.id) ? s.chat : [...s.chat, e.data.message] }));
      break;
    case "project.updated":
      if (e.data.project_id !== project?.id) break;
      if (e.data.actor !== "user" && getState().liveSpeed !== "off" && !document.hidden) {
        player.pause();
        watch(project!.id, e.data.revision, e.data.label);
        break;
      }
      // Own edits already carry the new revision in their reply.
      if (!getState().saving && !isLive() && e.data.revision !== project?.revision)
        void attempt(async () => show(await get<Project>(`/projects/${project!.id}`)));
      break;
    case "style.updated": {
      const learned: string[] = e.data.learned ?? [];
      const more = learned.length > 2 ? ` En nog ${learned.length - 2} dingen, zie Mijn stijl.` : "";
      if (learned.length) toast(`Onthouden voor je volgende video: ${learned.slice(0, 2).join(" ")}${more}`);
      void loadStyle();
      break;
    }
    case "resync":
      void refresh();
  }
}

let queue: Promise<unknown> = Promise.resolve();

/** Sends commands one batch at a time, so every edit builds on the previous one. */
export function edit(commands: Command[], label?: string): Promise<Project | undefined> {
  const run = async () => {
    await stopLive();
    const p = getState().project;
    if (!p || !commands.length) return undefined;
    set((s) => ({ saving: s.saving + 1 }));
    try {
      const next = await api.edit(p.id, commands, p.revision, label);
      show(next);
      return next;
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        // The AI or another window changed the project; show that instead of overwriting it.
        show(await get<Project>(`/projects/${p.id}`));
        toast("Het project was intussen gewijzigd. Probeer het opnieuw.", true);
        return undefined;
      }
      throw e;
    } finally {
      set((s) => ({ saving: s.saving - 1 }));
    }
  };
  const result = queue.then(() => attempt(run));
  queue = result;
  return result;
}

export async function historyStep(kind: "undo" | "redo") {
  await stopLive();
  const p = getState().project;
  if (!p || !(kind === "undo" ? p.can_undo : p.can_redo)) return;
  await queue;
  const next = await attempt(() => post<Project>(`/projects/${p.id}/${kind}`));
  if (next) show(next);
}

export async function restore(revision: number) {
  await stopLive();
  const p = getState().project;
  if (!p) return;
  const next = await attempt(() => post<Project>(`/projects/${p.id}/revisions/${revision}/restore`));
  if (next) {
    show(next);
    toast("Versie hersteld");
  }
}

export async function upload(files: Iterable<File>) {
  const project = getState().project;
  if (!project) return;
  for (const file of files) {
    const id = ++counter;
    set((s) => ({ uploads: [...s.uploads, { id, name: file.name, progress: 0 }] }));
    await attempt(() =>
      api.upload(file, project.id, (progress) =>
        set((s) => ({ uploads: s.uploads.map((u) => (u.id === id ? { ...u, progress } : u)) })),
      ),
    );
    set((s) => ({ uploads: s.uploads.filter((u) => u.id !== id) }));
    await refreshMedia();
  }
}

export async function saveSettings(change: Partial<UserSettings>) {
  const now = getState().settings;
  if (!now) return;
  const next = await attempt(() => put<UserSettings>("/settings", { ...now, ...change }));
  if (next) set({ settings: next });
}

// --- helpers on the current timeline ------------------------------------------------------------

export function findClip(id: string | undefined): { clip: Clip; track: Track; index: number } | null {
  for (const track of getState().project?.timeline.tracks ?? []) {
    const index = track.clips.findIndex((c) => c.id === id);
    if (index >= 0) return { clip: track.clips[index], track, index };
  }
  return null;
}

/** The ids with everything linked to them, in the same order. */
export function withLinked(ids: string[]): string[] {
  const clips = (getState().project?.timeline.tracks ?? []).flatMap((t) => t.clips);
  const links = new Set(clips.filter((c) => c.link && ids.includes(c.id)).map((c) => c.link));
  return [...ids, ...clips.filter((c) => c.link && links.has(c.link) && !ids.includes(c.id)).map((c) => c.id)];
}

/** One clip per linked group: the server does the same to the others. */
export const leaders = <T extends { clip: Clip }>(list: T[]): T[] =>
  list.filter((x, i) => !x.clip.link || list.findIndex((y) => y.clip.link === x.clip.link) === i);

export const selection = () =>
  getState()
    .selected.map(findClip)
    .filter((x) => x !== null);

export function split() {
  const { selected, time, project } = getState();
  if (!project) return;
  const inside = (c: Clip) => c.start < time && clipEnd(c) > time;
  const chosen = selection().filter((s) => inside(s.clip)).map((s) => s.clip.id);
  if (!project.timeline.tracks.some((t) => !t.locked && t.clips.some(inside))) return toast("Er ligt geen clip onder de afspeelkop.");
  void edit([{ type: "split", time, ...(selected.length && chosen.length ? { clip_ids: chosen } : {}) }]);
}

export function removeSelected(ripple: boolean) {
  const { selected } = getState();
  if (selected.length) void edit([{ type: "remove_clips", clip_ids: selected, ripple }]);
}

export function trimTo(edge: "start" | "end") {
  const { time } = getState();
  const chosen = selection();
  const list = chosen.length ? chosen : (getState().project?.timeline.tracks ?? []).filter((t) => !t.locked).flatMap((track) => track.clips.map((clip, index) => ({ clip, track, index })));
  const cmds = leaders(list)
    .filter(({ clip }) => clip.start < time && clipEnd(clip) > time)
    .map(({ clip }) => ({ type: "trim_clip", clip_id: clip.id, [edge]: time, ripple: true }));
  void edit(cmds);
  if (edge === "start" && cmds.length) player.seek(Math.min(...list.filter(({ clip }) => clip.start < time && clipEnd(clip) > time).map((x) => x.clip.start)));
}

export function jumpCut(direction: 1 | -1) {
  const { project, time } = getState();
  if (!project) return;
  const cuts = [0, ...project.timeline.tracks.flatMap((t) => t.clips.flatMap((c) => [c.start, clipEnd(c)]))].sort((a, b) => a - b);
  const next = direction > 0 ? cuts.find((c) => c > time + 0.001) : cuts.findLast((c) => c < time - 0.001);
  if (next !== undefined) player.seek(next);
}

export function stepFrame(n: number) {
  const s = getState().project?.timeline.settings;
  if (s) player.seek(getState().time + toSeconds(s, n));
}

/** Puts a source on a fitting track: at `start`, or at the end of the track. */
export async function addMedia(m: Media, trackId?: string, start?: number, insert = false) {
  const tl = getState().project?.timeline;
  if (!tl) return;
  const kind = m.probe.info.kind === "audio" ? "audio" : "video";
  const track = tl.tracks.find((t) => t.id === trackId && t.kind === kind) ?? tl.tracks.find((t) => t.kind === kind && !t.locked);
  const cmds: Command[] = [];
  const info = m.probe.info;
  // The first video decides the format of an untouched project.
  if (info.kind === "video" && !tl.tracks.some((t) => t.clips.length) && info.width <= 8192 && info.height <= 8192) {
    const fps = m.probe.fps <= 61 ? { fps_num: m.probe.fps_num, fps_den: m.probe.fps_den } : {};
    const nice = Math.abs(m.probe.fps - Math.round(m.probe.fps * 1.001) / 1.001) < 0.02 || Math.abs(m.probe.fps - Math.round(m.probe.fps)) < 0.01;
    cmds.push({ type: "set_settings", width: info.width & ~1, height: info.height & ~1, ...(nice ? fps : {}) });
  }
  const id = track?.id ?? `t_${crypto.randomUUID().slice(0, 8)}`;
  if (!track) cmds.push({ type: "add_track", kind, id });
  cmds.push({ type: "add_media", track_id: id, media_id: m.id, ...(start === undefined ? {} : { start: snap(tl.settings, start) }), mode: insert ? "insert" : "overwrite" });
  await edit(cmds);
}

export function addText(text: string, style: object = {}) {
  const { project, time } = getState();
  if (!project) return;
  const tl = project.timeline;
  // On top of the picture, so on the highest video track if it is free here.
  const top = tl.tracks.findLast((t) => t.kind === "video" && !t.locked);
  const free = top && tl.tracks.filter((t) => t.kind === "video").length > 1 && top.clips.every((c) => clipEnd(c) <= time || c.start >= time + 3);
  const id = free ? top.id : `t_${crypto.randomUUID().slice(0, 8)}`;
  void edit(
    [
      ...(free ? [] : [{ type: "add_track", kind: "video", name: "Tekst", id }]),
      { type: "add_clip", track_id: id, clip: { start: time, duration: 3, content: { type: "text", text, style } } },
    ],
    "Tekst toegevoegd",
  );
}
