import { ChevronDown, ChevronRight, Diamond, RotateCcw } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { prop } from "../engine/eval";
import { edit, selection, useStore } from "../store";
import type { Clip, Easing, Keyframe, Track, TransitionKind } from "../types";

function Section({ title, children, open = false }: { title: string; children: ReactNode; open?: boolean }) {
  const [shown, setShown] = useState(open);
  return (
    <div className="border-b border-line">
      <button className="flex h-9 w-full items-center gap-1.5 px-3 font-semibold" aria-expanded={shown} onClick={() => setShown(!shown)}>
        {shown ? <ChevronDown size={14} /> : <ChevronRight size={14} />} {title}
      </button>
      {shown && <div className="space-y-2.5 px-3 pb-3">{children}</div>}
    </div>
  );
}

/** Slider with number field. Saves on release, so one drag is one step in the history. */
export function Slider(p: { label: string; value: number; min: number; max: number; step: number; unit?: string; neutral?: number; onSave: (v: number) => void; extra?: ReactNode }) {
  const [v, setV] = useState(p.value);
  useEffect(() => setV(p.value), [p.value]);
  const save = (x: number) => {
    const c = Math.min(p.max, Math.max(p.min, x));
    setV(c);
    if (Math.abs(c - p.value) > 1e-9) p.onSave(c);
  };
  return (
    <div className="grid grid-cols-[84px_1fr_58px_auto] items-center gap-2">
      <span className="truncate text-xs text-dim" title={p.label} onDoubleClick={() => p.neutral !== undefined && save(p.neutral)}>
        {p.label}
      </span>
      <input
        type="range"
        aria-label={p.label}
        min={p.min}
        max={p.max}
        step={p.step}
        value={v}
        className="w-full"
        onChange={(e) => setV(+e.target.value)}
        onPointerUp={(e) => save(+e.currentTarget.value)}
        onKeyUp={(e) => save(+e.currentTarget.value)}
        onDoubleClick={() => p.neutral !== undefined && save(p.neutral)}
      />
      <input
        type="number"
        aria-label={`${p.label} (getal)`}
        className="field h-6 px-1 text-right font-mono text-[11px]"
        min={p.min}
        max={p.max}
        step={p.step}
        value={+v.toFixed(3)}
        onChange={(e) => setV(+e.target.value)}
        onBlur={(e) => save(+e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
      />
      <span className="flex w-5 justify-center">{p.extra ?? <span className="text-[10px] text-dim">{p.unit}</span>}</span>
    </div>
  );
}

export function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="grid cursor-default grid-cols-[84px_1fr] items-center gap-2">
      <span className="text-xs text-dim">{label}</span>
      {children}
    </label>
  );
}

function ColorField({ label, value, optional, onSave }: { label: string; value: string; optional?: boolean; onSave: (v: string) => void }) {
  const [v, setV] = useState(value);
  useEffect(() => setV(value), [value]);
  return (
    <Row label={label}>
      <span className="flex items-center gap-2">
        {optional && <input type="checkbox" aria-label={`${label} gebruiken`} checked={!!value} onChange={(e) => onSave(e.target.checked ? "#ffd23f" : "")} />}
        {(value || !optional) && <input type="color" aria-label={label} className="h-7 w-12 rounded bg-transparent" value={v.slice(0, 7)} onChange={(e) => setV(e.target.value)} onBlur={() => v !== value && onSave(v)} />}
      </span>
    </Row>
  );
}

const patchAll = (clips: Clip[], patch: object) => edit([{ type: "update_clips", clip_ids: clips.map((c) => c.id), patch }]);

const FX: [string, string][] = [
  ["glitch", "Glitch"], ["shake", "Schudden"], ["rgb_split", "RGB-split"], ["flash", "Wit"], ["pixelate", "Pixels"], ["grain", "Korrel"], ["sharpen", "Scherper"],
  ["scanlines", "Beeldlijnen"], ["sepia", "Sepia"], ["posterize", "Poster"], ["invert", "Omkeren"], ["mirror", "Spiegel"], ["vignette", "Vignet"],
];
const GROUP: Record<string, string> = {
  ...{ x: "transform", y: "transform", scale: "transform", rotation: "transform", opacity: "transform", blur: "effects", volume_db: "audio", pan: "audio" },
  ...Object.fromEntries(FX.map(([k]) => [k, "effects"])),
};

