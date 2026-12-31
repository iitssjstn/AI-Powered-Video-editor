import { ChevronFirst, ChevronLast, Pause, Play, SkipBack, SkipForward } from "lucide-react";
import { useEffect, useRef } from "react";
import { player } from "../engine/player";
import { durationOf } from "../engine/eval";
import { timecode } from "../lib/format";
import { jumpCut, stepFrame, togglePlay, useStore } from "../store";

function Time() {
  const time = useStore((s) => s.time);
  const tl = useStore((s) => s.live?.timeline ?? s.project!.timeline);
  return (
    <span className="font-mono text-[13px]">
      {timecode(time, tl.settings)} <span className="text-dim">/ {timecode(durationOf(tl), tl.settings)}</span>
    </span>
  );
}

function Meter() {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let raf = 0;
    let shown = 0;
    const loop = () => {
      raf = requestAnimationFrame(loop);
      const v = player.playing ? player.levels.master : 0;
      shown = Math.max(v, shown * 0.92);
      const db = 20 * Math.log10(Math.max(shown, 1e-4));
      if (ref.current) {
        ref.current.style.width = `${Math.max(0, (db + 50) * 2)}%`;
        ref.current.style.background = db > -1 ? "var(--bad)" : "var(--good)";
      }
    };
    loop();
    return () => cancelAnimationFrame(raf);
  }, []);
  return (
    <div className="h-1.5 w-24 overflow-hidden rounded-full bg-raised" title="Geluidsniveau">
      <div ref={ref} className="h-full" />
    </div>
  );
}

export function Preview() {
  const canvas = useRef<HTMLCanvasElement>(null);
  const playing = useStore((s) => s.playing);
  const { width, height } = useStore((s) => (s.live?.timeline ?? s.project!.timeline).settings);
  useEffect(() => {
    player.attach(canvas.current!);
    return () => player.detach();
  }, []);
  return (
    <section className="flex min-h-0 min-w-0 flex-col" aria-label="Voorbeeld">
      <div className="@container-size grid min-h-0 flex-1 place-items-center p-3">
        <canvas
          ref={canvas}
          data-testid="preview"
          className="bg-black"
          style={{ aspectRatio: `${width} / ${height}`, width: `min(100cqw, calc(100cqh * ${width / height}))` }}
        />
      </div>
      <div className="grid h-12 grid-cols-[1fr_auto_1fr] items-center gap-3 px-3">
        <Time />
        <div className="flex items-center gap-1">
          <button className="tool" title="Vorige knip" onClick={() => jumpCut(-1)}>
            <ChevronFirst size={18} />
          </button>
          <button className="tool" title="Eén frame terug" onClick={() => stepFrame(-1)}>
            <SkipBack size={15} />
          </button>
          <button className="inline-flex size-10 items-center justify-center rounded-full bg-ink text-bg" title="Afspelen (spatie)" aria-label={playing ? "Pauzeren" : "Afspelen"} onClick={() => void togglePlay()}>
            {playing ? <Pause size={18} fill="currentColor" /> : <Play size={18} fill="currentColor" className="ml-0.5" />}
          </button>
          <button className="tool" title="Eén frame vooruit" onClick={() => stepFrame(1)}>
            <SkipForward size={15} />
          </button>
          <button className="tool" title="Volgende knip" onClick={() => jumpCut(1)}>
            <ChevronLast size={18} />
          </button>
        </div>
        <div className="flex items-center justify-end gap-3">
          <Meter />
          <select className="rounded-md bg-transparent text-xs text-dim" aria-label="Afspeelsnelheid" defaultValue="1" onChange={(e) => player.setRate(+e.target.value)}>
            {[0.5, 1, 1.5, 2].map((r) => (
              <option key={r} value={r}>
                {r}×
              </option>
            ))}
          </select>
        </div>
      </div>
    </section>
  );
}
