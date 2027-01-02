import { Brain, Check, Download, ThumbsDown, ThumbsUp, Trash2, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { del, post, put } from "../lib/api";
import { bytes, when } from "../lib/format";
import { attempt, loadStyle, openDialog, saveSettings, toast, useStore } from "../store";
import type { Style, StyleRule, Task } from "../types";

const REASONS = {
  cut_off: "Te vroeg afgekapt",
  too_many_cuts: "Te veel geknipt",
  too_slow: "Te traag",
  too_busy: "Te druk",
  too_plain: "Te saai",
  too_long: "Te lang",
  too_short: "Te kort",
  bad_ending: "Einde klopt niet",
  wrong_parts: "Verkeerde stukken",
} as const;
type Reason = keyof typeof REASONS;

const show = (style: Style | undefined) => style && useStore.setState({ style });
const one = (n: number, single: string, many: string) => `${n} ${n === 1 ? single : many}`;

/** Changes the number in a learned rule. */
function Amount({ rule }: { rule: StyleRule }) {
  const { min, max, step, percent } = rule.range!;
  const factor = percent ? 100 : 1;
  const text = String(+(rule.value! * factor).toFixed(2));
  const [v, setV] = useState(text);
  useEffect(() => setV(text), [text]);
  const save = () => {
    const value = +v / factor;
    if (!v || v === text) return setV(text);
    void attempt(() => put<Style>(`/style/rules/${encodeURIComponent(rule.id)}`, { value: Math.min(max, Math.max(min, value)) })).then((s) => (s ? show(s) : setV(text)));
  };
  return (
    <label className="flex items-center gap-1 text-xs text-dim">
      <input
        type="number"
        className="field h-7 w-16 text-right font-mono"
        aria-label={`Waarde: ${rule.text}`}
        min={min * factor}
        max={max * factor}
        step={step * factor}
        value={v}
        onChange={(e) => setV(e.target.value)}
        onBlur={save}
        onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
      />
      {percent ? "%" : "s"}
    </label>
  );
}

function RuleRow({ rule }: { rule: StyleRule }) {
  const path = `/style/rules/${encodeURIComponent(rule.id)}`;
  const words = rule.origin !== "learned" && !rule.range && !rule.of;
  const change = (c: object) => void attempt(() => put<Style>(path, c)).then((s) => (s ? show(s) : loadStyle()));
  const follow = (enabled: boolean) => {
    // The box responds at once; the answer of the server follows.
    useStore.setState((s) => ({ style: s.style && { ...s.style, rules: s.style.rules.map((r) => (r.id === rule.id ? { ...r, enabled } : r)) } }));
    change({ enabled });
  };
  const source = rule.of > 0 ? `Gezien in ${rule.times} van de ${one(rule.of, "video", "video’s")}` : rule.origin === "told" ? "Door jou gezegd" : "Door jou ingesteld";
  return (
    <li className="flex items-center gap-2.5 rounded-md bg-raised px-3 py-1.5" data-testid="style-rule">
      <input type="checkbox" aria-label={`Volgen: ${rule.text}`} checked={rule.enabled} onChange={(e) => follow(e.target.checked)} />
      <div className={`min-w-0 flex-1 ${rule.enabled ? "" : "opacity-50"}`}>
        {words ? (
          <input
            key={rule.text}
            className="w-full truncate rounded bg-transparent"
            aria-label="Regel"
            defaultValue={rule.text}
            maxLength={200}
            onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
            onBlur={(e) => {
              const text = e.target.value.trim();
              if (text && text !== rule.text) change({ text });
              else e.target.value = rule.text;
            }}
          />
        ) : (
          rule.text
        )}
        <div className="text-xs text-dim">{source}</div>
      </div>
      {rule.range && <Amount rule={rule} />}
      <button className="tool size-6" title="Vergeten" onClick={() => void attempt(() => del(path)).then(show)}>
        <Trash2 size={13} />
      </button>
    </li>
  );
}

export function StyleTab() {
  const { style, settings } = useStore();
  const [text, setText] = useState("");
  useEffect(() => void loadStyle(), []);
  if (!style) return null;
  const { rules, noticed, videos } = style;
  return (
    <>
      <div>
        <h3 className="font-semibold">Mijn stijl</h3>
        <p className="mt-0.5 max-w-prose text-xs text-dim">
          Cutline kijkt wat je verandert aan het werk van de AI. Komt iets vaker terug, dan wordt het een regel. De AI en de snelle acties houden zich daaraan, tenzij je om iets anders vraagt.
        </p>
      </div>
      <label className="flex items-start gap-2.5">
        <input
          type="checkbox"
          className="mt-0.5"
          checked={settings!.learning}
          onChange={(e) => void saveSettings({ learning: e.target.checked }).then(loadStyle)}
        />
        <span>
          Leren van mijn aanpassingen
          <span className="block max-w-prose text-xs text-dim">
            Dat gebeurt als je een video exporteert of beoordeelt. Alles blijft op deze computer. Alleen de regels, en kort wat je in je laatste drie video’s veranderde, gaan mee met je opdracht aan de AI.
          </span>
        </span>
      </label>

      <div className="space-y-2" data-testid="style-examples">
        <label className="flex items-start gap-2.5">
          <input
            type="checkbox"
            className="mt-0.5"
            checked={settings!.learning && settings!.examples}
            disabled={!settings!.learning}
            onChange={(e) => void saveSettings({ examples: e.target.checked })}
          />
          <span>
            Mijn montages bewaren als lesmateriaal
            <span className="block max-w-prose text-xs text-dim">
              Voor een eigen AI die leert monteren zoals jij. Cutline bewaart wat de AI maakte, wat jij ervan maakte en wat er in de opname gezegd wordt, ook als je het project later verwijdert. De opname zelf wordt niet gekopieerd. Alles blijft op deze computer.
            </span>
          </span>
        </label>
        <div className="ml-6 flex items-center gap-2 text-xs text-dim">
          <span>
            {style.examples.count ? `${one(style.examples.count, "montage", "montages")} bewaard (${bytes(style.examples.bytes)})` : "Nog geen montages bewaard. Laat de AI een video maken, verbeter hem en exporteer hem."}
          </span>
          {style.examples.count > 0 && (
            <>
              <a className="btn h-7" href="/api/v1/style/examples" download>
                <Download size={13} /> Opslaan als bestand
              </a>
              <button className="btn h-7" onClick={() => confirm("Alle bewaarde montages wissen? Je regels blijven staan.") && void attempt(() => del("/style/examples")).then(show)}>
                <Trash2 size={13} /> Wissen
              </button>
            </>
          )}
        </div>
      </div>

      <h3 className="font-semibold">Regels</h3>
      {rules.length ? (
        <ul className="space-y-1">
          {rules.map((r) => (
            <RuleRow key={r.id} rule={r} />
          ))}
        </ul>
      ) : (
        <p className="text-xs text-dim">Nog geen regels. Laat de AI een video maken, pas hem aan en exporteer hem. Of typ hieronder zelf een regel.</p>
      )}
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          void attempt(() => post<Style>("/style/rules", { text })).then((s) => s && (show(s), setText("")));
        }}
      >
        <input className="field" maxLength={200} aria-label="Nieuwe regel" placeholder="Bijvoorbeeld: begin altijd met het grappigste moment" value={text} onChange={(e) => setText(e.target.value)} />
        <button className="btn" disabled={!text.trim()}>
          Toevoegen
        </button>
      </form>

      {noticed.length > 0 && (
        <>
          <div>
            <h3 className="font-semibold">Dit viel op</h3>
            <p className="mt-0.5 text-xs text-dim">Eén keer gezien. Gebeurt het nog eens, dan wordt het vanzelf een regel.</p>
          </div>
          <ul className="space-y-1">
            {noticed.map((r) => (
              <li key={r.id} className="flex items-center gap-2 rounded-md border border-line px-3 py-1.5" data-testid="style-noticed">
                <span className="min-w-0 flex-1">{r.text}</span>
                <button className="btn h-7" onClick={() => void attempt(() => put<Style>(`/style/rules/${encodeURIComponent(r.id)}`, { enabled: true })).then(show)}>
                  <Check size={13} /> Onthouden
                </button>
                <button className="tool size-7" title="Negeren" onClick={() => void attempt(() => del(`/style/rules/${encodeURIComponent(r.id)}`)).then(show)}>
                  <X size={14} />
                </button>
              </li>
            ))}
          </ul>
        </>
      )}

      {videos.length > 0 && (
        <>
          <div>
            <h3 className="font-semibold">Zoveel van het AI-werk liet je staan</h3>
            <p className="mt-0.5 text-xs text-dim">Hoe hoger, hoe minder je zelf hoefde te veranderen. Klik op een video om te zien wat dat was.</p>
          </div>
          <div>
            {videos.slice(0, 12).map((v) => {
              const notes = [...v.changes, ...v.reasons.map((r) => `Jouw oordeel: ${REASONS[r as Reason].toLowerCase()}`)];
              return (
                <details key={v.id} data-testid="style-video">
                  <summary className="grid cursor-pointer list-none grid-cols-[minmax(0,1fr)_minmax(0,1.3fr)_3rem] items-center gap-3 rounded px-1.5 py-1 hover:bg-raised">
                    <span className="truncate">
                      {v.name || "Verwijderd project"} <span className="text-xs text-dim">{when(v.at)}</span>
                    </span>
                    <span className="block border-l border-line">
                      {v.kept != null && <span className="block h-2.5 rounded-r bg-chart" style={{ width: `${v.kept * 100}%` }} />}
                    </span>
                    <span className="text-right font-mono text-xs">{v.kept != null ? `${Math.round(v.kept * 100)}%` : v.good === false ? "Matig" : ""}</span>
                  </summary>
                  <ul className="mb-2 ml-5 list-disc text-xs text-dim">
                    {(notes.length ? notes : ["Niets veranderd"]).map((n) => (
                      <li key={n}>{n}</li>
                    ))}
                  </ul>
                </details>
              );
            })}
          </div>
        </>
      )}

      {(rules.length > 0 || videos.length > 0 || style.examples.count > 0) && (
        <button className="btn" onClick={() => confirm("Alles vergeten wat Cutline over je stijl weet, ook je eigen regels en bewaarde montages?") && void attempt(() => del("/style")).then(show)}>
          <Trash2 size={13} /> Alles vergeten
        </button>
      )}
    </>
  );
}

