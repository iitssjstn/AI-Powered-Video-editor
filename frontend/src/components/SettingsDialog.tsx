import { Copy, Trash2 } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { del, get, patch, post, put } from "../lib/api";
import { money, when } from "../lib/format";
import { ACTIONS, type Action, combo, keyFor } from "../lib/shortcuts";
import { attempt, saveSettings, toast, useStore } from "../store";
import type { Profile, Provider, Purpose, Usage, UserInfo } from "../types";
import { Dialog } from "./Dialog";
import { Row } from "./Inspector";
import { StyleTab } from "./StyleTab";

const KINDS: Record<string, [string, string]> = {
  anthropic: ["Anthropic Claude", ""],
  openai: ["OpenAI", ""],
  gemini: ["Google Gemini", ""],
  openrouter: ["OpenRouter", ""],
  nvidia: ["Nvidia", ""],
  ollama: ["Ollama", "http://localhost:11434/v1"],
  lm_studio: ["LM Studio", "http://localhost:1234/v1"],
  custom: ["Ander OpenAI-compatibel adres", "http://"],
};
/** Providers that only have chat models, so no speech recognition. */
const DEAF = ["anthropic", "gemini", "openrouter", "nvidia"];
const PURPOSES: Record<Purpose, [string, string]> = {
  editing: ["Montagebeslissingen", "De AI-chat. Ook gebruikt waar hieronder niets is gekozen."],
  video_analysis: ["Videoanalyse", "Scènes beschrijven."],
  image_recognition: ["Beeldherkenning", "Losse beelden bekijken tijdens de montage."],
  audio_analysis: ["Audioanalyse", "Belangrijke gespreksmomenten vinden."],
  transcription: ["Transcriptie", "Laat dit op Lokaal staan: gratis, en je geluid blijft op deze computer. De meeste providers kunnen dit niet."],
  quality_control: ["Kwaliteitscontrole", "Het eindresultaat beoordelen. Leeg: alleen technische controles."],
};

function Head({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div>
      <h3 className="font-semibold">{title}</h3>
      {children && <p className="mt-0.5 max-w-prose text-xs text-dim">{children}</p>}
    </div>
  );
}

function ProviderForm({ old, done }: { old?: Provider; done: () => void }) {
  const [v, setV] = useState({ kind: old?.kind ?? "anthropic", name: old?.name ?? "", base_url: old?.base_url ?? "", api_key: "" });
  const set = (p: object) => setV({ ...v, ...p });
  const local = ["ollama", "lm_studio", "custom"].includes(v.kind);
  return (
    <form
      className="space-y-2 rounded-lg border border-line p-3"
      onSubmit={(e) => {
        e.preventDefault();
        const body = { ...v, name: v.name || KINDS[v.kind][0], api_key: v.api_key || undefined, prices: old?.prices ?? {} };
        void attempt(() => (old ? put(`/providers/${old.id}`, body) : post("/providers", body))).then((r) => r && done());
      }}
    >
      <Row label="Provider">
        <select className="field" value={v.kind} disabled={!!old} onChange={(e) => set({ kind: e.target.value, base_url: KINDS[e.target.value][1] })}>
          {Object.entries(KINDS).map(([k, [l]]) => (
            <option key={k} value={k}>
              {l}
            </option>
          ))}
        </select>
      </Row>
      <Row label="Naam">
        <input className="field" placeholder={KINDS[v.kind][0]} value={v.name} onChange={(e) => set({ name: e.target.value })} />
      </Row>
      <Row label="Adres">
        <input className="field" placeholder={local ? "" : "Standaardadres van de provider"} value={v.base_url} onChange={(e) => set({ base_url: e.target.value })} />
      </Row>
      <Row label="API-key">
        <input className="field" type="password" autoComplete="off" placeholder={old?.has_key ? "Opgeslagen, vul in om te vervangen" : local ? "Niet nodig voor lokale modellen" : ""} value={v.api_key} onChange={(e) => set({ api_key: e.target.value })} />
      </Row>
      <div className="flex gap-2">
        <button className="btn btn-main">Opslaan</button>
        <button type="button" className="btn" onClick={done}>
          Annuleren
        </button>
      </div>
    </form>
  );
}

