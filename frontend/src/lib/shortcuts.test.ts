import { expect, test } from "vitest";
import { ACTIONS, actionFor } from "./shortcuts";

const press = (key: string, mods: object = {}) => ({ key, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...mods }) as KeyboardEvent;

test("default keys are unique and custom keys replace them", () => {
  const keys = Object.values(ACTIONS).map((a) => a[1]);
  expect(new Set(keys).size).toBe(keys.length);
  expect(actionFor(press("z", { ctrlKey: true, shiftKey: true }), {})).toBe("redo");
  expect(actionFor(press(" "), {})).toBe("play");
  expect(actionFor(press("+", { shiftKey: true }), {})).toBe("zoom_in");
  expect(actionFor(press("x"), { split: "X" })).toBe("split");
  expect(actionFor(press("s"), { split: "X" })).toBeUndefined();
});
