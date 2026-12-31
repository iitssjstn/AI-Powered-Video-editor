import type { Settings } from "../types";
import { fpsOf } from "../engine/eval";

const two = (n: number) => String(Math.floor(n)).padStart(2, "0");

export function timecode(t: number, s: Settings): string {
  const fps = Math.round(fpsOf(s));
  const f = Math.round(t * fpsOf(s));
  const sec = Math.floor(f / fps);
  return `${two(sec / 3600)}:${two((sec / 60) % 60)}:${two(sec % 60)}:${two(f % fps)}`;
}
export function clock(t: number): string {
  const s = Math.round(t);
  return s >= 3600 ? `${Math.floor(s / 3600)}:${two((s / 60) % 60)}:${two(s % 60)}` : `${Math.floor(s / 60)}:${two(s % 60)}`;
}
export const bytes = (n: number) =>
  n > 1e9 ? `${(n / 1e9).toFixed(1)} GB` : n > 1e6 ? `${(n / 1e6).toFixed(1)} MB` : `${Math.ceil(n / 1e3)} kB`;
export const when = (ms: number) =>
  new Date(ms).toLocaleString("nl-NL", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
export const money = (v: number) => `$ ${v.toLocaleString("nl-NL", { minimumFractionDigits: 2, maximumFractionDigits: v < 0.1 ? 4 : 2 })}`;