function ModelPicker({ purpose, providers, reload }: { purpose: Purpose; providers: Provider[]; reload: () => void }) {
  const settings = useStore((s) => s.settings)!;
  const chosen = settings.models[purpose];
  const [provider, setProvider] = useState(chosen?.provider_id ?? "");
  const [model, setModel] = useState(chosen?.model ?? "");
  const [models, setModels] = useState<{ id: string; name: string; price?: { input: number; output: number } }[]>([]);
  useEffect(() => {
    if (provider) get<typeof models>(`/providers/${provider}/models`).then(setModels).catch(() => setModels([]));
  }, [provider]);
  const save = (provider_id: string, m: string) => {
    const next = { ...settings.models };
    if (provider_id && m) next[purpose] = { provider_id, model: m };
    else delete next[purpose];
    const p = providers.find((x) => x.id === provider_id);
    const price = models.find((x) => x.id === m)?.price;
    void saveSettings({ models: next });
    // Keep published prices with the provider, so cost estimates work.
    if (p && price && !p.prices[m]) void put(`/providers/${p.id}`, { name: p.name, kind: p.kind, base_url: p.base_url, prices: { ...p.prices, [m]: price } }).then(reload, () => {});
  };
  const p = providers.find((x) => x.id === provider);
  const price = p?.prices[model];
  const known = price ?? models.find((m) => m.id === model)?.price;
  return (
    <div className="grid grid-cols-[1fr_170px_1fr] items-start gap-2">
      <div>
        <div>{PURPOSES[purpose][0]}</div>
        <div className="text-xs text-dim">
          {purpose === "transcription" && p && DEAF.includes(p.kind) ? `${p.name} kan geen spraak uitschrijven. Cutline doet dit nu op deze computer.` : PURPOSES[purpose][1]}
        </div>
      </div>
      <select
        className="field"
        aria-label={`Provider voor ${PURPOSES[purpose][0]}`}
        value={provider}
        onChange={(e) => {
          setProvider(e.target.value);
          setModel("");
          setModels([]);
          if (!e.target.value) save("", "");
        }}
      >
        <option value="">{purpose === "transcription" ? "Lokaal" : "Niet ingesteld"}</option>
        {providers
          .filter((x) => purpose !== "transcription" || !DEAF.includes(x.kind) || x.id === provider)
          .map((x) => (
            <option key={x.id} value={x.id}>
              {x.name}
            </option>
          ))}
      </select>
      {provider && (
        <div>
          <input
            className="field"
            list={`models-${purpose}`}
            placeholder="Model"
            aria-label={`Model voor ${PURPOSES[purpose][0]}`}
            value={model}
            onChange={(e) => {
              setModel(e.target.value);
              if (models.some((m) => m.id === e.target.value)) save(provider, e.target.value);
            }}
            onBlur={() => model !== (chosen?.model ?? "") && save(provider, model.trim())}
          />
          <datalist id={`models-${purpose}`}>
            {models.map((m) => (
              <option key={m.id} value={m.id}>
                {m.name}
              </option>
            ))}
          </datalist>
          {model && p && (
            <button
              className="mt-1 text-xs text-dim hover:text-ink"
              onClick={() => {
                const t = prompt("Prijs in dollar per miljoen tokens: invoer / uitvoer", known ? `${known.input} / ${known.output}` : "");
                const [input, output] = (t ?? "").replaceAll(",", ".").split("/").map(Number);
                if (t && input >= 0 && output >= 0)
                  void attempt(() => put(`/providers/${p.id}`, { name: p.name, kind: p.kind, base_url: p.base_url, prices: { ...p.prices, [model]: { input, output } } })).then(reload);
              }}
            >
              {p.local ? "Lokaal model" : known ? `$ ${known.input} in, $ ${known.output} uit per miljoen tokens` : "Prijs onbekend. Invullen"}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

function Models() {
  const [providers, setProviders] = useState<Provider[] | null>(null);
  const [form, setForm] = useState<Provider | "new" | null>(null);
  const [usage, setUsage] = useState<Usage[]>([]);
  const load = () =>
    void attempt(async () => {
      setProviders(await get<Provider[]>("/providers"));
      setUsage(await get<Usage[]>("/usage"));
    });
  useEffect(load, []);
  if (!providers) return null;
  return (
    <>
      <Head title="Providers">Gebruik je eigen API-key of een model op je eigen computer. Keys worden versleuteld opgeslagen en alleen naar het ingestelde adres gestuurd.</Head>
      {providers.map((p) =>
        form === p ? (
          <ProviderForm key={p.id} old={p} done={() => (setForm(null), load())} />
        ) : (
          <div key={p.id} className="flex items-center gap-2 rounded-lg bg-raised px-3 py-2">
            <div className="min-w-0 flex-1">
              <div className="font-medium">{p.name}</div>
              <div className="truncate text-xs text-dim">
                {p.base_url} {p.local && "· lokaal"}
              </div>
            </div>
            <button className="btn" onClick={() => void attempt(async () => toast(`Verbinding werkt: ${(await get<unknown[]>(`/providers/${p.id}/models`)).length} modellen`))}>
              Testen
            </button>
            <button className="btn" onClick={() => setForm(p)}>
              Wijzigen
            </button>
            <button className="tool" title="Verwijderen" onClick={() => confirm(`${p.name} verwijderen?`) && void attempt(() => del(`/providers/${p.id}`)).then(async () => (useStore.setState({ settings: await get("/settings") }), load()))}>
              <Trash2 size={15} />
            </button>
          </div>
        ),
      )}
      {form === "new" ? (
        <ProviderForm done={() => (setForm(null), load())} />
      ) : (
        <button className="btn" onClick={() => setForm("new")}>
          Provider toevoegen
        </button>
      )}
      {providers.length > 0 && (
        <>
          <Head title="Model per taak" />
          <div className="space-y-3">
            {(Object.keys(PURPOSES) as Purpose[]).map((p) => (
              <ModelPicker key={p + providers.map((x) => x.id).join()} purpose={p} providers={providers} reload={load} />
            ))}
          </div>
        </>
      )}
      {usage.length > 0 && (
        <>
          <Head title="Verbruik tot nu toe" />
          <table className="w-full text-left text-xs">
            <tbody>
              {usage.map((u) => (
                <tr key={u.purpose + u.model} className="border-t border-line">
                  <td className="py-1.5">{u.model}</td>
                  <td>{PURPOSES[u.purpose as Purpose]?.[0]}</td>
                  <td className="text-right font-mono">{(u.input + u.cached + u.output).toLocaleString("nl-NL")} tokens</td>
                  <td className="text-right font-mono">{u.cost == null ? "prijs onbekend" : `± ${money(u.cost)}`}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
    </>
  );
}

function PrivacyTab() {
  const { settings, system } = useStore();
  const p = settings!.privacy;
  const box = (k: keyof typeof p, label: string, note: string, disabled = false) => (
    <label className={`flex gap-2.5 ${disabled ? "opacity-50" : ""}`}>
      <input type="checkbox" className="mt-0.5" checked={p[k]} disabled={disabled} onChange={(e) => void saveSettings({ privacy: { ...p, [k]: e.target.checked } })} />
      <span>
        {label}
        <span className="block text-xs text-dim">{note}</span>
      </span>
    </label>
  );
  return (
    <>
      <Head title="Wat mag naar externe AI-providers?">Geldt voor providers buiten deze computer en je eigen netwerk. Videobestanden zelf worden nooit verstuurd.</Head>
      {box("local_only", "Alles lokaal houden", "Externe providers worden helemaal niet gebruikt.")}
      {box("transcripts", "Transcripts en teksten", "Wat er in je video’s wordt gezegd.", p.local_only)}
      {box("frames", "Stilstaande beelden", "Losse, verkleinde beelden, zodat de AI kan zien wat er gebeurt.", p.local_only)}
      {box("audio", "Geluid", "Alleen nodig voor transcriptie door een externe provider.", p.local_only)}
      <Head title="Spraakherkenning op deze computer">Grotere modellen zijn nauwkeuriger en langzamer. Het model wordt bij het eerste gebruik eenmalig gedownload.</Head>
      <Row label="Whisper">
        <select className="field max-w-60" value={settings!.whisper_model} onChange={(e) => void saveSettings({ whisper_model: e.target.value })}>
          {["tiny", "base", "small", "medium", "large-v3-turbo", "large-v3"].map((m) => (
            <option key={m}>{m}</option>
          ))}
        </select>
      </Row>
      {!system?.worker.transcribe && <p className="text-xs text-bad">De lokale spraakherkenning is niet geïnstalleerd.</p>}
    </>
  );
}

function Keys() {
  const settings = useStore((s) => s.settings)!;
  const [busy, setBusy] = useState<Action | null>(null);
  return (
    <>
      <Head title="Sneltoetsen">Klik op een toets en druk de nieuwe combinatie in.</Head>
      <div className="grid gap-x-8 gap-y-1 sm:grid-cols-2">
        {(Object.keys(ACTIONS) as Action[]).map((a) => (
          <div key={a} className="flex items-center justify-between gap-2">
            <span>{ACTIONS[a][0]}</span>
            <button
              className={`h-7 min-w-20 rounded-md border px-2 font-mono text-xs ${busy === a ? "border-accent" : "border-line bg-bg"}`}
              onClick={() => setBusy(a)}
              onBlur={() => setBusy(null)}
              onKeyDown={(e) => {
                if (busy !== a) return;
                e.preventDefault();
                e.stopPropagation();
                const c = combo(e.nativeEvent);
                if (!c) return;
                const clash = (Object.keys(ACTIONS) as Action[]).find((x) => x !== a && keyFor(x, settings.shortcuts) === c);
                if (clash) toast(`${c} wordt al gebruikt voor “${ACTIONS[clash][0]}”.`, true);
                else void saveSettings({ shortcuts: { ...settings.shortcuts, [a]: c } });
                setBusy(null);
              }}
            >
              {busy === a ? "Druk toets" : keyFor(a, settings.shortcuts)}
            </button>
          </div>
        ))}
      </div>
      <button className="btn" onClick={() => void saveSettings({ shortcuts: {} })}>
        Standaardtoetsen herstellen
      </button>
    </>
  );
}

const EMPTY = { width: 1920, height: 1080, target_seconds: 0, pace: "normal", captions: "none", audience: "", loudness_lufs: -14, instructions: "" };

function Profiles() {
  const profiles = useStore((s) => s.profiles);
  const [name, setName] = useState("");
  const [v, setV] = useState<Profile["profile"]>(EMPTY);
  const load = async () => useStore.setState({ profiles: await get<Profile[]>("/profiles") });
  const set = (p: object) => setV({ ...v, ...p });
  return (
    <>
      <Head title="Montageprofielen">Een profiel vertelt de AI welk formaat, tempo en welke stijl je wilt. Kies het onder de chat.</Head>
      <ul className="space-y-1">
        {profiles.map((p) => (
          <li key={p.id} className="flex items-center gap-2 rounded-md bg-raised px-3 py-1.5">
            <span className="w-44 truncate font-medium">{p.name}</span>
            <span className="flex-1 truncate text-xs text-dim" title={p.profile.instructions}>
              {p.profile.width}×{p.profile.height} · {p.profile.instructions}
            </span>
            <button className="tool size-6" title="Als basis gebruiken" onClick={() => (setV(p.profile), setName(`${p.name} (eigen)`))}>
              <Copy size={13} />
            </button>
            {!p.builtin && (
              <button className="tool size-6" title="Verwijderen" onClick={() => void attempt(() => del(`/profiles/${p.id}`)).then(load)}>
                <Trash2 size={13} />
              </button>
            )}
          </li>
        ))}
      </ul>
      <form
        className="space-y-2 rounded-lg border border-line p-3"
        onSubmit={(e) => {
          e.preventDefault();
          void attempt(() => post("/profiles", { name, profile: v })).then((r) => r && (setName(""), setV(EMPTY), load()));
        }}
      >
        <Head title="Eigen profiel" />
        <Row label="Naam">
          <input className="field" value={name} onChange={(e) => setName(e.target.value)} />
        </Row>
        <Row label="Formaat">
          <select className="field" value={`${v.width}x${v.height}`} onChange={(e) => set({ width: +e.target.value.split("x")[0], height: +e.target.value.split("x")[1] })}>
            <option value="1920x1080">Horizontaal</option>
            <option value="1080x1920">Verticaal</option>
            <option value="1080x1080">Vierkant</option>
          </select>
        </Row>
        <Row label="Lengte (s)">
          <input type="number" min={0} className="field" value={v.target_seconds} onChange={(e) => set({ target_seconds: +e.target.value })} />
        </Row>
        <Row label="Tempo">
          <select className="field" value={v.pace} onChange={(e) => set({ pace: e.target.value })}>
            <option value="calm">Rustig</option>
            <option value="normal">Normaal</option>
            <option value="fast">Snel</option>
          </select>
        </Row>
        <Row label="Ondertitels">
          <select className="field" value={v.captions} onChange={(e) => set({ captions: e.target.value })}>
            <option value="none">Geen</option>
            <option value="clean">Rustig</option>
            <option value="bold">Groot</option>
            <option value="karaoke">Karaoke</option>
          </select>
        </Row>
        <Row label="Doelgroep">
          <input className="field" value={v.audience} onChange={(e) => set({ audience: e.target.value })} />
        </Row>
        <textarea className="field" rows={3} aria-label="Stijl" placeholder="Beschrijf je stijl: opbouw, overgangen, wat er altijd in of juist uit moet" value={v.instructions} onChange={(e) => set({ instructions: e.target.value })} />
        <button className="btn btn-main" disabled={!name.trim()}>
          Profiel bewaren
        </button>
      </form>
    </>
  );
}

function Access() {
  const [keys, setKeys] = useState<{ id: string; name: string; prefix: string; scopes: string[]; last_used_at?: number }[]>([]);
  const [hooks, setHooks] = useState<{ id: string; url: string }[]>([]);
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [scopes, setScopes] = useState(["read", "write", "render", "ai"]);
  const [secret, setSecret] = useState<[string, string] | null>(null);
  const load = () =>
    void attempt(async () => {
      setKeys(await get("/api-keys"));
      setHooks(await get("/webhooks"));
    });
  useEffect(load, []);
  return (
    <>
      <Head title="API-keys">
        Voor andere programma’s. Adres: <code>{location.origin}/api/v1</code>. Zie de{" "}
        <a className="underline" href="/api/docs" target="_blank" rel="noreferrer">
          documentatie
        </a>
        .
      </Head>
      {secret && (
        <div className="rounded-lg border border-accent p-3">
          <p className="text-xs">{secret[0]} Bewaar deze nu, hij wordt maar één keer getoond.</p>
          <code className="mt-1 block font-mono text-xs break-all select-all">{secret[1]}</code>
        </div>
      )}
      {keys.map((k) => (
        <div key={k.id} className="flex items-center gap-2 rounded-md bg-raised px-3 py-1.5">
          <span className="font-medium">{k.name}</span>
          <span className="flex-1 truncate text-xs text-dim">
            {k.prefix}… · {k.scopes.join(", ")} · {k.last_used_at ? `gebruikt ${when(k.last_used_at)}` : "nooit gebruikt"}
          </span>
          <button className="tool size-6" title="Intrekken" onClick={() => void attempt(() => del(`/api-keys/${k.id}`)).then(load)}>
            <Trash2 size={13} />
          </button>
        </div>
      ))}
      <form
        className="space-y-2"
        onSubmit={(e) => {
          e.preventDefault();
          void attempt(async () => {
            const r = await post<{ key: string }>("/api-keys", { name, scopes });
            setSecret(["De nieuwe API-key.", r.key]);
            setName("");
            load();
          });
        }}
      >
        <div className="flex flex-wrap gap-4 text-xs">
          {[["read", "Lezen"], ["write", "Bewerken"], ["render", "Exporteren"], ["ai", "AI"]].map(([k, l]) => (
            <label key={k} className="flex items-center gap-1.5">
              <input type="checkbox" checked={scopes.includes(k)} onChange={(e) => setScopes(e.target.checked ? [...scopes, k] : scopes.filter((s) => s !== k))} /> {l}
            </label>
          ))}
        </div>
        <div className="flex gap-2">
          <input className="field" placeholder="Naam van het programma" value={name} onChange={(e) => setName(e.target.value)} />
          <button className="btn" disabled={!name.trim() || !scopes.length}>
            API-key maken
          </button>
        </div>
      </form>
      <Head title="Webhooks">Cutline meldt afgeronde taken aan deze adressen, ondertekend met een geheim.</Head>
      {hooks.map((h) => (
        <div key={h.id} className="flex items-center gap-2 rounded-md bg-raised px-3 py-1.5">
          <span className="flex-1 truncate">{h.url}</span>
          <button className="tool size-6" title="Verwijderen" onClick={() => void attempt(() => del(`/webhooks/${h.id}`)).then(load)}>
            <Trash2 size={13} />
          </button>
        </div>
      ))}
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          void attempt(async () => {
            const r = await post<{ secret: string }>("/webhooks", { url });
            setSecret(["Het geheim van de webhook.", r.secret]);
            setUrl("");
            load();
          });
        }}
      >
        <input className="field" type="url" placeholder="https://" value={url} onChange={(e) => setUrl(e.target.value)} />
        <button className="btn" disabled={!url}>
          Webhook toevoegen
        </button>
      </form>
    </>
  );
}

function Users() {
  const me = useStore((s) => s.user)!;
  const [list, setList] = useState<UserInfo[]>([]);
  const [v, setV] = useState({ email: "", password: "", role: "editor" });
  const load = () => void attempt(async () => setList(await get("/users")));
  useEffect(load, []);
  return (
    <>
      <Head title="Gebruikers">Iedereen ziet alleen de eigen projecten en media.</Head>
      {list.map((u) => (
        <div key={u.id} className="flex items-center gap-2 rounded-md bg-raised px-3 py-1.5">
          <span className="flex-1 truncate">
            {u.name} <span className="text-xs text-dim">{u.email}</span>
          </span>
          <select className="field w-32" aria-label={`Rol van ${u.name}`} disabled={u.id === me.id} value={u.role} onChange={(e) => void attempt(() => patch(`/users/${u.id}`, { role: e.target.value })).then(load)}>
            <option value="admin">Beheerder</option>
            <option value="editor">Editor</option>
            <option value="viewer">Kijker</option>
          </select>
          <button className="btn h-7 w-24" disabled={u.id === me.id} onClick={() => void attempt(() => patch(`/users/${u.id}`, { disabled: !u.disabled })).then(load)}>
            {u.disabled ? "Toelaten" : "Blokkeren"}
          </button>
        </div>
      ))}
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          void attempt(() => post("/users", v)).then((r) => r && (setV({ ...v, email: "", password: "" }), load()));
        }}
      >
        <input className="field" type="email" placeholder="E-mailadres" value={v.email} onChange={(e) => setV({ ...v, email: e.target.value })} />
        <input className="field" type="password" autoComplete="new-password" placeholder="Wachtwoord (min. 10 tekens)" value={v.password} onChange={(e) => setV({ ...v, password: e.target.value })} />
        <button className="btn" disabled={!v.email || v.password.length < 10}>
          Toevoegen
        </button>
      </form>
    </>
  );
}

function SystemTab() {
  const { system, settings } = useStore();
  const enc = system?.capabilities.encoders.filter((e) => e.available) ?? [];
  const part = (ok: boolean | undefined, l: string) => (
    <li>
      <span className={ok ? "text-good" : "text-dim"}>{ok ? "Beschikbaar" : "Niet geïnstalleerd"}</span> · {l}
    </li>
  );
  return (
    <>
      <Head title="Weergave" />
      <Row label="Thema">
        <select className="field max-w-60" value={settings!.theme} onChange={(e) => void saveSettings({ theme: e.target.value as "dark" })}>
          <option value="dark">Donker</option>
          <option value="light">Licht</option>
          <option value="system">Volgt het systeem</option>
        </select>
      </Row>
      <Head title="Lokale analyse" />
      <ul className="space-y-0.5 text-xs">
        {part(true, "Scènes, beweging, beeldkwaliteit, geluid en stiltes")}
        {part(system?.worker.transcribe, "Spraakherkenning (Whisper)")}
        {part(system?.worker.detect, "Gezichten en objecten")}
        {part(system?.worker.diarize, "Sprekers onderscheiden")}
      </ul>
      <Head title="Werkende video-encoders" />
      <ul className="space-y-0.5 font-mono text-xs">
        {enc.map((e) => (
          <li key={e.name}>
            {e.name} <span className="text-dim">({e.hardware === "cpu" ? "processor" : e.hardware})</span>
          </li>
        ))}
      </ul>
      <p className="text-xs text-dim">
        Cutline {system?.version} · {system?.capabilities.ffmpeg_version}
      </p>
    </>
  );
}

export function SettingsDialog() {
  const { user, system, settingsTab } = useStore();
  const tabs: [string, () => ReactNode][] = [
    ["AI-modellen", Models],
    ["Mijn stijl", StyleTab],
    ["Privacy", PrivacyTab],
    ["Montageprofielen", Profiles],
    ["Sneltoetsen", Keys],
    ["API en webhooks", Access],
    ...(user?.role === "admin" && !system?.desktop ? [["Gebruikers", Users] as [string, () => ReactNode]] : []),
    ["Systeem", SystemTab],
  ];
  const [n, setN] = useState(() => Math.max(0, tabs.findIndex(([l]) => l === settingsTab)));
  const Tab = tabs[n][1];
  return (
    <Dialog title="Instellingen" wide>
      <div className="flex h-[70vh]">
        <nav className="w-44 shrink-0 space-y-0.5 border-r border-line p-2" role="tablist">
          {tabs.map(([l], i) => (
            <button key={l} role="tab" aria-selected={i === n} className={`block h-8 w-full rounded-md px-2.5 text-left ${i === n ? "bg-raised font-medium" : "text-dim hover:text-ink"}`} onClick={() => setN(i)}>
              {l}
            </button>
          ))}
        </nav>
        <div className="min-w-0 flex-1 space-y-4 overflow-auto p-5" role="tabpanel">
          <Tab />
        </div>
      </div>
    </Dialog>
  );
}
