import { Film, FolderOpen, Image as ImageIcon, Music, Plus, ScanSearch, Trash2, Type, Upload } from "lucide-react";
import { useRef, useState } from "react";
import { api, del, get, post } from "../lib/api";
import { bytes, clock } from "../lib/format";
import { EFFECTS, LOOKS, MOVES } from "../lib/effects";
import { addMedia, addText, attempt, edit, refreshMedia, selection, toast, upload, useStore } from "../store";
import { TRANSITIONS } from "./Inspector";
import type { Media, Task } from "../types";

function Thumb({ m }: { m: Media }) {
  const Icon = m.probe.info.kind === "audio" ? Music : m.probe.info.kind === "image" ? ImageIcon : Film;
  const f = m.filmstrip;
  if (m.probe.info.kind === "image" && m.status === "ready") return <img src={api.file(m.id, "preview")} alt="" className="size-full object-cover" />;
  if (!f) return <Icon size={20} className="text-dim" />;
  // A frame at one third says more than the often black first one.
  const n = Math.floor(f.count / 3);
  return (
    <div
      className="size-full bg-cover"
      style={{
        backgroundImage: `url(${api.file(m.id, "filmstrip")})`,
        backgroundSize: `${f.columns * 100}% ${Math.ceil(f.count / f.columns) * 100}%`,
        backgroundPosition: `${f.columns > 1 ? ((n % f.columns) / (f.columns - 1)) * 100 : 0}% ${f.count > f.columns ? (Math.floor(n / f.columns) / (Math.ceil(f.count / f.columns) - 1)) * 100 : 0}%`,
      }}
    />
  );
}

const STAGES: Record<string, string> = { visual: "scènes", transcript: "transcript", detect: "personen", speakers: "sprekers", descriptions: "beschrijvingen", moments: "momenten" };

function Item({ m, tasks }: { m: Media; tasks: Task[] }) {
  const project = useStore((s) => s.project)!;
  const busy = tasks.find((t) => (t.media_id === m.id || (t.params.media_ids as string[] | undefined)?.includes(m.id)) && ["queued", "running"].includes(t.status));
  const info = m.probe.info;
  const done = m.analyses.filter((a) => STAGES[a]).map((a) => STAGES[a]);
  return (
    <li
      className="group flex gap-2 rounded-md p-1.5 hover:bg-raised"
      draggable={m.status !== "failed"}
      onDragStart={(e) => {
        e.dataTransfer.setData("cutline/media", m.id);
        e.dataTransfer.effectAllowed = "copy";
      }}
      onDoubleClick={() => void addMedia(m)}
      data-testid="media-item"
    >
      <div className="relative grid h-12 w-20 shrink-0 place-items-center overflow-hidden rounded bg-bg">
        <Thumb m={m} />
        {info.kind !== "image" && <span className="absolute right-0.5 bottom-0.5 rounded-sm bg-black/75 px-1 font-mono text-[10px] text-white">{clock(info.duration)}</span>}
      </div>
      <div className="min-w-0 flex-1">
        <div className="truncate font-medium" title={m.name}>
          {m.name}
        </div>
        {m.status === "failed" ? (
          <div className="text-xs text-bad">{m.error}</div>
        ) : busy ? (
          <div className="text-xs text-dim">
            {busy.message || "In de wachtrij"} {busy.progress > 0 && `${Math.round(busy.progress * 100)}%`}
            <div className="mt-1 h-1 overflow-hidden rounded-full bg-bg">
              <div className="h-full bg-accent transition-[width]" style={{ width: `${busy.progress * 100}%` }} />
            </div>
          </div>
        ) : (
          <div className="truncate text-xs text-dim">
            {info.width > 0 && `${info.width}×${info.height} · `}
            {done.length ? done.join(", ") : bytes(m.size)}
          </div>
        )}
      </div>
      <div className="flex flex-col opacity-0 group-focus-within:opacity-100 group-hover:opacity-100">
        <button className="tool size-6" title="Aan tijdlijn toevoegen" onClick={() => void addMedia(m)}>
          <Plus size={14} />
        </button>
        {info.kind !== "image" && (
          <button className="tool size-6" title="Analyseren" disabled={!!busy} onClick={() => void attempt(() => post("/media/analyze", { media_ids: [m.id] }))}>
            <ScanSearch size={14} />
          </button>
        )}
        <button className="tool size-6" title="Uit project halen" onClick={() => void attempt(() => del(`/projects/${project.id}/media/${m.id}`)).then(refreshMedia)}>
          <Trash2 size={14} />
        </button>
      </div>
    </li>
  );
}

