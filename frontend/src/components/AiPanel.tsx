import { Brain, Check, CircleAlert, CornerDownLeft, LoaderCircle, Square, Undo2, X, Zap } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { api, get, post } from "../lib/api";
import { clock, money } from "../lib/format";
import { attempt, openDialog, openProject, refresh, restore, toast, useStore } from "../store";
import type { ChatMessage, Plan, Task, Usage } from "../types";
import { Rating, StyleLink } from "./StyleTab";

const TOOLS: Record<string, string> = {
  list_media: "Media bekeken", analyze_media: "Media geanalyseerd", get_analysis: "Analyse gelezen", get_transcript: "Transcript gelezen", search_transcript: "In spraak gezocht",
  find_highlights: "Hoogtepunten gezocht", view_source_frames: "Beelden bekeken", view_timeline_frames: "Resultaat bekeken", get_timeline: "Tijdlijn bekeken", check_result: "Resultaat gecontroleerd",
  edit_timeline: "Tijdlijn aangepast", edit_video: "Video gemonteerd", add_effects: "Effecten toegevoegd", auto_effects: "Effecten geplaatst", build_montage: "Montage samengesteld", clean_recording: "Opgeschoond door je eigen AI", remove_silences: "Stiltes verwijderd", remove_repeats: "Herhalingen verwijderd", add_captions: "Ondertiteling toegevoegd",
  reframe: "Beeldformaat aangepast", enhance_audio: "Geluid verbeterd", duck_music: "Muziek afgestemd op spraak", auto_zoom: "Ingezoomd", create_short: "Losse video gemaakt",
  make_shorts: "Shorts gemaakt", auto_highlights: "Hoogtepunten gemonteerd", start_export: "Export gestart", propose_plan: "Plan gemaakt", remember: "Onthouden",
};
const MODES = { assistant: ["Voorstellen", "De AI doet suggesties; jij kiest wat wordt toegepast."], assisted: ["Eerst een plan", "De AI voert uit nadat jij het plan hebt goedgekeurd."], autopilot: ["Autopilot", "De AI voert de hele montage zelfstandig uit."] } as const;
type Mode = keyof typeof MODES;

const QUICK: [string, string, object][] = [
  ["Stiltes verwijderen", "remove_silences", {}],
  ["Herhalingen verwijderen", "remove_repeats", {}],
  ["Ondertiteling", "add_captions", { style: "clean" }],
  ["Karaoke-ondertiteling", "add_captions", { style: "karaoke" }],
  ["Geluid verbeteren", "enhance_audio", {}],
  ["Verticaal maken", "reframe", { width: 1080, height: 1920 }],
  ["Inzoomen op knippen", "auto_zoom", {}],
  ["Effecten toevoegen", "auto_effects", { style: "dynamic" }],
  ["Wilde effecten", "auto_effects", { style: "wild" }],
  ["Hoogtepunten (3 min)", "auto_highlights", {}],
  ["3 shorts maken", "make_shorts", {}],
  ["Resultaat controleren", "check_result", {}],
];

function PlanCard({ task }: { task: Task }) {
  const [plan, setPlan] = useState<Plan>(task.result!.plan);
  const [note, setNote] = useState("");
  const decide = (approve: boolean) => void attempt(() => post(`/ai/tasks/${task.id}/plan`, { approve, plan: approve ? plan : undefined, note: note || undefined })).then(() => refresh());
  return (
    <div className="space-y-2 rounded-lg border border-accent/60 p-3" data-testid="plan">
      <p className="font-medium">{plan.summary}</p>
      {plan.expected_seconds ? <p className="text-xs text-dim">Verwachte lengte: {clock(plan.expected_seconds)}</p> : null}
      <ol className="space-y-1.5">
        {plan.steps.map((s, i) => (
          <li key={i} className="flex gap-1.5">
            <div className="min-w-0 flex-1">
              <div className="text-xs font-semibold">{s.title}</div>
              <textarea
                aria-label={`Stap ${i + 1}`}
                className="field text-xs"
                rows={2}
                value={s.detail}
                onChange={(e) => setPlan({ ...plan, steps: plan.steps.map((x, j) => (j === i ? { ...x, detail: e.target.value } : x)) })}
              />
            </div>
            {plan.steps.length > 1 && (
              <button className="tool size-6" title="Stap weglaten" onClick={() => setPlan({ ...plan, steps: plan.steps.filter((_, j) => j !== i) })}>
                <X size={13} />
              </button>
            )}
          </li>
        ))}
      </ol>
      <input className="field" placeholder="Opmerking of wat er anders moet" value={note} onChange={(e) => setNote(e.target.value)} />
      <div className="flex gap-1.5">
        <button className="btn btn-main flex-1" onClick={() => decide(true)}>
          Plan uitvoeren
        </button>
        <button className="btn" disabled={!note.trim()} onClick={() => decide(false)}>
          Laten herzien
        </button>
      </div>
    </div>
  );
}

