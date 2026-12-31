import { expect, test } from "@playwright/test";
import { statSync } from "node:fs";
import { account, footage, importMedia, json, login } from "./helpers";

test("from an empty installation to an exported video", async ({ page }) => {
  const problems: string[] = [];
  page.on("pageerror", (e) => problems.push(e.message));
  await page.goto("/");
  await page.getByLabel("E-mailadres").fill(account.email);
  await page.getByLabel("Wachtwoord").fill(account.password);
  await page.getByRole("button", { name: "Beginnen" }).click();
  await page.getByLabel("Projectnaam").fill("Mijn eerste video");
  await page.getByRole("button", { name: "Project maken" }).click();

  await page.getByTestId("file-input").setInputFiles(footage());
  const item = page.getByTestId("media-item");
  await expect(item).toContainText("480×270");
  await item.dragTo(page.locator("[data-track]").first(), { targetPosition: { x: 5, y: 20 } });
  // The picture and its sound each have their own clip.
  const all = page.locator("[data-clip]");
  const clips = page.locator("[data-track]").first().locator("[data-clip]");
  await expect(clips).toHaveCount(1);
  await expect(all).toHaveCount(2);

  // Playback moves on and the picture is not empty.
  await page.getByRole("button", { name: "Afspelen", exact: true }).click();
  await page.waitForTimeout(1500);
  await page.getByRole("button", { name: "Pauzeren" }).click();
  const time = await page.evaluate(() => (window as any).cutlinePlayer.time);
  expect(time).toBeGreaterThan(0.8);
  expect(time).toBeLessThan(3);

  // Split, remove the first part and close the gap, then undo and redo.
  await page.evaluate(() => (window as any).cutlinePlayer.seek(2));
  await page.keyboard.press("s");
  await expect(clips).toHaveCount(2);
  await expect(all).toHaveCount(4);
  await clips.first().click({ position: { x: 20, y: 30 } });
  await page.keyboard.press("Shift+Delete");
  await expect(clips).toHaveCount(1);
  await expect(all).toHaveCount(2);
  const duration = () => page.evaluate(() => (window as any).cutlinePlayer.duration);
  expect(await duration()).toBeCloseTo(4, 1);
  await page.keyboard.press("Control+z");
  await expect(clips).toHaveCount(2);
  await page.keyboard.press("Control+Shift+z");
  await expect(clips).toHaveCount(1);

  // Trim by dragging the right edge.
  const box = (await clips.first().boundingBox())!;
  await page.mouse.move(box.x + box.width - 2, box.y + 30);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width - 42, box.y + 30, { steps: 5 });
  await page.mouse.up();
  await expect.poll(duration).toBeCloseTo(3, 1);

  await page.getByRole("tab", { name: "Tekst", exact: true }).click();
  await page.getByRole("button", { name: "Titel", exact: true }).click();
  await expect(all).toHaveCount(3);
  await all.filter({ hasText: "Titel" }).click();
  await page.getByRole("textbox", { name: "Tekst", exact: true }).fill("Hallo wereld");
  await page.getByRole("textbox", { name: "Tekst", exact: true }).blur();
  await expect(all.filter({ hasText: "Hallo wereld" })).toHaveCount(1);
  await page.getByRole("button", { name: "Keyframe Schaal" }).click();
  await expect(page.getByLabel("Verloop")).toBeVisible();

  await page.getByRole("button", { name: "Exporteren" }).first().click();
  await page.getByRole("button", { name: "Snelle proef" }).click();
  await page.getByRole("button", { name: /Exporteren \(/ }).click();
  const row = page.getByTestId("export").first();
  await expect(row.getByRole("button", { name: "Opslaan" })).toBeVisible({ timeout: 60_000 });
  const download = page.waitForEvent("download");
  await row.getByRole("button", { name: "Opslaan" }).click();
  const file = await download;
  expect(file.suggestedFilename()).toBe("Mijn eerste video.mp4");
  expect(statSync(await file.path()).size).toBeGreaterThan(10_000);
  expect(problems).toEqual([]);
});

test("automatic edits can be watched, skipped and switched off", async ({ page }) => {
  await login(page);
  const p = await json(page.request, "POST", "/projects", { name: "Live", width: 480, height: 270 });
  const media = await importMedia(page.request, p.id);
  const track = p.timeline.tracks[0].id;
  await json(page.request, "PATCH", `/projects/${p.id}/timeline`, { commands: [{ type: "add_media", track_id: track, media_id: media }] });
  const cut = (ranges: { start: number; end: number }[]) =>
    json(page.request, "POST", `/projects/${p.id}/tools/edit_timeline`, { label: "Inkorten", commands: [{ type: "delete_ranges", ranges }] });
  await page.goto(`/#${p.id}`);
  const all = page.locator("[data-clip]");
  await expect(all).toHaveCount(2);

  await cut([{ start: 1, end: 2 }, { start: 4, end: 4.5 }]);
  await expect(page.getByTestId("live")).toHaveText("Inkorten: knip 1 van 2");
  // The part that goes is marked on both tracks before it disappears.
  await expect(page.locator('[data-mark="gone"]')).toHaveCount(2);
  await expect(page.getByTestId("live")).toHaveText("Inkorten: knip 2 van 2");
  await expect(page.getByTestId("live")).toHaveCount(0);
  await expect(all).toHaveCount(6);
  const duration = () => page.evaluate(() => (window as any).cutlinePlayer.duration);
  expect(await duration()).toBeCloseTo(4.5, 1);

  await cut([{ start: 0.5, end: 1 }]);
  await expect(page.getByTestId("live")).toBeVisible();
  await page.getByRole("button", { name: "Overslaan" }).click();
  await expect(page.getByTestId("live")).toHaveCount(0);
  await expect.poll(duration).toBeCloseTo(4, 1);

  await page.getByLabel("Live meekijken").selectOption("off");
  await cut([{ start: 0, end: 0.5 }]);
  await expect.poll(duration).toBeCloseTo(3.5, 1);
  await expect(page.getByTestId("live")).toHaveCount(0);
  await page.getByLabel("Live meekijken").selectOption("normal");

  // Undo gives the previous version back at once.
  await page.getByTitle(/Ongedaan maken/).click();
  await expect.poll(duration).toBeCloseTo(4, 1);
});

