import { expect, test } from "@playwright/test";
import { statSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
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

/** Stands in for a language model: makes the same edit for every assignment. */
async function standIn(input: object) {
  const seen: string[] = [];
  const server = createServer((request, reply) => {
    let body = "";
    request.on("data", (d) => (body += d));
    request.on("end", () => {
      const messages = JSON.parse(body).messages;
      seen.push(messages[1].content);
      const call = { id: "a", type: "function", function: { name: "edit_video", arguments: JSON.stringify(input) } };
      const message = messages.length === 2 ? { content: null, tool_calls: [call] } : { content: "De video is klaar." };
      reply.setHeader("content-type", "application/json");
      reply.end(JSON.stringify({ choices: [{ message, finish_reason: "stop" }], usage: { prompt_tokens: 10, completion_tokens: 5 } }));
    });
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  return { url: `http://127.0.0.1:${(server.address() as AddressInfo).port}/v1`, seen, stop: () => server.close() };
}

test("what someone changes becomes a rule they can see and change", async ({ page }) => {
  const problems: string[] = [];
  page.on("pageerror", (e) => problems.push(e.message));
  page.on("dialog", (d) => void d.accept());
  await login(page);
  await json(page.request, "DELETE", "/style");
  const p = await json(page.request, "POST", "/projects", { name: "Vakantie", width: 480, height: 270 });
  const media = await importMedia(page.request, p.id);
  const segments = [0, 1.4, 2.8, 4.2].map((start) => ({ media_id: media, start, end: start + 0.9 }));
  const ai = await standIn({ segments, zoom: true });
  const provider = await json(page.request, "POST", "/providers", { name: "Nep", kind: "custom", base_url: ai.url });
  const settings = await json(page.request, "GET", "/settings");
  await json(page.request, "PUT", "/settings", { ...settings, models: { editing: { provider_id: provider.id, model: "m" } } });
  await page.addInitScript(() => (localStorage.setItem("ai-mode", "autopilot"), localStorage.setItem("live-speed", "off")));
  await page.goto(`/#${p.id}`);
  const link = page.getByTitle("Wat Cutline over je smaak heeft geleerd");
  await expect(link).toHaveText("Mijn stijl: nog geen regels");

  await page.getByLabel("Opdracht voor de AI").fill("Maak hier een korte video van");
  await page.keyboard.press("Enter");
  await expect(page.getByText("De video is klaar.")).toBeVisible();
  expect(ai.seen[0]).not.toContain("<style>");

  // Throwing the result away is the moment to ask what was wrong. The answer is a rule at once.
  await page.getByRole("button", { name: "Alles terugdraaien" }).click();
  await expect(page.getByText("Wat was er niet goed?")).toBeVisible();
  await page.getByRole("button", { name: "Te vroeg afgekapt" }).click();
  await page.getByLabel("Wat moet voortaan anders?").fill("Begin met het mooiste beeld");
  await page.getByTestId("rating").getByRole("button", { name: "Alleen onthouden" }).click();
  await expect(link).toHaveText("Mijn stijl: 3 regels");
  await page.getByTitle(/Ongedaan maken/).click();
  await link.click();
  await expect(page.getByRole("tab", { name: "Mijn stijl" })).toHaveAttribute("aria-selected", "true");
  const rules = page.getByTestId("style-rule");
  const room = rules.filter({ hasText: "Laat na een zin 0,4 seconde ruimte voor de knip." });
  await expect(room).toHaveCount(1);
  await room.getByRole("spinbutton").fill("0.6");
  await room.getByRole("spinbutton").press("Enter");
  await expect(rules.filter({ hasText: "Laat na een zin 0,6 seconde ruimte voor de knip." })).toHaveCount(1);
  await rules.filter({ hasText: "voor het eerste woord" }).getByRole("checkbox").uncheck();
  await page.getByLabel("Nieuwe regel").fill("Geen muziek");
  await page.getByRole("button", { name: "Toevoegen", exact: true }).click();
  await expect(rules).toHaveCount(4);
  await page.getByTitle("Sluiten", { exact: true }).click();
  await expect(link).toHaveText("Mijn stijl: 3 regels");

  // Correct the video by hand and export it: noticed, but not yet a rule.
  const clips = (await json(page.request, "GET", `/projects/${p.id}`)).timeline.tracks[0].clips;
  expect(clips).toHaveLength(4);
  await page.locator("[data-track]").first().locator("[data-clip]").nth(1).click();
  await page.getByRole("tab", { name: "Eigenschappen" }).click();
  await page.getByRole("spinbutton", { name: "Schaal" }).fill("1");
  await page.keyboard.press("Enter");
  await json(page.request, "PATCH", `/projects/${p.id}/timeline`, { commands: [{ type: "update_clips", clip_ids: [clips[3].id], patch: { transform: { scale: 1 } } }] });
  await page.getByRole("button", { name: "Exporteren" }).first().click();
  await page.getByRole("button", { name: "Snelle proef" }).click();
  await page.getByRole("button", { name: /Exporteren \(/ }).click();
  await page.getByTitle("Sluiten", { exact: true }).click();
  await page.getByRole("tab", { name: "AI", exact: true }).click();
  await expect(link).toHaveText("Mijn stijl: 3 regels · 1 ding viel op");
  await link.click();
  const noticed = page.getByTestId("style-noticed");
  await expect(noticed).toContainText("Niet inzoomen op clips.");
  await noticed.getByRole("button", { name: "Onthouden" }).click();
  await expect(noticed).toHaveCount(0);
  await expect(rules.filter({ hasText: "Niet inzoomen op clips." })).toHaveCount(1);
  const video = page.getByTestId("style-video");
  await expect(video).toContainText(/Vakantie.*\d\d%/);
  // The corrected video itself is kept too, to train a model of the user's own.
  const examples = page.getByTestId("style-examples");
  await expect(examples).toContainText("1 montage bewaard");
  const saved = page.waitForEvent("download");
  await examples.getByText("Opslaan als bestand").click();
  expect((await saved).suggestedFilename()).toBe("cutline-lesmateriaal.json");
  await video.click();
  await expect(video.getByText("Zoom weggehaald bij 2 van de 2 clips")).toBeVisible();
  await page.getByTitle("Sluiten", { exact: true }).click();

  // The next assignment follows them, without the one that is switched off.
  await page.getByLabel("Opdracht voor de AI").fill("Nog een keer");
  await page.keyboard.press("Enter");
  await expect(page.getByText("Rekening gehouden met 4 regels uit Mijn stijl")).toBeVisible();
  const told = ai.seen.at(-1)!;
  for (const rule of ["Geen muziek", "0,6 seconde ruimte", "Niet inzoomen op clips.", "Begin met het mooiste beeld"]) expect(told).toContain(rule);
  expect(told).not.toContain("voor het eerste woord");
  // The model asked to zoom in again; the rule prevents it.
  const again = (await json(page.request, "GET", `/projects/${p.id}`)).timeline.tracks[0].clips;
  expect(again.map((c: { transform: { scale: number } }) => c.transform.scale)).toEqual([1, 1, 1, 1]);

  // Not good yet: say what is wrong and have it made again in one go.
  await page.getByRole("button", { name: "Kan beter" }).last().click();
  await page.getByRole("button", { name: "Te druk" }).click();
  await page.getByRole("button", { name: "Opnieuw maken" }).click();
  await expect(page.getByText("Dit was niet goed aan de vorige versie: te druk.")).toBeVisible();
  await expect(page.getByText("Rekening gehouden met 5 regels uit Mijn stijl")).toBeVisible();
  expect(ai.seen.at(-1)).toContain("Weinig effecten: houd het beeld rustig.");

  await link.click();
  await page.getByRole("button", { name: "Alles vergeten" }).click();
  await expect(rules).toHaveCount(0);
  // The other tests start without a provider.
  await json(page.request, "DELETE", `/providers/${provider.id}`);
  ai.stop();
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