/** A property that can be animated. With keyframes, a change sets one at the playhead. */
function Animated({ clips, name, label, min, max, step, neutral }: { clips: Clip[]; name: string; label: string; min: number; max: number; step: number; neutral: number }) {
  const time = useStore((s) => s.time);
  const clip = clips[0];
  const local = Math.min(clip.duration, Math.max(0, time - clip.start));
  const keys = clip.keyframes?.[name] ?? [];
  const here = keys.find((k) => Math.abs(k.time - local) < 0.02);
  const saveKeys = (list: Keyframe[]) => void edit([{ type: "set_keyframes", clip_id: clip.id, property: name, keyframes: list }]);
  const put = (value: number) => saveKeys([...keys.filter((k) => k !== here), { time: local, value, easing: here?.easing ?? "ease_in_out" }]);
  return (
    <>
      <Slider
        label={label}
        value={prop(clip, name, local)}
        min={min}
        max={max}
        step={step}
        neutral={neutral}
        onSave={(v) => (keys.length ? put(v) : void patchAll(clips, { [GROUP[name] ?? "color"]: { [name]: v } }))}
        extra={
          <button
            title={here ? "Keyframe verwijderen" : "Keyframe plaatsen"}
            aria-label={`Keyframe ${label}`}
            aria-pressed={!!here}
            className={here ? "text-accent" : keys.length ? "text-ink" : "text-dim"}
            onClick={() => (here ? saveKeys(keys.filter((k) => k !== here)) : put(prop(clip, name, local)))}
          >
            <Diamond size={12} fill={here ? "currentColor" : "none"} />
          </button>
        }
      />
      {here && (
        <Row label="Verloop">
          <select className="field h-7" value={here.easing} onChange={(e) => saveKeys(keys.map((k) => (k === here ? { ...k, easing: e.target.value as Easing } : k)))}>
            <option value="linear">Gelijkmatig</option>
            <option value="ease_in_out">Vloeiend</option>
            <option value="ease_in">Rustig beginnen</option>
            <option value="ease_out">Rustig eindigen</option>
            <option value="hold">Vasthouden</option>
          </select>
        </Row>
      )}
    </>
  );
}

const LOOKS: [string, object][] = [
  ["Neutraal", {}],
  ["Film", { contrast: 0.12, saturation: -0.1, shadows: 0.15, highlights: -0.15, temperature: 0.08 }],
  ["Warm", { temperature: 0.35, saturation: 0.08 }],
  ["Koel", { temperature: -0.35, contrast: 0.06 }],
  ["Levendig", { saturation: 0.35, contrast: 0.12 }],
  ["Vervaagd", { contrast: -0.2, shadows: 0.35, saturation: -0.2 }],
  ["Zwart-wit", { saturation: -1, contrast: 0.15 }],
];
const NEUTRAL = { exposure: 0, brightness: 0, contrast: 0, saturation: 0, temperature: 0, tint: 0, shadows: 0, highlights: 0 };

export const TRANSITIONS: Record<TransitionKind, string> = {
  crossfade: "Overvloeien",
  dip: "Via achtergrond",
  wipe_left: "Veeg naar links",
  wipe_right: "Veeg naar rechts",
  slide_left: "Schuif naar links",
  slide_right: "Schuif naar rechts",
  slide_up: "Schuif omhoog",
  slide_down: "Schuif omlaag",
  zoom: "Zoom",
  flash: "Flits",
  blur: "Vervagen",
  spin: "Draaien",
  glitch: "Glitch",
  whip: "Zwiep",
};

