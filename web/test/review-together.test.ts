import { describe, expect, test } from "bun:test";
import { ParallelReview } from "../src/review-together";

type Bar = { on: boolean; comments: number };

describe("ParallelReview (thread.review alongside thread.open)", () => {
  test("when review answers before thread.open, holds it so setThread applies it without losing it", async () => {
    let appliedLate: Array<Bar | null> = [];
    let resolveRev!: (v: { review?: Bar | null }) => void;
    const pr = new ParallelReview<Bar>(
      new Promise((r) => { resolveRev = r; }),
      () => true,
      (v) => appliedLate.push(v),
    );

    resolveRev({ review: { on: true, comments: 3 } });
    await Promise.resolve();
    // Not applied prematurely before the thread is drawn
    expect(appliedLate).toEqual([]);
    // Delivered right when thread.open draws the thread
    expect(pr.resolveForThread(null)).toEqual({ on: true, comments: 3 });
  });

  test("when thread.open answers first, applies review as soon as it arrives", async () => {
    let appliedLate: Array<Bar | null> = [];
    let resolveRev!: (v: { review?: Bar | null }) => void;
    const pr = new ParallelReview<Bar>(
      new Promise((r) => { resolveRev = r; }),
      () => true,
      (v) => appliedLate.push(v),
    );

    expect(pr.resolveForThread(null)).toBeNull();
    resolveRev({ review: { on: true, comments: 2 } });
    await Promise.resolve();
    expect(appliedLate).toEqual([{ on: true, comments: 2 }]);
  });

  test("drops a late review answer when the thread changed meanwhile", async () => {
    let current = true;
    let appliedLate: Array<Bar | null> = [];
    let resolveRev!: (v: { review?: Bar | null }) => void;
    const pr = new ParallelReview<Bar>(
      new Promise((r) => { resolveRev = r; }),
      () => current,
      (v) => appliedLate.push(v),
    );

    expect(pr.resolveForThread(null)).toBeNull();
    current = false; // user switched threads
    resolveRev({ review: { on: true, comments: 5 } });
    await Promise.resolve();
    expect(appliedLate).toEqual([]);
  });

  test("a failed review request leaves the loaded thread and fallback review intact", async () => {
    let appliedLate: Array<Bar | null> = [];
    const fallback: Bar = { on: true, comments: 1 };
    const pr = new ParallelReview<Bar>(
      Promise.reject(new Error("review unavailable")),
      () => true,
      (v) => appliedLate.push(v),
    );

    await Promise.resolve();
    await Promise.resolve();
    expect(pr.resolveForThread(fallback)).toEqual(fallback);
    expect(appliedLate).toEqual([]);
  });

  test("if thread.open fails, a succeeding review answer never draws over the error view", async () => {
    let appliedLate: Array<Bar | null> = [];
    let resolveRev!: (v: { review?: Bar | null }) => void;
    new ParallelReview<Bar>(
      new Promise((r) => { resolveRev = r; }),
      () => true,
      (v) => appliedLate.push(v),
    );

    resolveRev({ review: { on: true, comments: 4 } });
    await Promise.resolve();
    expect(appliedLate).toEqual([]);
  });
});
