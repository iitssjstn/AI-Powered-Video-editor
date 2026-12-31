import type { AudioProcessing, Media, Project, Task, Timeline } from "../types";

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string,
  ) {
    super(message);
  }
}

const BASE = "/api/v1";

async function request(method: string, path: string, body?: unknown): Promise<Response> {
  const r = await fetch(BASE + path, {
    method,
    headers: body === undefined ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  }).catch(() => {
    throw new ApiError(0, "Geen verbinding met de server");
  });
  if (!r.ok) {
    const text = await r.text();
    let message = text;
    try {
      message = JSON.parse(text).error.message;
    } catch {
      /* plain text error */
    }
    throw new ApiError(r.status, message || `Fout ${r.status}`);
  }
  return r;
}

export const get = <T>(p: string) => request("GET", p).then((r) => r.json() as Promise<T>);
export const post = <T>(p: string, b: unknown = {}) => request("POST", p, b).then((r) => r.json() as Promise<T>);
export const put = <T>(p: string, b: unknown) => request("PUT", p, b).then((r) => r.json() as Promise<T>);
export const patch = <T>(p: string, b: unknown) => request("PATCH", p, b).then((r) => r.json() as Promise<T>);
export const del = (p: string) => request("DELETE", p).then((r) => r.json());

export type Command = { type: string; [k: string]: unknown };

export const api = {
  file: (id: string, part: string) => `${BASE}/media/${id}/files/${part}`,
  processedAudio: (id: string, p: AudioProcessing) =>
    `${BASE}/media/${id}/audio?denoise=${p.denoise}&voice_enhance=${p.voice_enhance}&normalize=${p.normalize}`,
  sprite: (body: unknown) => request("POST", "/text", body).then((r) => r.blob()),
  waveform: (id: string) =>
    request("GET", `/media/${id}/files/waveform`)
      .then((r) => r.arrayBuffer())
      .then((b) => new Uint8Array(b)),
  edit: (id: string, commands: Command[], base_revision: number, label?: string) =>
    patch<Project>(`/projects/${id}/timeline`, { commands, base_revision, label }),
  timeline: (id: string) => get<Timeline>(`/projects/${id}/timeline`),
  /** fetch() cannot report upload progress. */
  upload: (file: File, project: string, onProgress: (p: number) => void) =>
    new Promise<Media[]>((resolve, reject) => {
      const x = new XMLHttpRequest();
      x.open("POST", `${BASE}/media/upload?project_id=${project}`);
      x.upload.onprogress = (e) => e.lengthComputable && onProgress(e.loaded / e.total);
      x.onerror = () => reject(new ApiError(0, "Upload onderbroken"));
      x.onload = () => {
        const v = JSON.parse(x.responseText || "{}");
        if (x.status < 300) resolve(v);
        else reject(new ApiError(x.status, v.error?.message ?? `Fout ${x.status}`));
      };
      const form = new FormData();
      form.append("file", file);
      x.send(form);
    }),
  tool: (project: string, tool: string, input: unknown) => post<Task>(`/projects/${project}/tools/${tool}`, input),
};

/** Reconnects by itself; `onOpen` runs after every (re)connect so state can be refreshed. */
export function connect(onEvent: (e: { type: string; data: any }) => void, onOpen: () => void): () => void {
  let ws: WebSocket | null = null;
  let stopped = false;
  let wait = 500;
  const open = () => {
    ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}${BASE}/events`);
    ws.onopen = () => {
      wait = 500;
      onOpen();
    };
    ws.onmessage = (m) => onEvent(JSON.parse(m.data));
    ws.onclose = () => {
      if (!stopped) setTimeout(open, wait);
      wait = Math.min(wait * 2, 10_000);
    };
  };
  open();
  return () => {
    stopped = true;
    ws?.close();
  };
}
