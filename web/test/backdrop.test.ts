import { expect, test } from "bun:test";
import { closeOutside } from "../src/backdrop";

test("a press around a dialog closes it; the second press of a double one and a drag out of the dialog do not", () => {
  const on: Record<string, (e: unknown) => void> = {};
  const back = { addEventListener: (k: string, f: (e: unknown) => void) => { on[k] = f; } }, field = {};
  let closed = 0;
  closeOutside(back as unknown as HTMLElement, () => { closed++; });
  const press = (down: unknown, up: unknown, detail = 1) => { on.mousedown({ target: down }); on.click({ target: up, detail }); return closed; };
  expect(press(back, back, 2)).toBe(0);
  expect(press(field, back)).toBe(0);
  expect(press(field, field)).toBe(0);
  expect(press(back, back)).toBe(1);
});
