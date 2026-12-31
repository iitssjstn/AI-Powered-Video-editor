import { expect, test } from "vitest";
import type { MediaInfo, Timeline } from "../types";
import fixtures from "./eval.fixtures.json";
import { clipGain, layers } from "./eval";

const tl = fixtures.timeline as unknown as Timeline;
const media = new Map(Object.entries(fixtures.media)) as unknown as Map<string, MediaInfo>;

function same(a: unknown, b: unknown, path: string) {
  if (typeof b === "number") expect(a, path).toBeCloseTo(b, 8);
  else if (b && typeof b === "object") {
    expect(Object.keys(a as object).sort(), path).toEqual(Object.keys(b).sort());
    for (const [k, v] of Object.entries(b)) same((a as Record<string, unknown>)[k], v, `${path}.${k}`);
  } else expect(a, path).toEqual(b);
}

test("the preview evaluates every moment exactly like the export engine", () => {
  for (const s of fixtures.samples) {
    same(layers(tl, media, s.t), s.layers, `t=${s.t}`);
    s.gains.forEach((g, i) => expect(clipGain(tl, tl.tracks[1], i, s.t), `gain ${i} at ${s.t}`).toBeCloseTo(g, 8));
  }
});