const TEXTS: [string, string, object][] = [
  ["Titel", "Titel", { size: 120, weight: 900, font: "Montserrat" }],
  ["Ondertitel", "Ondertitel", { size: 56 }],
  ["Kop in vlak", "Kop in vlak", { size: 72, box_color: "#ff8a3d", color: "#1d0f05", outline_width: 0 }],
  ["Statement", "STATEMENT", { size: 160, font: "Anton", weight: 400, uppercase: true, animation: "pop" }],
];

const LENGTHS: [string, number][] = [["Hele clip", 0], ["½ seconde", 0.5], ["1 seconde", 1], ["2 seconden", 2]];

/** Presets for the selected clips, or for what is under the playhead. */
function EffectsTab() {
  const selected = useStore((s) => s.selected);
  const [strength, setStrength] = useState(0.5);
  const [length, setLength] = useState(0);
  const targets = () => {
    const { time, project } = useStore.getState();
    const pictures = selection().filter((x) => x.track.kind !== "audio");
    if (pictures.length) return pictures.map((x) => x.clip);
    const under = project!.timeline.tracks.filter((t) => t.kind === "video" && !t.locked).flatMap((t) => t.clips.filter((c) => c.start <= time && c.start + c.duration > time));
    return under.slice(-1);
  };
  const apply = (effect: string) => {
    const clips = targets();
    if (!clips.length) return toast("Zet de afspeelkop op een clip, of selecteer er een.");
    const { time } = useStore.getState();
    void edit([{ type: "apply_effect", effect, strength, clip_ids: clips.map((c) => c.id), ...(length ? { start: time, end: time + length } : {}) }]);
  };
  const group = (title: string, items: [string, string][], run: (k: string) => void) => (
    <div>
      <h3 className="mb-1.5 text-xs font-semibold">{title}</h3>
      <div className="grid grid-cols-3 gap-1.5">
        {items.map(([k, l]) => (
          <button key={k} className="h-9 truncate rounded-md bg-raised px-1 text-xs hover:brightness-110" onClick={() => run(k)}>
            {l}
          </button>
        ))}
      </div>
    </div>
  );
  return (
    <div className="min-h-0 flex-1 space-y-4 overflow-auto p-2">
      <div className="space-y-2">
        <p className="text-xs text-dim">{selected.length ? "Klik om op de selectie toe te passen." : "Klik om toe te passen op de clip onder de afspeelkop."}</p>
        <label className="flex items-center gap-2 text-xs">
          <span className="w-12 text-dim">Sterkte</span>
          <input type="range" className="flex-1" min={0.1} max={1} step={0.05} value={strength} onChange={(e) => setStrength(+e.target.value)} />
          <span className="w-9 text-right font-mono">{Math.round(strength * 100)}%</span>
        </label>
        <label className="flex items-center gap-2 text-xs">
          <span className="w-12 text-dim">Duur</span>
          <select className="field h-7" value={length} onChange={(e) => setLength(+e.target.value)}>
            {LENGTHS.map(([l, v]) => (
              <option key={v} value={v}>
                {v ? `${l} vanaf de afspeelkop` : l}
              </option>
            ))}
          </select>
        </label>
      </div>
      {group("Looks", LOOKS, apply)}
      {group("Effecten", EFFECTS, apply)}
      {group("Beweging", MOVES, apply)}
      {group("Overgang aan het begin van de clip", Object.entries(TRANSITIONS), (kind) => {
        const clips = targets();
        if (!clips.length) return toast("Selecteer eerst een clip.");
        void edit(clips.map((c) => ({ type: "set_transition", clip_id: c.id, transition: { kind, duration: Math.min(0.5, c.duration) } })));
      })}
      <button className="btn w-full" onClick={() => apply("none")}>
        Alle effecten weghalen
      </button>
    </div>
  );
}