function Suggestions({ task }: { task: Task }) {
  const list = task.result!.suggestions as { label: string }[];
  const [on, setOn] = useState(() => new Set(list.map((_, i) => i)));
  const apply = () =>
    void attempt(async () => {
      const r = await post<{ index: number; applied: boolean; error?: string }[]>(`/ai/tasks/${task.id}/apply`, { suggestions: [...on] });
      for (const x of r) if (!x.applied) toast(`“${list[x.index].label}” kon niet worden toegepast: ${x.error}`, true);
      await refresh();
    });
  return (
    <div className="space-y-2 rounded-lg border border-accent/60 p-3" data-testid="suggestions">
      <p className="font-medium">Voorgestelde wijzigingen</p>
      {list.map((s, i) => (
        <label key={i} className="flex items-start gap-2">
          <input type="checkbox" className="mt-0.5" checked={on.has(i)} onChange={() => setOn((o) => new Set(o.has(i) ? [...o].filter((x) => x !== i) : [...o, i]))} />
          {s.label}
        </label>
      ))}
      <button className="btn btn-main w-full" onClick={apply}>
        {on.size ? `${on.size} toepassen` : "Niets toepassen"}
      </button>
    </div>
  );
}

function Finished({ task }: { task: Task }) {
  const [usage, setUsage] = useState<Usage[] | null>(null);
  const [undone, setUndone] = useState(false);
  const revision = useStore((s) => s.project!.revision);
  useEffect(() => {
    void get<Usage[]>(`/tasks/${task.id}/usage`).then(setUsage).catch(() => {});
  }, [task.id, task.status]);
  const r = task.result ?? {};
  const tokens = usage?.reduce((n, u) => n + u.input + u.cached + u.output, 0) ?? 0;
  const requests = usage?.reduce((n, u) => n + u.requests, 0) ?? 0;
  const known = usage?.every((u) => u.cost != null);
  const cost = usage?.reduce((n, u) => n + (u.cost ?? 0), 0) ?? 0;
  return (
    <div className="space-y-1.5 text-xs text-dim">
      {(r.projects as { id: string; name: string; duration: number }[] | undefined)?.map((p) => (
        <button key={p.id} className="btn w-full justify-between" onClick={() => void openProject(p.id)}>
          <span className="truncate">{p.name}</span> <span className="font-mono">{clock(p.duration)}</span>
        </button>
      ))}
      <div className="flex items-center gap-2">
        {tokens > 0 && (
          <span title={usage!.map((u) => `${u.model}: ${u.input + u.cached} in, ${u.output} uit`).join("\n")}>
            {requests} {requests === 1 ? "aanvraag" : "aanvragen"} · {tokens.toLocaleString("nl-NL")} tokens · {known ? (cost ? `± ${money(cost)}` : "gratis") : "prijs onbekend"}
          </span>
        )}
        <span className="flex-1" />
        {r.first_revision && r.first_revision !== r.last_revision && revision !== r.first_revision && (
          <button className="flex items-center gap-1 hover:text-ink" onClick={() => void restore(r.first_revision).then(() => setUndone(true))}>
            <Undo2 size={13} /> Alles terugdraaien
          </button>
        )}
      </div>
      {r.style?.length > 0 && <div title={r.style.join("\n")}>Rekening gehouden met {r.style.length === 1 ? "1 regel" : `${r.style.length} regels`} uit Mijn stijl</div>}
      {task.kind === "ai" && task.status === "completed" && <Rating task={task} undone={undone} />}
    </div>
  );
}

