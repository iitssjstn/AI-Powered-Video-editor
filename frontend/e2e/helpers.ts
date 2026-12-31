import { type APIRequestContext, type Page, expect } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const dir = process.env.CUTLINE_E2E!;
export const account = { email: "e2e@example.com", password: "a long password" };

/** 6 seconds; a strip at the bottom shows the frame number as a binary bar code. */
export function footage(): string {
  const file = join(dir, "beeld.mp4");
  if (!existsSync(file)) {
    const bars = "geq=lum='if(gt(Y,239),if(bitand(N,pow(2,floor(X/48))),235,16),lum(X,Y))':cb='if(gt(Y,119),128,cb(X,Y))':cr='if(gt(Y,119),128,cr(X,Y))'";
    execFileSync("ffmpeg", ["-y", "-nostdin", "-loglevel", "error", "-f", "lavfi", "-i", `mandelbrot=s=480x270:r=30,format=yuv420p,${bars}`,
      "-f", "lavfi", "-i", "sine=f=330:r=48000", "-t", "6", "-c:v", "libx264", "-crf", "10", "-c:a", "aac", "-shortest", file]);
  }
  return file;
}

export async function login(page: Page) {
  const r = await page.request.post("/api/v1/auth/setup", { data: account });
  if (!r.ok()) expect((await page.request.post("/api/v1/auth/login", { data: account })).ok()).toBeTruthy();
}

export async function json(r: APIRequestContext, method: string, path: string, data?: unknown) {
  const x = await r.fetch(`/api/v1${path}`, { method, data });
  expect(x.ok(), `${method} ${path}: ${x.ok() ? "" : await x.text()}`).toBeTruthy();
  return x.json();
}

export async function importMedia(r: APIRequestContext, project: string): Promise<string> {
  const x = await r.post(`/api/v1/media/upload?project_id=${project}`, { multipart: { file: { name: "beeld.mp4", mimeType: "video/mp4", buffer: readFileSync(footage()) } } });
  const [m] = await x.json();
  await expect.poll(async () => (await json(r, "GET", `/media/${m.id}`)).status).toBe("ready");
  return m.id;
}