export function MediaPanel() {
  const { media, tasks, uploads, system, project } = useStore();
  const input = useRef<HTMLInputElement>(null);
  const [tab, setTab] = useState<"media" | "text" | "effects">("media");
  const [over, setOver] = useState(false);
  const [server, setServer] = useState<string[] | null>(null);
  const pick = async () => {
    if (!system?.desktop) return input.current?.click();
    await attempt(() => post("/media/pick", { project_id: project!.id }));
    await refreshMedia();
  };
  const solid = async () => {
    const id = `t_${crypto.randomUUID().slice(0, 8)}`;
    await edit([
      { type: "add_track", kind: "video", name: "Kleur", id },
      { type: "add_clip", track_id: id, clip: { start: useStore.getState().time, duration: 3, content: { type: "solid", color: "#26292c" } } },
    ]);
  };
  return (
    <section
      className={`flex min-h-0 flex-col border-r border-line bg-panel ${over ? "outline-2 -outline-offset-2 outline-accent" : ""}`}
      aria-label="Media"
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes("Files")) {
          e.preventDefault();
          setOver(true);
        }
      }}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => {
        e.preventDefault();
        setOver(false);
        void upload(e.dataTransfer.files);
      }}
    >
      <div className="flex h-10 items-center gap-1 border-b border-line px-2" role="tablist">
        {([["media", "Media"], ["text", "Tekst"], ["effects", "Effecten"]] as const).map(([t, label]) => (
          <button key={t} role="tab" aria-selected={tab === t} className={`h-7 rounded-md px-2.5 font-medium ${tab === t ? "bg-raised" : "text-dim hover:text-ink"}`} onClick={() => setTab(t)}>
            {label}
          </button>
        ))}
      </div>
      {tab === "effects" ? (
        <EffectsTab />
      ) : tab === "text" ? (
        <div className="grid grid-cols-2 gap-2 p-2">
          {TEXTS.map(([label, text, style]) => (
            <button key={label} className="grid h-16 place-items-center rounded-md bg-raised font-semibold hover:brightness-110" onClick={() => addText(text, style)}>
              {label}
            </button>
          ))}
          <button className="btn col-span-2" onClick={() => void solid()}>
            <Type size={14} /> Kleurvlak toevoegen
          </button>
        </div>
      ) : (
        <>
          <div className="flex gap-1.5 p-2">
            <button className="btn flex-1" onClick={() => void pick()}>
              <Upload size={15} /> Importeren
            </button>
            {system?.import_dir && !system.desktop && (
              <button className="btn" title="Importmap op de server" onClick={() => void attempt(async () => setServer(await get<string[]>("/media/import")))}>
                <FolderOpen size={15} />
              </button>
            )}
            <input ref={input} type="file" multiple hidden accept="video/*,audio/*,image/*,.mkv,.mxf,.ts" onChange={(e) => e.target.files && void upload([...e.target.files])} data-testid="file-input" />
          </div>
          {server && (
            <div className="border-y border-line px-2 py-2">
              {server.length ? (
                <ul className="max-h-40 overflow-auto">
                  {server.map((f) => (
                    <li key={f}>
                      <button
                        className="w-full truncate rounded px-1.5 py-1 text-left hover:bg-raised"
                        onClick={() =>
                          void attempt(() => post("/media/import", { path: f, project_id: project!.id })).then(() => {
                            setServer(null);
                            void refreshMedia();
                          })
                        }
                      >
                        {f}
                      </button>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-dim">De importmap is leeg.</p>
              )}
            </div>
          )}
          <ul className="min-h-0 flex-1 overflow-auto px-1.5 pb-2">
            {uploads.map((u) => (
              <li key={u.id} className="p-1.5 text-xs">
                <div className="truncate">{u.name}</div>
                <div className="mt-1 h-1 overflow-hidden rounded-full bg-bg">
                  <div className="h-full bg-accent" style={{ width: `${u.progress * 100}%` }} />
                </div>
              </li>
            ))}
            {media.map((m) => (
              <Item key={m.id} m={m} tasks={tasks} />
            ))}
            {!media.length && !uploads.length && <li className="px-4 py-10 text-center text-dim">Sleep video, audio of afbeeldingen hierheen, of kies Importeren.</li>}
          </ul>
          {media.length > 0 && (
            <button
              className="m-2 h-8 rounded-md text-xs text-dim hover:bg-raised hover:text-ink"
              onClick={() =>
                void attempt(() => post("/media/analyze", { media_ids: media.filter((m) => m.probe.info.kind !== "image").map((m) => m.id) })).then((t) => t && toast("Analyse gestart"))
              }
            >
              Alles analyseren
            </button>
          )}
        </>
      )}
    </section>
  );
}
