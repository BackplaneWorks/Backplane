import { describe, expect, test } from "bun:test";
import { mapClickToPageCoords, mapKeyToBrowserOp, SerialQueue } from "../src/viewers/browser-input";

describe("browser-input", () => {
  test("maps click coordinates inside object-fit:contain top-aligned image to 0..1000", () => {
    // Container 800x600, image 1280x720 -> scale = 800/1280 = 0.625 -> rendered 800x450 at (0,0)
    const box = { left: 100, top: 50, width: 800, height: 600, naturalWidth: 1280, naturalHeight: 720 };
    expect(mapClickToPageCoords(100, 50, box)).toEqual({ x: 0, y: 0 });
    expect(mapClickToPageCoords(500, 275, box)).toEqual({ x: 500, y: 500 });
    expect(mapClickToPageCoords(900, 500, box)).toEqual({ x: 1000, y: 1000 });
    // Below rendered height (y=550 > 50+450) -> null (outside image)
    expect(mapClickToPageCoords(500, 550, box)).toBeNull();
  });

  test("maps stage keyboard events and shortcuts to browser ops", () => {
    expect(mapKeyToBrowserOp({ key: "a" })).toEqual({ op: "type", text: "a" });
    expect(mapKeyToBrowserOp({ key: "Enter" })).toEqual({ op: "press", key: "Enter" });
    expect(mapKeyToBrowserOp({ key: "a", ctrlKey: true })).toEqual({
      op: "press",
      key: "ControlOrMeta+a",
    });
    expect(mapKeyToBrowserOp({ key: "z", metaKey: true, shiftKey: true })).toEqual({
      op: "press",
      key: "Shift+ControlOrMeta+z",
    });
    expect(mapKeyToBrowserOp({ key: "Shift" })).toBeNull();
  });

  test("SerialQueue executes operations strictly in FIFO order", async () => {
    const q = new SerialQueue();
    const order: number[] = [];
    const p1 = q.enqueue(async () => {
      await new Promise((r) => setTimeout(r, 25));
      order.push(1);
    });
    const p2 = q.enqueue(async () => {
      order.push(2);
    });
    const p3 = q.enqueue(async () => {
      order.push(3);
    });
    await Promise.all([p1, p2, p3]);
    expect(order).toEqual([1, 2, 3]);
  });
});
