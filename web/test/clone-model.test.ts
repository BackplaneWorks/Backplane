import { describe, expect, test } from "bun:test";
import { isNewer, type CloneJob } from "../src/clone-model";

const job = (state: string, ended = 0, extra: Partial<CloneJob> = {}): CloneJob => ({ id: "w1-a", state, ended, ...extra });

describe("isNewer", () => {
  test("a terminal state beats running; running never beats it", () => {
    for (const t of ["done", "failed", "cancelled"]) {
      expect(isNewer(job("running"), job(t, 5))).toBe(true);
      expect(isNewer(job(t, 5), job("running"))).toBe(false);
    }
  });
});