function Bubble({ m }: { m: ChatMessage }) {
  if (m.kind === "user") return <div className="ml-8 rounded-lg bg-raised px-3 py-2 whitespace-pre-wrap">{m.content.text}</div>;
  if (m.kind === "assistant") return <div className="whitespace-pre-wrap">{m.content.text}</div>;
  if (m.kind === "error")
    return (
      <div className="flex gap-2 text-bad">
        <CircleAlert size={15} className="mt-0.5 shrink-0" /> {m.content.text}
      </div>
    );
  if (m.kind === "tool")
    return (
      <details className="text-xs text-dim">
        <summary className="flex cursor-pointer list-none items-center gap-1.5">
          {m.content.ok ? <Check size={13} className="text-good" /> : <X size={13} className="text-bad" />}
          {m.content.label ?? TOOLS[m.content.name] ?? m.content.name}
        </summary>
        <pre className="mt-1 max-h-48 overflow-auto rounded bg-bg p-2 font-mono text-[11px] whitespace-pre-wrap">{m.content.text}</pre>
      </details>
    );
  return null;
}

export function AiPanel() {
  const { project, chat, tasks, settings, profiles } = useStore();
  const [text, setText] = useState("");
  const [mode, setMode] = useState<Mode>((localStorage.getItem("ai-mode") as Mode) || "assisted");
  const [profile, setProfile] = useState("");
  const end = useRef<HTMLDivElement>(null);
  const mine = tasks.filter((t) => t.project_id === project!.id && (t.kind === "ai" || t.kind === "tool"));
  const active = mine.find((t) => ["queued", "running"].includes(t.status));
  const lastTool = mine.find((t) => t.kind === "tool" && ["completed", "failed"].includes(t.status));
  const [seen, setSeen] = useState<string>();
  const ready = !!settings?.models.editing;
  useEffect(() => {
    const list = end.current?.parentElement;
    if (list) list.scrollTop = list.scrollHeight;
  }, [chat.length, active?.id, mine[0]?.status]);

  const send = () => {
    const prompt = text.trim();
    if (!prompt || active) return;
    void attempt(async () => {
      await post("/ai/tasks", { project_id: project!.id, prompt, mode, profile_id: profile || undefined });
      setText("");
    });
  };
  const byTask = new Map(mine.map((t) => [t.id, t]));
  // The card or result of a task comes after its last message.
  const last = new Map(chat.map((m) => [m.task_id, m.id]));

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="min-h-0 flex-1 space-y-3 overflow-auto p-3" aria-live="polite">
        {!chat.length && (
          <div className="space-y-2 text-dim">
            <p>Vertel wat er met het materiaal moet gebeuren, bijvoorbeeld:</p>
            {["Maak hier een YouTube-video van 10 minuten van", "Maak vijf verticale video’s van de beste momenten", "Maak de montage sneller en voeg ondertiteling toe"].map((s) => (
              <button key={s} className="block w-full rounded-md bg-raised px-3 py-2 text-left text-ink hover:brightness-110" onClick={() => setText(s)}>
                {s}
              </button>
            ))}
          </div>
        )}
        {chat.map((m) => {
          const t = m.task_id ? byTask.get(m.task_id) : undefined;
          return (
            <div key={m.id} className="space-y-3">
              <Bubble m={m} />
              {t && last.get(m.task_id) === m.id && (
                <>
                  {t.status === "waiting_approval" && t.result?.plan && <PlanCard key={JSON.stringify(t.result.plan)} task={t} />}
                  {t.status === "waiting_approval" && t.result?.suggestions && <Suggestions task={t} />}
                  {["completed", "waiting_approval"].includes(t.status) && <Finished task={t} />}
                  {t.status === "cancelled" && <p className="text-xs text-dim">Gestopt. Uitgevoerde wijzigingen blijven staan en zijn terug te draaien.</p>}
                </>
              )}
            </div>
          );
        })}
        {lastTool && lastTool.id !== seen && (
          <div className="rounded-lg bg-raised p-3 text-xs" data-testid="tool-result">
            <div className="flex items-start gap-2">
              <span className="flex-1 font-semibold">{TOOLS[lastTool.params.tool] ?? lastTool.params.tool}</span>
              <button title="Sluiten" onClick={() => setSeen(lastTool.id)}>
                <X size={13} />
              </button>
            </div>
            <p className={`mt-1 whitespace-pre-wrap ${lastTool.error ? "text-bad" : "text-dim"}`}>{lastTool.error ?? lastTool.result?.text}</p>
            <Finished task={lastTool} />
          </div>
        )}
        {active && (
          <div className="flex items-center gap-2 text-dim" role="status">
            <LoaderCircle size={15} className="animate-spin text-accent" />
            <span className="flex-1">
              {TOOLS[active.message] ?? (active.message || "In de wachtrij")}
              {active.message.includes("%") ? "" : "…"}
            </span>
            <button className="btn h-7" onClick={() => void attempt(() => post(`/tasks/${active.id}/cancel`))}>
              <Square size={11} fill="currentColor" /> Stop
            </button>
          </div>
        )}
        <div ref={end} />
      </div>
      <button
        className="flex items-center gap-2.5 border-t border-line px-3 py-2 text-left hover:bg-raised disabled:opacity-50"
        disabled={!!active}
        onClick={() => void attempt(() => api.tool(project!.id, "clean_recording", {}))}
      >
        <Brain size={17} className="shrink-0 text-accent" />
        <span>
          <span className="block font-medium">Opschonen met je eigen AI</span>
          <span className="block text-xs text-dim">Haalt versprekingen, herhalingen en stiltes weg. Gratis, op je eigen pc.</span>
        </span>
      </button>
      <details className="border-t border-line">
        <summary className="flex h-9 cursor-pointer list-none items-center gap-1.5 px-3 font-medium">
          <Zap size={14} className="text-accent" /> Snelle acties <span className="text-xs font-normal text-dim">zonder taalmodel</span>
        </summary>
        <div className="flex flex-wrap gap-1.5 px-3 pb-3">
          {QUICK.map(([l, tool, input]) => (
            <button key={l} disabled={!!active} className="rounded-md bg-raised px-2 py-1 text-xs hover:brightness-110" onClick={() => void attempt(() => api.tool(project!.id, tool, input))}>
              {l}
            </button>
          ))}
        </div>
      </details>
      <div className="space-y-2 border-t border-line p-3">
        {!ready && (
          <button className="w-full rounded-md bg-raised px-3 py-2 text-left text-xs" onClick={() => void openDialog("settings")}>
            Kies eerst een AI-model onder <u>Instellingen</u>. De snelle acties werken ook zonder.
          </button>
        )}
        <StyleLink />
        <textarea
          className="field resize-none"
          rows={3}
          placeholder="Wat moet er gebeuren?"
          aria-label="Opdracht voor de AI"
          value={text}
          disabled={!ready}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              send();
            }
          }}
        />
        <div className="flex gap-1.5">
          <select
            className="field"
            aria-label="Werkwijze"
            title={MODES[mode][1]}
            value={mode}
            onChange={(e) => {
              setMode(e.target.value as Mode);
              localStorage.setItem("ai-mode", e.target.value);
            }}
          >
            {Object.entries(MODES).map(([k, [l]]) => (
              <option key={k} value={k}>
                {l}
              </option>
            ))}
          </select>
          <select className="field" aria-label="Montageprofiel" value={profile} onChange={(e) => setProfile(e.target.value)}>
            <option value="">Geen profiel</option>
            {profiles.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
          <button className="btn btn-main px-2.5" title="Versturen (Enter)" disabled={!ready || !text.trim() || !!active} onClick={send}>
            <CornerDownLeft size={15} />
          </button>
        </div>
      </div>
    </div>
  );
}