test("effects can be added, seen and taken off", async ({ page }) => {
  const problems: string[] = [];
  page.on("pageerror", (e) => problems.push(e.message));
  page.on("console", (m) => m.type() === "error" && problems.push(m.text()));
  await login(page);
  const p = await json(page.request, "POST", "/projects", { name: "Effecten", width: 480, height: 270 });
  const media = await importMedia(page.request, p.id);
  await json(page.request, "PATCH", `/projects/${p.id}/timeline`, { commands: [{ type: "add_media", track_id: p.timeline.tracks[0].id, media_id: media }] });
  await page.goto(`/#${p.id}`);
  await expect(page.locator("[data-clip]")).toHaveCount(2);
  await page.evaluate(() => (window as any).cutlinePlayer.seek(1));
  const grey = () =>
    page.evaluate(async () => {
      const q = (window as any).cutlinePlayer;
      await q.settled();
      const c = document.querySelector<HTMLCanvasElement>("[data-testid=preview]")!;
      const g = new OffscreenCanvas(c.width, c.height).getContext("2d")!;
      g.drawImage(c, 0, 0);
      const d = g.getImageData(0, 0, c.width, c.height).data;
      let most = 0;
      for (let i = 0; i < d.length; i += 4) most = Math.max(most, Math.abs(d[i] - d[i + 2]));
      return most < 6;
    });
  expect(await grey()).toBe(false);
  await page.getByRole("tab", { name: "Effecten" }).click();
  await page.getByRole("button", { name: "Zwart-wit" }).click();
  await expect.poll(grey).toBe(true);
  await page.getByRole("button", { name: "Alle effecten weghalen" }).first().click();
  await expect.poll(grey).toBe(false);

  // Only half a second, from the playhead.
  await page.getByLabel("Duur").selectOption("0.5");
  await page.getByRole("button", { name: "Glitch" }).first().click();
  const glitch = async () => (await json(page.request, "GET", `/projects/${p.id}`)).timeline.tracks[0].clips[0].keyframes?.glitch?.map((k: { time: number }) => Math.round(k.time * 10) / 10);
  await expect.poll(glitch).toEqual([0, 1, 1, 1.5]);
  await page.getByTitle(/Ongedaan maken/).click();
  await expect.poll(glitch).toBeUndefined();
  expect(problems).toEqual([]);
});

test("settings, quick actions and history work from the interface", async ({ page }) => {
  await login(page);
  await page.goto("/");
  await page.getByRole("button", { name: "Mijn eerste video" }).click();
  await page.getByText("zonder taalmodel").click();
  await page.getByRole("button", { name: "Verticaal maken" }).click();
  await expect(page.getByTestId("tool-result")).toContainText("Beeldformaat aangepast");
  await expect.poll(() => page.getByTestId("preview").evaluate((c: HTMLCanvasElement) => c.height > c.width)).toBe(true);
  await page.getByTitle("Versiegeschiedenis").click();
  await expect(page.getByRole("dialog")).toContainText("Formaat 1080×1920");
  await page.getByRole("dialog").getByRole("button", { name: "Herstellen" }).first().click();
  await expect.poll(() => page.getByTestId("preview").evaluate((c: HTMLCanvasElement) => c.height < c.width)).toBe(true);
  await page.getByRole("dialog").getByTitle("Sluiten", { exact: true }).click();

  await page.getByTitle("Instellingen").click();
  await page.getByRole("button", { name: "Provider toevoegen" }).click();
  await page.getByLabel("Provider").selectOption("ollama");
  await page.getByRole("button", { name: "Opslaan", exact: true }).click();
  await expect(page.getByText("http://localhost:11434/v1 · lokaal")).toBeVisible();
  await page.getByRole("tab", { name: "API en webhooks" }).click();
  await page.getByPlaceholder("Naam van het programma").fill("Test");
  await page.getByRole("button", { name: "API-key maken" }).click();
  await expect(page.getByText(/^ck_[0-9a-f]{64}$/)).toBeVisible();
  await page.getByRole("tab", { name: "Systeem" }).click();
  await expect(page.getByText("libx264")).toBeVisible();
});
