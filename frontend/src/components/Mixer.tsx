import { useEffect, useRef } from "react";
import { player } from "../engine/player";
import { edit, useStore } from "../store";
import { Slider } from "./Inspector";
import { displayOrder } from "./Timeline";

function Level({ id }: { id: string | null }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let raf = 0;
    let shown = 0;
    const loop = () => {
      raf = requestAnimationFrame(loop);
      const v = player.playing ? (id ? (player.levels.tracks.get(id) ?? 0) : player.levels.master) : 0;
      shown = Math.max(v, shown * 0.92);
      const db = 20 * Math.log10(Math.max(shown, 1e-4));
      if (ref.current) ref.current.style.transform = `scaleX(${Math.min(1, Math.max(0, (db + 60) / 60))})`;
    };
    loop();
    return () => cancelAnimationFrame(raf);
  }, [id]);
  return (
    <div className="h-1.5 overflow-hidden rounded-full bg-bg">
      <div ref={ref} className="h-full origin-left bg-linear-to-r from-good from-70% to-bad" />
    </div>
  );
}

export function Mixer() {
  const tl = useStore((s) => s.project!.timeline);
  const tracks = displayOrder(tl.tracks).filter((t) => t.kind !== "subtitle");
  return (
    <div className="divide-y divide-line">
      {tracks.map((t) => {
        const set = (patch: object) => void edit([{ type: "update_track", track_id: t.id, ...patch }]);
        return (
          <div key={t.id} className="space-y-2 p-3">
            <div className="flex items-center gap-1.5">
              <span className="min-w-0 flex-1 truncate font-medium">{t.name}</span>
              {([["muted", "M", "Dempen"], ["solo", "S", "Solo"]] as const).map(([k, l, title]) => (
                <button key={k} title={title} aria-pressed={t[k]} className={`size-6 rounded text-xs font-semibold ${t[k] ? "bg-accent text-on-accent" : "bg-raised text-dim"}`} onClick={() => set({ [k]: !t[k] })}>
                  {l}
                </button>
              ))}
            </div>
            <Level id={t.id} />
            <Slider label="Volume" unit="dB" value={t.volume_db} min={-60} max={12} step={0.5} neutral={0} onSave={(v) => set({ volume_db: v })} />
            <Slider label="Balans" value={t.pan} min={-1} max={1} step={0.02} neutral={0} onSave={(v) => set({ pan: v })} />
          </div>
        );
      })}
      <div className="space-y-2 p-3">
        <span className="font-semibold">Totaal</span>
        <Level id={null} />
        <Slider label="Volume" unit="dB" value={tl.master_volume_db} min={-60} max={12} step={0.5} neutral={0} onSave={(v) => void edit([{ type: "set_settings", master_volume_db: v }])} />
      </div>
    </div>
  );
}
