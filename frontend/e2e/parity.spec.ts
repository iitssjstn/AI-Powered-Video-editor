import { expect, test } from "@playwright/test";
import { importMedia, json, login } from "./helpers";

/** Difference between the preview canvas and the frame the export engine renders. */
async function compare(page: import("@playwright/test").Page, project: string, t: number) {
  return page.evaluate(
    async ([id, t]) => {
      const p = (window as any).cutlinePlayer;
      p.seek(t);
      await p.settled();
      const c = document.querySelector<HTMLCanvasElement>("[data-testid=preview]")!;
      const { width: w, height: h } = c;
      const read = (src: CanvasImageSource) => {
        const o = new OffscreenCanvas(w, h);
        const g = o.getContext("2d", { willReadFrequently: true })!;
        g.drawImage(src, 0, 0, w, h);
        return g.getImageData(0, 0, w, h).data;
      };
      const a = read(c);
      const r = await fetch(`/api/v1/projects/${id}/frame?t=${t}&height=${h}`);
      const b = read(await createImageBitmap(await r.blob()));
      let sum = 0;
      let off = 0;
      let bias = 0;
      for (let i = 0; i < a.length; i += 4) {
        const d = (Math.abs(a[i] - b[i]) + Math.abs(a[i + 1] - b[i + 1]) + Math.abs(a[i + 2] - b[i + 2])) / 3;
        sum += d;
        bias += (a[i] + a[i + 1] + a[i + 2] - b[i] - b[i + 1] - b[i + 2]) / 3;
        if (d > 40) off++;
      }
      const code = (d: Uint8ClampedArray) => [...Array(10).keys()].reduce((n, k) => n | (+(d[(Math.floor(h * 0.95) * w + Math.floor((k + 0.5) * (w / 10))) * 4] > 128) << k), 0);
      return { mean: sum / (a.length / 4), bias: bias / (a.length / 4), off: off / (a.length / 4), preview: code(a), exported: code(b) };
    },
    [project, t] as const,
  );
}

test("the preview shows the same frames and colours as the export", async ({ page }) => {
  await login(page);
  const p = await json(page.request, "POST", "/projects", { name: "Vergelijking", width: 960, height: 540 });
  const media = await importMedia(page.request, p.id);
  const v = p.timeline.tracks[0].id;
  const add = (id: string, from: number, to: number) => ({ type: "add_media", track_id: v, media_id: media, source_in: from, source_out: to, id });
  const text = { font: "Montserrat", weight: 900, size: 110, outline_width: 8, box_color: "#1b4f72", highlight_color: "#ffd23f" };
  await json(page.request, "PATCH", `/projects/${p.id}/timeline`, {
    commands: [
      add("plain", 0.5, 2.5), add("fast", 1, 3), add("graded", 3, 5), add("turned", 0, 2),
      { type: "set_speed", clip_id: "fast", speed: 2, ripple: true },
      { type: "update_clips", clip_ids: ["graded"], patch: { color: { exposure: 0.2, contrast: 0.3, saturation: -0.5, temperature: 0.4, shadows: 0.3, highlights: -0.4 }, effects: { vignette: 0.6 } } },
      { type: "update_clips", clip_ids: ["turned"], patch: { transform: { rotation: 12, scale: 0.8, x: 0.1, crop_left: 0.1, flip_h: true, opacity: 0.8 }, effects: { blur: 12 } } },
      { type: "set_transition", clip_id: "graded", transition: { kind: "crossfade", duration: 0.6 } },
      { type: "set_transition", clip_id: "turned", transition: { kind: "wipe_left", duration: 0.6 } },
      { type: "add_track", kind: "video", id: "titles" },
      { type: "add_clip", track_id: "titles", clip: { start: 0.5, duration: 5, content: { type: "text", text: "Zomer én één", style: text, words: [{ text: "Zomer", start: 0, end: 1 }, { text: "én", start: 1, end: 2 }, { text: "één", start: 2, end: 3 }] }, transform: { y: -0.25 } } },
    ],
  });
  await page.goto(`/#${p.id}`);
  await expect(page.getByTestId("preview")).toBeVisible();
  const report: Record<string, unknown>[] = [];
  for (const t of [0, 0.4, 1.1, 1.9667, 2, 2.5, 2.9667, 3, 3.3, 4.2, 5.2, 6.1]) report.push({ t, ...(await compare(page, p.id, t)) });
  console.table(report);
  for (const r of report as { t: number; mean: number; bias: number; off: number; preview: number; exported: number }[]) {
    expect(r.mean, `t=${r.t}: average colour difference`).toBeLessThan(5);
    expect(Math.abs(r.bias), `t=${r.t}: overall brightness`).toBeLessThan(1);
    expect(r.off, `t=${r.t}: share of clearly different pixels`).toBeLessThan(0.02);
    // Untransformed clips carry a readable frame number.
    if (r.t < 3) expect(r.preview, `t=${r.t}: frame number`).toBe(r.exported);
  }
});

