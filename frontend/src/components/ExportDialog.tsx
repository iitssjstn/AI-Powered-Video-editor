import { Download, RotateCw, Square, Trash2 } from "lucide-react";
import { useState } from "react";
import { del, post } from "../lib/api";
import { bytes, clock, when } from "../lib/format";
import { attempt, toast, useStore } from "../store";
import { Dialog } from "./Dialog";
import { Row } from "./Inspector";

const CODECS: Record<string, string> = { h264: "H.264", h265: "H.265 (HEVC)", av1: "AV1", vp9: "VP9" };
const VIDEO: Record<string, string[]> = { mp4: ["h264", "h265", "av1", "vp9"], mov: ["h264", "h265", "av1"], mkv: ["h264", "h265", "av1", "vp9"], webm: ["vp9", "av1"] };
const AUDIO = ["mp3", "wav", "flac", "m4a", "ogg"];
const PRESETS: [string, object][] = [
  ["YouTube", { container: "mp4", video_codec: "h264", quality: "high", loudness_lufs: -14 }],
  ["Shorts, Reels, TikTok", { container: "mp4", video_codec: "h264", quality: "high", resolution: 1080, loudness_lufs: -14 }],
  ["Klein bestand", { container: "mp4", video_codec: "h265", quality: "good", resolution: 1080 }],
  ["Snelle proef", { container: "mp4", video_codec: "h264", quality: "draft", resolution: 480 }],
];

