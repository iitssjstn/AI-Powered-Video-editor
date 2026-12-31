import { ArrowLeft, Check, CloudUpload, History, Redo2, Settings, Share, Undo2 } from "lucide-react";
import { useEffect, useState } from "react";
import { player } from "../engine/player";
import { patch } from "../lib/api";
import { type Action, actionFor } from "../lib/shortcuts";
import { attempt, closeProject, historyStep, jumpCut, isLive, openDialog, removeSelected, split, stepFrame, stopLive, togglePlay, trimTo, useStore } from "../store";
import type { Project } from "../types";
import { AiPanel } from "./AiPanel";
import { Inspector } from "./Inspector";
import { MediaPanel } from "./MediaPanel";
import { Mixer } from "./Mixer";
import { Preview } from "./Preview";
import { Timeline, addMarker } from "./Timeline";

const run: Record<Action, () => void> = {
  play: () => void togglePlay(),
  split,
  delete: () => removeSelected(false),
  ripple_delete: () => removeSelected(true),
  undo: () => void historyStep("undo"),
  redo: () => void historyStep("redo"),
  prev_frame: () => stepFrame(-1),
  next_frame: () => stepFrame(1),
  prev_cut: () => jumpCut(-1),
  next_cut: () => jumpCut(1),
  start: () => player.seek(0),
  end: () => player.seek(player.duration),
  trim_start: () => trimTo("start"),
  trim_end: () => trimTo("end"),
  marker: addMarker,
  snap: () => useStore.setState((s) => ({ snapping: !s.snapping })),
  zoom_in: () => useStore.setState((s) => ({ zoom: Math.min(800, s.zoom * 1.5) })),
  zoom_out: () => useStore.setState((s) => ({ zoom: Math.max(0.5, s.zoom / 1.5) })),
  select_all: () => useStore.setState((s) => ({ selected: s.project!.timeline.tracks.filter((t) => !t.locked).flatMap((t) => t.clips.map((c) => c.id)) })),
  export: () => void openDialog("export"),
};

function useShortcuts() {
  useEffect(() => {
    const down = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement;
      const typing = el.matches("textarea, select, input:not([type=range]):not([type=checkbox])") || el.closest("dialog");
      if (typing) return;
      const a = actionFor(e, useStore.getState().settings?.shortcuts ?? {});
      if (!a || (el.matches("input[type=range]") && a.endsWith("frame"))) return;
      e.preventDefault();
      // Otherwise the space bar would also press the focused button.
      if (el.matches("button")) el.blur();
      // The first key only ends the show, so nothing is changed by surprise.
      if (isLive() && a !== "play") return void stopLive();
      run[a]();
    };
    window.addEventListener("keydown", down);
    return () => window.removeEventListener("keydown", down);
  }, []);
}

function TopBar() {
  const { project, saving } = useStore();
  const p = project!;
  return (
    <header className="flex h-11 items-center gap-1 border-b border-line bg-panel px-2">
      <button className="tool" title="Naar projecten" onClick={closeProject}>
        <ArrowLeft size={17} />
      </button>
      <input
        key={p.name}
        defaultValue={p.name}
        aria-label="Projectnaam"
        className="h-7 w-64 rounded bg-transparent px-1.5 text-sm font-semibold"
        onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
        onBlur={(e) => {
          const name = e.target.value.trim();
          if (name && name !== p.name) void attempt(() => patch<Project>(`/projects/${p.id}`, { name })).then((n) => n && useStore.setState({ project: n }));
        }}
      />
      <span className="flex items-center gap-1 text-xs text-dim" role="status">
        {saving ? <CloudUpload size={14} /> : <Check size={14} />} {saving ? "Opslaan" : "Opgeslagen"}
      </span>
      <div className="flex-1" />
      <button className="tool" title="Ongedaan maken (Ctrl+Z)" disabled={!p.can_undo} onClick={() => void historyStep("undo")}>
        <Undo2 size={17} />
      </button>
      <button className="tool" title="Opnieuw uitvoeren (Ctrl+Shift+Z)" disabled={!p.can_redo} onClick={() => void historyStep("redo")}>
        <Redo2 size={17} />
      </button>
      <button className="tool" title="Versiegeschiedenis" onClick={() => void openDialog("history")}>
        <History size={17} />
      </button>
      <button className="tool" title="Instellingen" onClick={() => void openDialog("settings")}>
        <Settings size={17} />
      </button>
      <button className="btn btn-main ml-1.5" onClick={() => void openDialog("export")}>
        <Share size={14} /> Exporteren
      </button>
    </header>
  );
}

const TABS = { ai: "AI", inspector: "Eigenschappen", mixer: "Mixer" } as const;

export function Editor() {
  useShortcuts();
  const [tab, setTab] = useState<keyof typeof TABS>("ai");
  const selected = useStore((s) => s.selected.length > 0);
  const [height, setHeight] = useState(() => +(localStorage.getItem("timeline-height") ?? 0) || Math.round(innerHeight * 0.36));
  // Selecting a clip means wanting to change it, unless the chat or mixer is in use.
  useEffect(() => {
    if (selected && !document.activeElement?.closest("[data-panel]")) setTab((t) => (t === "mixer" ? t : "inspector"));
  }, [selected]);
  const resize = (e: React.PointerEvent) => {
    const y = e.clientY;
    let h = height;
    const move = (m: PointerEvent) => setHeight((h = Math.min(innerHeight - 320, Math.max(160, height + y - m.clientY))));
    const up = () => {
      localStorage.setItem("timeline-height", String(h));
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };
  return (
    <div className="grid h-full grid-cols-[minmax(0,1fr)] overflow-hidden" style={{ gridTemplateRows: `auto minmax(0,1fr) 5px ${height}px` }}>
      <TopBar />
      <div className="grid min-h-0 grid-cols-[minmax(220px,280px)_minmax(0,1fr)_minmax(300px,360px)]">
        <MediaPanel />
        <Preview />
        <aside className="flex min-h-0 flex-col border-l border-line bg-panel" data-panel>
          <div className="flex h-10 shrink-0 items-center gap-1 border-b border-line px-2" role="tablist">
            {(Object.keys(TABS) as (keyof typeof TABS)[]).map((t) => (
              <button key={t} role="tab" aria-selected={tab === t} className={`h-7 rounded-md px-2.5 font-medium ${tab === t ? "bg-raised" : "text-dim hover:text-ink"}`} onClick={() => setTab(t)}>
                {TABS[t]}
              </button>
            ))}
          </div>
          <div className="min-h-0 flex-1 overflow-auto" role="tabpanel">
            {tab === "ai" ? <AiPanel /> : tab === "mixer" ? <Mixer /> : <Inspector />}
          </div>
        </aside>
      </div>
      <div className="cursor-row-resize bg-line hover:bg-accent" onPointerDown={resize} role="separator" aria-orientation="horizontal" aria-label="Hoogte van de tijdlijn" />
      <Timeline />
    </div>
  );
}
