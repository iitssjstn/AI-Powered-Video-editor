import { expect, test } from "@playwright/test";
import { statSync } from "node:fs";
import { account, footage, login } from "./helpers";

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
  const clips = page.locator("[data-clip]");
  await expect(clips).toHaveCount(1);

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
  await clips.first().click({ position: { x: 20, y: 30 } });
  await page.keyboard.press("Shift+Delete");
  await expect(clips).toHaveCount(1);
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

  await page.getByRole("tab", { name: "Tekst en vlakken" }).click();
  await page.getByRole("button", { name: "Titel", exact: true }).click();
  await expect(clips).toHaveCount(2);
  await clips.filter({ hasText: "Titel" }).click();
  await page.getByRole("textbox", { name: "Tekst", exact: true }).fill("Hallo wereld");
  await page.getByRole("textbox", { name: "Tekst", exact: true }).blur();
  await expect(clips.filter({ hasText: "Hallo wereld" })).toHaveCount(1);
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
