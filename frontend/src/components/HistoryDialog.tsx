import { useEffect, useState } from "react";
import { get, post } from "../lib/api";
import { when } from "../lib/format";
import { attempt, restore, useStore } from "../store";
import type { Revision } from "../types";
import { Dialog } from "./Dialog";

const WHO = { user: "Jij", ai: "AI", api: "API" };

export function HistoryDialog() {
  const project = useStore((s) => s.project)!;
  const [list, setList] = useState<Revision[]>([]);
  const [name, setName] = useState("");
  const load = () => void attempt(async () => setList(await get<Revision[]>(`/projects/${project.id}/revisions`)));
  useEffect(load, [project.id, project.revision]);
  return (
    <Dialog title="Versiegeschiedenis">
      <form
        className="flex gap-2 border-b border-line p-4"
        onSubmit={(e) => {
          e.preventDefault();
          void attempt(() => post(`/projects/${project.id}/revisions`, { label: name })).then(() => {
            setName("");
            load();
          });
        }}
      >
        <input className="field" placeholder="Naam voor de huidige versie" value={name} onChange={(e) => setName(e.target.value)} />
        <button className="btn" disabled={!name.trim()}>
          Bewaren
        </button>
      </form>
      <ul className="divide-y divide-line">
        {list.map((r) => (
          <li key={r.id} className="flex items-center gap-3 px-4 py-2">
            <div className="min-w-0 flex-1">
              <div className={`truncate ${r.named ? "font-semibold" : ""}`}>{r.label}</div>
              <div className="text-xs text-dim">
                {when(r.created_at)} · {WHO[r.actor]}
              </div>
            </div>
            {r.id === project.revision ? (
              <span className="text-xs text-accent">Huidig</span>
            ) : (
              <button className="btn h-7" onClick={() => void restore(r.id)}>
                Herstellen
              </button>
            )}
          </li>
        ))}
      </ul>
    </Dialog>
  );
}