function ClipInspector({ clips, track }: { clips: Clip[]; track: Track }) {
  const media = useStore((s) => s.media);
  const clip = clips[0];
  const c = clip.content;
  const info = c.type === "media" ? media.find((m) => m.id === c.media_id)?.probe.info : undefined;
  const visual = track.kind !== "audio";
  const sound = !!info?.has_audio;
  // The sound of a picture usually is a linked clip on an audio track; change it there.
  const all = useStore((s) => s.project!.timeline.tracks);
  const voices = clips.map((x) => all.filter((t) => t.kind === "audio").flatMap((t) => t.clips).find((y) => x.link && y.link === x.link) ?? x);
  const voice = voices[0];
  const setSound = (audio: object) => void patchAll(voices, { audio });
  const tf = clip.transform;
  const set = (patch: object) => void patchAll(clips, patch);
  const text = clips.every((x) => x.content.type === "text") && c.type === "text" ? c : null;
  return (
    <>
      {clips.length > 1 && <p className="border-b border-line px-3 py-2 text-xs text-dim">{clips.length} clips geselecteerd. Wijzigingen gelden voor allemaal.</p>}
      {text && (
        <Section title="Tekst" open>
          {clips.length === 1 && (
            <textarea
              key={clip.id + text.text}
              aria-label="Tekst"
              className="field"
              rows={3}
              defaultValue={text.text}
              onBlur={(e) => e.target.value !== text.text && e.target.value.trim() && set({ text: e.target.value })}
            />
          )}
          <Row label="Lettertype">
            <select className="field" value={text.style.font} onChange={(e) => set({ style: { font: e.target.value } })}>
              {["Inter", "Montserrat", "Anton", "Bebas Neue"].map((f) => (
                <option key={f}>{f}</option>
              ))}
            </select>
          </Row>
          <Row label="Dikte">
            <select className="field" value={text.style.weight} onChange={(e) => set({ style: { weight: +e.target.value } })}>
              <option value={400}>Normaal</option>
              <option value={700}>Vet</option>
              <option value={900}>Extra vet</option>
            </select>
          </Row>
          <Slider label="Grootte" value={text.style.size} min={12} max={400} step={1} onSave={(v) => set({ style: { size: v } })} />
          <Slider label="Breedte" value={text.style.max_width} min={0.1} max={1} step={0.01} onSave={(v) => set({ style: { max_width: v } })} />
          <Row label="Uitlijning">
            <select className="field" value={text.style.align} onChange={(e) => set({ style: { align: e.target.value } })}>
              <option value="left">Links</option>
              <option value="center">Midden</option>
              <option value="right">Rechts</option>
            </select>
          </Row>
          <ColorField label="Kleur" value={text.style.color} onSave={(v) => set({ style: { color: v } })} />
          <ColorField label="Rand" value={text.style.outline_color} onSave={(v) => set({ style: { outline_color: v } })} />
          <Slider label="Randdikte" value={text.style.outline_width} min={0} max={30} step={0.5} onSave={(v) => set({ style: { outline_width: v } })} />
          <ColorField label="Vlak" optional value={text.style.box_color} onSave={(v) => set({ style: { box_color: v } })} />
          {!!text.words?.length && <ColorField label="Actief woord" optional value={text.style.highlight_color} onSave={(v) => set({ style: { highlight_color: v } })} />}
          <Row label="Animatie">
            <select className="field" value={text.style.animation} onChange={(e) => set({ style: { animation: e.target.value } })}>
              <option value="none">Geen</option>
              <option value="fade">Infaden</option>
              <option value="pop">Pop</option>
              <option value="bounce">Stuiteren</option>
              <option value="zoom">Van groot naar klein</option>
              <option value="slide_up">Omhoog schuiven</option>
              <option value="slide_left">Van rechts schuiven</option>
            </select>
          </Row>
          <div className="flex gap-4 text-xs">
            {([["uppercase", "Hoofdletters"], ["italic", "Cursief"], ["shadow", "Schaduw"]] as const).map(([k, l]) => (
              <label key={k} className="flex items-center gap-1.5">
                <input type="checkbox" checked={text.style[k]} onChange={(e) => set({ style: { [k]: e.target.checked } })} /> {l}
              </label>
            ))}
          </div>
        </Section>
      )}
      {c.type === "solid" && (
        <Section title="Kleurvlak" open>
          <ColorField label="Kleur" value={c.color} onSave={(v) => set({ solid_color: v })} />
        </Section>
      )}
      {visual && (
        <Section title="Positie en formaat" open>
          <Animated clips={clips} name="scale" label="Schaal" min={0} max={4} step={0.01} neutral={1} />
          <Animated clips={clips} name="x" label="Horizontaal" min={-1.5} max={1.5} step={0.005} neutral={0} />
          <Animated clips={clips} name="y" label="Verticaal" min={-1.5} max={1.5} step={0.005} neutral={0} />
          <Animated clips={clips} name="rotation" label="Draaiing" min={-180} max={180} step={1} neutral={0} />
          <Animated clips={clips} name="opacity" label="Dekking" min={0} max={1} step={0.01} neutral={1} />
          {c.type === "media" && (
            <>
              <Row label="Passing">
                <select className="field" value={tf.fit} onChange={(e) => set({ transform: { fit: e.target.value } })}>
                  <option value="contain">Heel beeld tonen</option>
                  <option value="cover">Canvas vullen</option>
                </select>
              </Row>
              <div className="flex gap-4 text-xs">
                <label className="flex items-center gap-1.5">
                  <input type="checkbox" checked={tf.flip_h} onChange={(e) => set({ transform: { flip_h: e.target.checked } })} /> Spiegelen
                </label>
                <label className="flex items-center gap-1.5">
                  <input type="checkbox" checked={tf.flip_v} onChange={(e) => set({ transform: { flip_v: e.target.checked } })} /> Ondersteboven
                </label>
              </div>
            </>
          )}
        </Section>
      )}
      {visual && c.type === "media" && (
        <Section title="Bijsnijden">
          {([["crop_left", "Links"], ["crop_right", "Rechts"], ["crop_top", "Boven"], ["crop_bottom", "Onder"]] as const).map(([k, l]) => (
            <Slider key={k} label={l} value={tf[k]} min={0} max={0.45} step={0.005} neutral={0} onSave={(v) => set({ transform: { [k]: v } })} />
          ))}
        </Section>
      )}
      {visual && !text && (
        <Section title="Kleur">
          <div className="flex flex-wrap gap-1.5">
            {LOOKS.map(([l, v]) => (
              <button key={l} className="rounded-md bg-raised px-2 py-1 text-xs hover:brightness-110" onClick={() => set({ color: { ...NEUTRAL, ...v } })}>
                {l}
              </button>
            ))}
          </div>
          {(
            [["exposure", "Belichting"], ["brightness", "Helderheid"], ["contrast", "Contrast"], ["saturation", "Verzadiging"], ["temperature", "Temperatuur"]] as const
          ).map(([k, l]) => (
            <Animated key={k} clips={clips} name={k} label={l} min={-1} max={1} step={0.01} neutral={0} />
          ))}
          {([["tint", "Tint"], ["shadows", "Schaduwen"], ["highlights", "Hooglichten"]] as const).map(([k, l]) => (
            <Slider key={k} label={l} value={clip.color[k]} min={-1} max={1} step={0.01} neutral={0} onSave={(v) => set({ color: { [k]: v } })} />
          ))}
        </Section>
      )}
      {visual && (
        <Section title="Effecten">
          {!text && c.type === "media" && (
            <label className="flex items-center gap-1.5 text-xs">
              <input type="checkbox" checked={clip.effects.blur_background} onChange={(e) => set({ effects: { blur_background: e.target.checked } })} /> Lege randen vullen met wazig beeld
            </label>
          )}
          <Animated clips={clips} name="blur" label="Vervaging" min={0} max={60} step={0.5} neutral={0} />
          {FX.map(([k, l]) => (
            <Animated key={k} clips={clips} name={k} label={l} min={0} max={1} step={0.01} neutral={0} />
          ))}
          {!text && (
            <>
              <label className="flex items-center gap-1.5 text-xs">
                <input
                  type="checkbox"
                  checked={!!clip.effects.chroma_key}
                  onChange={(e) => set({ effects: { chroma_key: e.target.checked ? { color: "#00b140", tolerance: 0.35, softness: 0.2 } : null } })}
                />
                Kleur doorzichtig maken (greenscreen)
              </label>
              {clip.effects.chroma_key && (
                <>
                  <ColorField label="Kleur" value={clip.effects.chroma_key.color} onSave={(color) => set({ effects: { chroma_key: { color } } })} />
                  <Slider label="Bereik" value={clip.effects.chroma_key.tolerance} min={0} max={1} step={0.01} onSave={(tolerance) => set({ effects: { chroma_key: { tolerance } } })} />
                  <Slider label="Zachtheid" value={clip.effects.chroma_key.softness} min={0} max={1} step={0.01} onSave={(softness) => set({ effects: { chroma_key: { softness } } })} />
                </>
              )}
            </>
          )}
          <button className="btn w-full" onClick={() => void edit([{ type: "apply_effect", effect: "none", clip_ids: clips.map((x) => x.id) }])}>
            <RotateCcw size={14} /> Alle effecten weghalen
          </button>
        </Section>
      )}
      {visual && (
        <Section title="Fades en overgang">
          <Slider label="Infaden" unit="s" value={clip.effects.fade_in} min={0} max={Math.min(5, clip.duration)} step={0.05} neutral={0} onSave={(v) => set({ effects: { fade_in: v } })} />
          <Slider label="Uitfaden" unit="s" value={clip.effects.fade_out} min={0} max={Math.min(5, clip.duration)} step={0.05} neutral={0} onSave={(v) => set({ effects: { fade_out: v } })} />
          <Row label="Overgang in">
            <select
              className="field"
              value={clip.transition_in?.kind ?? ""}
              onChange={(e) =>
                void edit(
                  clips.map((x) => ({
                    type: "set_transition",
                    clip_id: x.id,
                    transition: e.target.value ? { kind: e.target.value, duration: Math.min(clip.transition_in?.duration ?? 0.5, x.duration) } : null,
                  })),
                )
              }
            >
              <option value="">Geen</option>
              {Object.entries(TRANSITIONS).map(([k, l]) => (
                <option key={k} value={k}>
                  {l}
                </option>
              ))}
            </select>
          </Row>
          {clip.transition_in && (
            <Slider
              label="Duur"
              unit="s"
              value={clip.transition_in.duration}
              min={0.1}
              max={Math.min(3, clip.duration)}
              step={0.05}
              onSave={(v) => void edit(clips.filter((x) => x.transition_in).map((x) => ({ type: "set_transition", clip_id: x.id, transition: { ...x.transition_in, duration: Math.min(v, x.duration) } })))}
            />
          )}
        </Section>
      )}
      {c.type === "media" && info?.kind !== "image" && (
        <Section title="Snelheid">
          <Slider label="Snelheid" unit="×" value={c.speed} min={0.25} max={4} step={0.05} neutral={1} onSave={(v) => void edit(clips.map((x) => ({ type: "set_speed", clip_id: x.id, speed: v, ripple: true })))} />
          <p className="text-xs text-dim">De clip wordt korter of langer; latere clips op deze track schuiven mee.</p>
        </Section>
      )}
      {sound && (
        <Section title="Geluid" open={track.kind === "audio"}>
          <label className="flex items-center gap-1.5 text-xs">
            <input type="checkbox" checked={voice.audio.muted} onChange={(e) => setSound({ muted: e.target.checked })} /> Dempen
          </label>
          <Animated clips={voices} name="volume_db" label="Volume (dB)" min={-60} max={24} step={0.5} neutral={0} />
          <Animated clips={voices} name="pan" label="Balans" min={-1} max={1} step={0.02} neutral={0} />
          <Slider label="Infaden" unit="s" value={voice.audio.fade_in} min={0} max={Math.min(10, voice.duration)} step={0.05} neutral={0} onSave={(v) => setSound({ fade_in: v })} />
          <Slider label="Uitfaden" unit="s" value={voice.audio.fade_out} min={0} max={Math.min(10, voice.duration)} step={0.05} neutral={0} onSave={(v) => setSound({ fade_out: v })} />
          <Slider label="Ruis weg" value={voice.audio.processing.denoise} min={0} max={1} step={0.05} neutral={0} onSave={(v) => setSound({ processing: { denoise: v } })} />
          <div className="flex gap-4 text-xs">
            <label className="flex items-center gap-1.5">
              <input type="checkbox" checked={voice.audio.processing.voice_enhance} onChange={(e) => setSound({ processing: { voice_enhance: e.target.checked } })} /> Stem verbeteren
            </label>
            <label className="flex items-center gap-1.5">
              <input type="checkbox" checked={voice.audio.processing.normalize} onChange={(e) => setSound({ processing: { normalize: e.target.checked } })} /> Gelijk volume
            </label>
          </div>
        </Section>
      )}
      {Object.keys(clip.keyframes ?? {}).length > 0 && (
        <button className="btn m-3" onClick={() => void edit(Object.keys(clip.keyframes!).map((property) => ({ type: "set_keyframes", clip_id: clip.id, property, keyframes: [] })))}>
          <RotateCcw size={14} /> Alle animatie verwijderen
        </button>
      )}
    </>
  );
}