export function ExportDialog() {
  const { project, tasks, system } = useStore();
  const s = project!.timeline.settings;
  const [v, setV] = useState({
    container: "mp4", video_codec: "h264", resolution: null as number | null, fps: "", quality: "high", video_bitrate_kbps: null as number | null,
    audio_bitrate_kbps: 192, hardware: true, subtitles: "burn", loudness_lufs: null as number | null,
  });
  const set = (p: object) => setV({ ...v, ...p });
  const encoders = (codec: string) => system?.capabilities.encoders.filter((e) => e.available && e.codec === codec) ?? [];
  const audio = AUDIO.includes(v.container);
  const codecs = (VIDEO[v.container] ?? []).filter((c) => encoders(c).length);
  const hw = encoders(v.video_codec).find((e) => e.hardware !== "cpu");
  const list = tasks.filter((t) => t.kind === "render" && t.project_id === project!.id);
  const start = () => {
    const { fps, ...rest } = v;
    const [n, d] = fps.split("/").map(Number);
    void attempt(() => post(`/projects/${project!.id}/render`, { settings: { ...rest, fps_num: n || null, fps_den: n ? d || 1 : null } }));
  };
  const save = (id: string) => {
    if (!system?.desktop) return void window.open(`/api/v1/tasks/${id}/download`, "_self");
    void attempt(async () => (await post<{ saved: boolean }>(`/tasks/${id}/save`)).saved && toast("Export opgeslagen"));
  };
  return (
    <Dialog title="Exporteren">
      <div className="space-y-3 p-4">
        <div className="flex flex-wrap gap-1.5">
          {PRESETS.map(([l, p]) => (
            <button key={l} className="rounded-md bg-raised px-2.5 py-1.5 text-xs hover:brightness-110" onClick={() => set({ resolution: null, video_bitrate_kbps: null, loudness_lufs: null, ...p })}>
              {l}
            </button>
          ))}
        </div>
        <Row label="Bestand">
          <select className="field" value={v.container} onChange={(e) => set({ container: e.target.value, video_codec: VIDEO[e.target.value]?.includes(v.video_codec) ? v.video_codec : (VIDEO[e.target.value]?.[0] ?? v.video_codec) })}>
            <optgroup label="Video">
              {Object.keys(VIDEO).map((c) => (
                <option key={c} value={c}>
                  {c.toUpperCase()}
                </option>
              ))}
            </optgroup>
            <optgroup label="Alleen geluid">
              {AUDIO.map((c) => (
                <option key={c} value={c}>
                  {c.toUpperCase()}
                </option>
              ))}
            </optgroup>
          </select>
        </Row>
        {!audio && (
          <>
            <Row label="Videocodec">
              <select className="field" value={v.video_codec} onChange={(e) => set({ video_codec: e.target.value })}>
                {codecs.map((c) => (
                  <option key={c} value={c}>
                    {CODECS[c]}
                  </option>
                ))}
              </select>
            </Row>
            <Row label="Resolutie">
              <select className="field" value={v.resolution ?? ""} onChange={(e) => set({ resolution: +e.target.value || null })}>
                <option value="">Zoals project ({s.width}×{s.height})</option>
                {[480, 720, 1080, 1440, 2160].map((r) => (
                  <option key={r} value={r}>
                    {r === 2160 ? "4K" : `${r}p`} ({Math.round((s.width * r) / Math.min(s.width, s.height) / 2) * 2}×{Math.round((s.height * r) / Math.min(s.width, s.height) / 2) * 2})
                  </option>
                ))}
              </select>
            </Row>
            <Row label="Beelden/s">
              <select className="field" value={v.fps} onChange={(e) => set({ fps: e.target.value })}>
                <option value="">Zoals project ({+(s.fps_num / s.fps_den).toFixed(3)})</option>
                {["24/1", "25/1", "30/1", "50/1", "60/1"].map((r) => (
                  <option key={r} value={r}>
                    {r.split("/")[0]}
                  </option>
                ))}
              </select>
            </Row>
            <Row label="Kwaliteit">
              <select className="field" value={v.video_bitrate_kbps ? "bitrate" : v.quality} onChange={(e) => set(e.target.value === "bitrate" ? { video_bitrate_kbps: 12000 } : { quality: e.target.value, video_bitrate_kbps: null })}>
                <option value="draft">Proef (snel)</option>
                <option value="good">Goed</option>
                <option value="high">Hoog</option>
                <option value="best">Beste (groot bestand)</option>
                <option value="bitrate">Vaste bitrate</option>
              </select>
            </Row>
            {v.video_bitrate_kbps && (
              <Row label="Kbit/s">
                <input type="number" className="field" min={100} max={400000} value={v.video_bitrate_kbps} onChange={(e) => set({ video_bitrate_kbps: +e.target.value })} />
              </Row>
            )}
            <Row label="Ondertitels">
              <select className="field" value={v.subtitles} onChange={(e) => set({ subtitles: e.target.value })}>
                <option value="burn">In beeld</option>
                <option value="embed">Als aan/uit te zetten spoor</option>
                <option value="none">Weglaten</option>
              </select>
            </Row>
          </>
        )}
        <Row label="Volume">
          <select className="field" value={v.loudness_lufs ?? ""} onChange={(e) => set({ loudness_lufs: +e.target.value || null })}>
            <option value="">Ongewijzigd</option>
            <option value={-14}>−14 LUFS (YouTube, sociale media)</option>
            <option value={-16}>−16 LUFS (podcast)</option>
            <option value={-23}>−23 LUFS (televisie)</option>
          </select>
        </Row>
        {!audio && hw && (
          <label className="flex items-center gap-2 text-xs">
            <input type="checkbox" checked={v.hardware} onChange={(e) => set({ hardware: e.target.checked })} /> Versnellen met {hw.hardware} ({hw.name})
          </label>
        )}
        <div className="flex items-center gap-2 pt-1">
          <button className="btn btn-main" disabled={!project!.duration} onClick={start}>
            Exporteren ({clock(project!.duration)})
          </button>
          <span className="flex-1" />
          {["srt", "vtt"].map((f) => (
            <a key={f} className="btn" href={`/api/v1/projects/${project!.id}/subtitles/${f}`} download>
              {f.toUpperCase()}
            </a>
          ))}
        </div>
      </div>
      {list.length > 0 && (
        <ul className="divide-y divide-line border-t border-line">
          {list.map((t) => (
            <li key={t.id} className="flex items-center gap-3 px-4 py-2.5" data-testid="export">
              <div className="min-w-0 flex-1">
                <div className="truncate">
                  {String(t.params.settings.container).toUpperCase()} · {when(t.created_at)}
                </div>
                <div className={`text-xs ${t.error ? "text-bad" : "text-dim"}`}>
                  {t.status === "completed"
                    ? [t.result!.report.width ? `${t.result!.report.width}×${t.result!.report.height}` : null, bytes(t.result!.report.bytes), t.result!.report.encoder].filter(Boolean).join(" · ")
                    : t.status === "running"
                      ? `${t.message} ${Math.round(t.progress * 100)}%`
                      : t.status === "queued"
                        ? "In de wachtrij"
                        : (t.error ?? "Gestopt")}
                </div>
                {t.status === "running" && (
                  <div className="mt-1 h-1 overflow-hidden rounded-full bg-bg">
                    <div className="h-full bg-accent transition-[width]" style={{ width: `${t.progress * 100}%` }} />
                  </div>
                )}
              </div>
              {t.status === "completed" && (
                <button className="btn" onClick={() => save(t.id)}>
                  <Download size={14} /> Opslaan
                </button>
              )}
              {["queued", "running"].includes(t.status) && (
                <button className="btn" onClick={() => void attempt(() => post(`/tasks/${t.id}/cancel`))}>
                  <Square size={11} fill="currentColor" /> Stop
                </button>
              )}
              {["cancelled", "failed"].includes(t.status) && (
                <button className="btn" onClick={() => void attempt(() => post(`/tasks/${t.id}/resume`))}>
                  <RotateCw size={14} /> Hervatten
                </button>
              )}
              {!["queued", "running"].includes(t.status) && (
                <button className="tool" title="Export verwijderen" onClick={() => void attempt(() => del(`/tasks/${t.id}`))}>
                  <Trash2 size={15} />
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
    </Dialog>
  );
}
