import { Copy, Plus, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import { del, get, post } from "../lib/api";
import { when } from "../lib/format";
import { attempt, openProject, useStore } from "../store";
import type { Project, ProjectSummary, UserInfo } from "../types";

export function Login({ setup, open, done }: { setup: boolean; open: boolean; done: (u: UserInfo) => void }) {
  const [v, setV] = useState({ email: "", password: "" });
  const [register, setRegister] = useState(false);
  const [error, setError] = useState("");
  const path = setup ? "setup" : register ? "register" : "login";
  return (
    <main className="grid h-full place-items-center p-6">
      <form
        className="w-full max-w-sm space-y-3"
        onSubmit={(e) => {
          e.preventDefault();
          setError("");
          post<UserInfo>(`/auth/${path}`, v).then(done, (x) => setError(x.message));
        }}
      >
        <img src="/icon.svg" alt="" className="size-12" />
        <h1 className="text-xl font-semibold">{setup ? "Cutline instellen" : register ? "Account maken" : "Inloggen bij Cutline"}</h1>
        {setup && <p className="text-dim">Maak het beheerdersaccount aan. Daarmee voeg je later andere gebruikers toe.</p>}
        <input className="field h-10" type="email" required autoFocus placeholder="E-mailadres" aria-label="E-mailadres" autoComplete="username" value={v.email} onChange={(e) => setV({ ...v, email: e.target.value })} />
        <input className="field h-10" type="password" required placeholder="Wachtwoord" aria-label="Wachtwoord" autoComplete={path === "login" ? "current-password" : "new-password"} minLength={path === "login" ? 1 : 10} value={v.password} onChange={(e) => setV({ ...v, password: e.target.value })} />
        {path !== "login" && <p className="text-xs text-dim">Minimaal 10 tekens.</p>}
        {error && <p role="alert" className="text-bad">{error}</p>}
        <button className="btn btn-main h-10 w-full">{setup ? "Beginnen" : register ? "Account maken" : "Inloggen"}</button>
        {open && !setup && (
          <button type="button" className="text-dim underline" onClick={() => setRegister(!register)}>
            {register ? "Ik heb al een account" : "Account maken"}
          </button>
        )}
      </form>
    </main>
  );
}

const SHAPES: [string, number, number][] = [
  ["Horizontaal", 1920, 1080],
  ["Verticaal", 1080, 1920],
  ["Vierkant", 1080, 1080],
];

export function Projects() {
  const [list, setList] = useState<ProjectSummary[] | null>(null);
  const [name, setName] = useState("");
  const [shape, setShape] = useState(0);
  const load = () => void attempt(async () => setList(await get<ProjectSummary[]>("/projects")));
  useEffect(load, []);
  return (
    <main className="mx-auto h-full max-w-3xl overflow-auto px-6 py-10">
      <div className="mb-8 flex items-center gap-3">
        <img src="/icon.svg" alt="" className="size-10" />
        <h1 className="flex-1 text-xl font-semibold">Projecten</h1>
        <button className="btn" onClick={() => useStore.setState({ dialog: "settings" })}>
          Instellingen
        </button>
      </div>
      <form
        className="mb-8 flex flex-wrap items-center gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          const [, width, height] = SHAPES[shape];
          void attempt(() => post<Project>("/projects", { name: name.trim() || "Nieuw project", width, height })).then((p) => p && openProject(p.id));
        }}
      >
        <input className="field h-10 min-w-52 flex-1" placeholder="Naam van het nieuwe project" aria-label="Projectnaam" value={name} onChange={(e) => setName(e.target.value)} />
        <div className="flex gap-1" role="radiogroup" aria-label="Formaat">
          {SHAPES.map(([l, w, h], i) => (
            <button key={l} type="button" role="radio" aria-checked={i === shape} title={l} className={`grid size-10 place-items-center rounded-md border ${i === shape ? "border-accent" : "border-line"}`} onClick={() => setShape(i)}>
              <span className="border-2 border-current" style={{ width: (w / 1920) * 24, height: (h / 1920) * 24 }} />
            </button>
          ))}
        </div>
        <button className="btn btn-main h-10">
          <Plus size={16} /> Project maken
        </button>
      </form>
      {list && !list.length && <p className="text-dim">Nog geen projecten. Maak er hierboven een aan en importeer je video’s.</p>}
      <ul className="divide-y divide-line border-y border-line empty:hidden">
        {list?.map((p) => (
          <li key={p.id} className="group flex items-center gap-1">
            <button className="flex min-w-0 flex-1 items-baseline gap-3 py-3 text-left" onClick={() => void openProject(p.id)}>
              <span className="truncate text-sm font-medium group-hover:text-accent">{p.name}</span>
              <span className="text-xs text-dim">{when(p.updated_at)}</span>
            </button>
            <button className="tool" title="Kopiëren" onClick={() => void attempt(() => post(`/projects/${p.id}/duplicate`)).then(load)}>
              <Copy size={15} />
            </button>
            <button className="tool" title="Verwijderen" onClick={() => confirm(`Project “${p.name}” verwijderen? Je mediabestanden blijven bewaard.`) && void attempt(() => del(`/projects/${p.id}`)).then(load)}>
              <Trash2 size={15} />
            </button>
          </li>
        ))}
      </ul>
    </main>
  );
}