/** Opens the rules, and shows how many there are. */
export function StyleLink() {
  const style = useStore((s) => s.style);
  if (!style) return null;
  const n = style.rules.filter((r) => r.enabled).length;
  return (
    <button className="flex w-full items-center gap-1.5 text-left text-xs text-dim hover:text-ink" title="Wat Cutline over je smaak heeft geleerd" onClick={() => void openDialog("settings", "Mijn stijl")}>
      <Brain size={13} className="text-accent" />
      Mijn stijl: {n ? one(n, "regel", "regels") : "nog geen regels"}
      {style.noticed.length > 0 && ` · ${one(style.noticed.length, "ding viel op", "dingen vielen op")}`}
    </button>
  );
}

/** Asks what the user thinks of the result of an assignment. `undone` means it was thrown away. */
export function Rating({ task, undone }: { task: Task; undone: boolean }) {
  const learning = useStore((s) => s.settings?.learning);
  const [open, setOpen] = useState(false);
  const [reasons, setReasons] = useState<Reason[]>([]);
  const [note, setNote] = useState("");
  const given = task.result?.rating as "good" | "bad" | undefined;
  const form = useRef<HTMLDivElement>(null);
  useEffect(() => void (undone && !given && setOpen(true)), [undone, given]);
  useEffect(() => void (open && form.current?.scrollIntoView({ block: "nearest" })), [open]);
  if (!learning) return null;
  const busy = useStore((s) => s.tasks.some((t) => t.project_id === task.project_id && t.kind === "ai" && ["queued", "running"].includes(t.status)));
  const rate = (good: boolean, again = false) =>
    void attempt(async () => {
      show(await post<Style>(`/tasks/${task.id}/rating`, good ? { good } : { good, reasons, note }));
      if (again) {
        const wrong = [...reasons.map((r) => REASONS[r].toLowerCase()), note.trim()].filter(Boolean).join(", ");
        const { prompt, mode, profile_id, local } = task.params;
        await post("/ai/tasks", { project_id: task.project_id, mode, profile_id, local, prompt: `${prompt}\n\nMaak de video opnieuw. Dit was niet goed aan de vorige versie: ${wrong}.` });
      } else toast(good ? "Mooi. Cutline onthoudt hoe je het hebt gelaten." : "Onthouden. De volgende video houdt hier rekening mee.");
      setOpen(false);
      setNote("");
    });
  return (
    <div className="space-y-2" data-testid="rating">
      <div className="flex items-center gap-1.5">
        <span className="flex-1">{given ? "Je oordeel" : undone ? "Wat was er niet goed?" : "Hoe is het geworden?"}</span>
        <button className={`btn h-7 ${given === "good" ? "text-good" : ""}`} aria-pressed={given === "good"} onClick={() => rate(true)}>
          <ThumbsUp size={13} /> Goed
        </button>
        <button className={`btn h-7 ${given === "bad" ? "text-bad" : ""}`} aria-pressed={given === "bad"} aria-expanded={open} onClick={() => setOpen(!open)}>
          <ThumbsDown size={13} /> Kan beter
        </button>
      </div>
      {open && (
        <div ref={form} className="space-y-2 rounded-lg border border-line p-2.5">
          <div className="flex flex-wrap gap-1.5">
            {(Object.keys(REASONS) as Reason[]).map((r) => (
              <button
                key={r}
                aria-pressed={reasons.includes(r)}
                className={`rounded-md border px-2 py-1 ${reasons.includes(r) ? "border-accent text-ink" : "border-line hover:text-ink"}`}
                onClick={() => setReasons((l) => (l.includes(r) ? l.filter((x) => x !== r) : [...l, r]))}
              >
                {REASONS[r]}
              </button>
            ))}
          </div>
          <input className="field text-xs" maxLength={200} aria-label="Wat moet voortaan anders?" placeholder="Wat moet voortaan anders? (mag leeg)" value={note} onChange={(e) => setNote(e.target.value)} />
          <div className="flex gap-1.5">
            <button className="btn btn-main flex-1" disabled={busy || (!reasons.length && !note.trim())} onClick={() => rate(false, true)}>
              Opnieuw maken
            </button>
            <button className="btn flex-1" disabled={!reasons.length && !note.trim()} onClick={() => rate(false)}>
              Alleen onthouden
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
