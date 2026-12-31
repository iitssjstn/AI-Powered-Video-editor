import { create } from "zustand";
import { player } from "./engine/player";
import { clipEnd, snap, toSeconds } from "./engine/eval";
import { ApiError, api, connect, get, post, put, type Command } from "./lib/api";
import type { ChatMessage, Clip, Media, Profile, Project, SystemInfo, Task, Track, UserInfo, UserSettings } from "./types";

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
}

export const useStore = create<State>(() => ({
  user: null,
  settings: null,
  system: null,
  profiles: [],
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

let disconnect: (() => void) | null = null;

export async function openProject(id: string) {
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
  player.pause();
  disconnect?.();
  disconnect = null;
  set({ project: null, chat: [], selected: [], dialog: null });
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
    show(project);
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
      // Own edits already carry the new revision in their reply.
      if (e.data.project_id === project?.id && !getState().saving && e.data.revision !== project?.revision)
        void attempt(async () => show(await get<Project>(`/projects/${project!.id}`)));
      break;
    case "resync":
      void refresh();
  }
}

let queue: Promise<unknown> = Promise.resolve();

/** Sends commands one batch at a time, so every edit builds on the previous one. */
export function edit(commands: Command[], label?: string): Promise<Project | undefined> {
  const run = async () => {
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
  const p = getState().project;
  if (!p || !(kind === "undo" ? p.can_undo : p.can_redo)) return;
  await queue;
  const next = await attempt(() => post<Project>(`/projects/${p.id}/${kind}`));
  if (next) show(next);
}

export async function restore(revision: number) {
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
  const cmds = list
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
