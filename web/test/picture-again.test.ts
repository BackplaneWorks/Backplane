import { describe, expect, test } from "bun:test";
import { Pictures } from "../src/picture-again";
import { ImageUrlCache } from "../src/snapshot-cache";

/** An <img> as the browser runs it: every address set is one download, which the test ends with `load` or `error`. */
class Img extends EventTarget {
  downloads: string[] = [];
  set src(url: string) { this.downloads.push(url); }
  end(how: "load" | "error"): void { this.dispatchEvent(new Event(how)); }
}
const settle = () => new Promise((r) => setTimeout(r, 0));

function rig() {
  const pictures = new Pictures(new ImageUrlCache());
  const asks: Array<{ ok: (url: string) => void; fail: () => void }> = [];
  const ask = () => new Promise<string>((ok, no) => asks.push({ ok, fail: () => no(new Error("Not connected to hub")) }));
  const show = (key = "k") => {
    const img = new Img();
    pictures.show(img as unknown as HTMLImageElement, key, ask);
    return img;
  };
  pictures.connected();
  return { pictures, asks, show };
}

describe("a picture that is not there yet", () => {
  test("an ask that failed is made again on the next connection", async () => {
    const { pictures, asks, show } = rig();
    const img = show();
    asks[0].fail(); await settle();
    expect(asks.length).toBe(1);
    pictures.connected();
    expect(asks.length).toBe(2);
    asks[1].ok("/blob/a"); await settle();
    expect(img.downloads).toEqual(["/blob/a"]);
  });

  test("a download that failed is made again on the next connection, and then no more", async () => {
    const { pictures, asks, show } = rig();
    const img = show();
    asks[0].ok("/blob/a"); await settle();
    img.end("error"); await settle();
    expect(asks.length).toBe(1);
    pictures.connected();
    asks[1].ok("/blob/a"); await settle();
    img.end("load");
    pictures.connected(); pictures.connected(); await settle();
    expect([asks.length, img.downloads.length]).toEqual([2, 2]);
  });

  test("a download whose failure is heard only after the line was back is asked for at once", async () => {
    const { pictures, asks, show } = rig();
    const img = show();
    asks[0].ok("/blob/a"); await settle();
    pictures.connected();
    expect(asks.length).toBe(1);
    img.end("error");
    expect(asks.length).toBe(2);
  });

  test("a picture that is never there is asked for once a connection", async () => {
    const { pictures, asks, show } = rig();
    const img = show();
    for (let n = 1; n <= 4; n++) {
      expect(asks.length).toBe(n);
      if (n % 2) asks[n - 1].ok("/blob/gone"); else asks[n - 1].ok("");
      await settle();
      if (n % 2) img.end("error");
      await settle();
      expect(asks.length).toBe(n);
      pictures.connected();
    }
  });

  test("two places with one picture share an ask, and one under way is not doubled", async () => {
    const { pictures, asks, show } = rig();
    const a = show(), b = show();
    pictures.connected();
    expect(asks.length).toBe(1);
    asks[0].fail(); await settle();
    expect(asks.length).toBe(2);
    asks[1].ok("/blob/a"); await settle();
    expect([a.downloads.length, b.downloads.length]).toEqual([1, 1]);
  });

  test("a known address is used without an ask; when it is dead it is asked for once", async () => {
    const { asks, show } = rig();
    const first = show();
    asks[0].ok("/blob/a"); await settle();
    first.end("load");
    const again = show();
    expect([asks.length, again.downloads.length]).toEqual([1, 1]);
    again.end("error");
    expect(asks.length).toBe(2);
    asks[1].ok("/blob/a"); await settle();
    again.end("error"); await settle();
    expect(asks.length).toBe(2);
  });

  test("a row that is gone is not asked for again", async () => {
    const { pictures, asks, show } = rig();
    const img = show();
    asks[0].fail(); await settle();
    pictures.release({ contains: (x: unknown) => x === img } as unknown as HTMLElement);
    pictures.connected();
    expect(asks.length).toBe(1);
  });
});
