import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { WorkStrip } = await import("../src/work-strip");

function sampleWork(title: string) {
  return {
    word: "1 running",
    live: 1,
    rows: [
      { title, kind: "task", state: "running", doing: "building", meta: "", act: "stop", value: "t1", label: "Stop", sub: "" },
    ],
  };
}

describe("WorkStrip action error thread guard and button re-enable", () => {
  test("drops late refusal from previous thread after switching threads, and re-enables button after resolve", async () => {
    installFakeDom();
    const host = document.createElement("div");
    const pending: Array<{ resolve: () => void; reject: (e: Error) => void }> = [];
    const strip = new WorkStrip(
      host,
      () => new Promise<void>((resolve, reject) => { pending.push({ resolve, reject }); }),
      () => {},
    );

    // Show thread A, click Stop, then switch to thread B before Stop rejects
    strip.set("thread-A", sampleWork("Job A"));
    const stopA = host.querySelector('[data-testid="work-act-stop"]') as HTMLButtonElement;
    expect(stopA).toBeDefined();
    stopA.dispatchEvent(new Event("click"));
    expect(stopA.disabled).toBe(true);
    expect(pending.length).toBe(1);

    strip.set("thread-B", sampleWork("Job B"));
    pending[0].reject(new Error("thread-A failed"));
    await new Promise((r) => setTimeout(r, 10));

    // Thread B must NOT display Thread A's error
    expect(host.querySelector(".bp-work-error")).toBeNull();
    expect(host.textContent).not.toContain("thread-A failed");

    // Click Stop on Thread B, resolve without a new push -> button becomes usable again
    const stopB = host.querySelector('[data-testid="work-act-stop"]') as HTMLButtonElement;
    stopB.dispatchEvent(new Event("click"));
    expect(stopB.disabled).toBe(true);
    pending[1].resolve();
    await new Promise((r) => setTimeout(r, 10));
    expect(stopB.disabled).toBe(false);
  });
});
