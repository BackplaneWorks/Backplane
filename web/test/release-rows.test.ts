import { describe, expect, test } from "bun:test";
import { releaseRows } from "../src/viewers/panes";

describe("release rows", () => {

  test("a file that would leave the release's folder is not offered", () => {
    const rows = releaseRows("t", {
      rel: "r",
      manifest: { files: ["../x", "/etc/passwd", "ok.csv"], drawings: [{ kind: "drill", file: "drawings/../../y.pdf" }] },
    });
    expect(rows.map((r) => r.file)).toEqual(["ok.csv"]);
  });
});