const FORMATS: [string, number, number][] = [
  ["Horizontaal 16:9", 1920, 1080],
  ["Verticaal 9:16", 1080, 1920],
  ["Vierkant 1:1", 1080, 1080],
  ["Staand 4:5", 1080, 1350],
  ["Horizontaal 1440p", 2560, 1440],
  ["Horizontaal 4K", 3840, 2160],
];
const RATES: [string, number, number][] = [
  ["23,976", 24000, 1001], ["24", 24, 1], ["25", 25, 1], ["29,97", 30000, 1001], ["30", 30, 1], ["50", 50, 1], ["59,94", 60000, 1001], ["60", 60, 1],
];

function ProjectInspector() {
  const s = useStore((x) => x.project!.timeline.settings);
  const format = `${s.width}x${s.height}`;
  const rate = `${s.fps_num}/${s.fps_den}`;
  return (
    <Section title="Projectinstellingen" open>
      <Row label="Formaat">
        <select
          className="field"
          value={format}
          onChange={(e) => {
            const [width, height] = e.target.value.split("x").map(Number);
            void edit([{ type: "set_settings", width, height }]);
          }}
        >
          {!FORMATS.some((f) => `${f[1]}x${f[2]}` === format) && <option value={format}>{s.width} × {s.height}</option>}
          {FORMATS.map(([l, w, h]) => (
            <option key={l} value={`${w}x${h}`}>
              {l} ({w}×{h})
            </option>
          ))}
        </select>
      </Row>
      <Row label="Beelden/s">
        <select
          className="field"
          value={rate}
          onChange={(e) => {
            const [fps_num, fps_den] = e.target.value.split("/").map(Number);
            void edit([{ type: "set_settings", fps_num, fps_den }]);
          }}
        >
          {!RATES.some((r) => `${r[1]}/${r[2]}` === rate) && <option value={rate}>{(s.fps_num / s.fps_den).toFixed(3)}</option>}
          {RATES.map(([l, n, d]) => (
            <option key={l} value={`${n}/${d}`}>
              {l}
            </option>
          ))}
        </select>
      </Row>
      <ColorField label="Achtergrond" value={s.background} onSave={(background) => void edit([{ type: "set_settings", background }])} />
      <p className="text-xs text-dim">Selecteer een clip om die aan te passen.</p>
    </Section>
  );
}

export function Inspector() {
  useStore((s) => s.project);
  useStore((s) => s.selected);
  const chosen = selection();
  if (!chosen.length) return <ProjectInspector />;
  const { track } = chosen[0];
  return <ClipInspector key={chosen[0].clip.id} clips={chosen.filter((c) => c.track.kind === track.kind).map((c) => c.clip)} track={track} />;
}