test("every effect looks the same in the preview and the export", async ({ page }) => {
  await login(page);
  const p = await json(page.request, "POST", "/projects", { name: "Effecten", width: 960, height: 540 });
  const media = await importMedia(page.request, p.id);
  const track = p.timeline.tracks[0].id;
  const effects = ["film", "vhs", "dream", "horror", "poster", "sepia", "glitch", "shake", "flash", "rgb_split", "pixelate", "grain", "sharpen", "invert", "mirror", "punch_in", "pan_left", "spin"];
  const moves = ["flash", "blur", "spin", "glitch", "whip", "slide_up"];
  const id = (i: number) => `fx${i}`;
  await json(page.request, "PATCH", `/projects/${p.id}/timeline`, {
    commands: [
      ...effects.flatMap((effect, i) => [
        { type: "add_media", track_id: track, media_id: media, source_in: i * 0.2, source_out: i * 0.2 + 1, id: id(i) },
        { type: "apply_effect", effect, strength: 0.8, clip_ids: [id(i)] },
      ]),
      // A blurred background shows when the picture does not fill the canvas.
      { type: "add_media", track_id: track, media_id: media, source_in: 1, source_out: 2, id: "back" },
      { type: "apply_effect", effect: "blur_background", clip_ids: ["back"] },
      { type: "update_clips", clip_ids: ["back"], patch: { transform: { crop_left: 0.35, crop_right: 0.35 } } },
      // A key colour that occurs in the footage, over a plain background.
      { type: "add_media", track_id: track, media_id: media, source_in: 2, source_out: 3, id: "key" },
      { type: "update_clips", clip_ids: ["key"], patch: { effects: { chroma_key: { color: "#2040c0", tolerance: 0.3, softness: 0.3 } } } },
      { type: "set_settings", background: "#c04020" },
      ...moves.flatMap((kind, i) => [
        { type: "add_media", track_id: track, media_id: media, source_in: 3 - i * 0.3, source_out: 4 - i * 0.3, id: `tr${i}` },
        { type: "set_transition", clip_id: `tr${i}`, transition: { kind, duration: 0.8 } },
      ]),
    ],
  });
  await page.goto(`/#${p.id}`);
  await expect(page.getByTestId("preview")).toBeVisible();
  const names = [...effects, "blur_background", "chroma_key", ...moves.map((m) => `overgang ${m}`)];
  const report: { name: string; mean: number; bias: number; off: number }[] = [];
  for (const [i, name] of names.entries()) {
    const r = await compare(page, p.id, i + (name === "flash" ? 0.1 : 0.3));
    report.push({ name, mean: +r.mean.toFixed(2), bias: +r.bias.toFixed(2), off: +r.off.toFixed(4) });
  }
  console.table(report);
  for (const r of report) {
    expect(r.mean, `${r.name}: average colour difference`).toBeLessThan(7);
    expect(Math.abs(r.bias), `${r.name}: overall brightness`).toBeLessThan(2);
    expect(r.off, `${r.name}: share of clearly different pixels`).toBeLessThan(0.03);
  }
});
