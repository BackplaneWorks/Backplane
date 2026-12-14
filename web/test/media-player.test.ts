import { describe, expect, test } from "bun:test";
import { bufferedShare, clampSeek, formatMediaTime, mediaKeyAction, MEDIA_SPEEDS, speedLabel, stepMediaSpeed } from "../src/viewers/media-player";
import { mediaKindOf, ownLineMedia } from "../src/inline-media";

describe("media player: the pure parts", () => {
  test("time reads as m:ss, h:mm:ss, and a dash for an unknown length", () => {
    expect(formatMediaTime(0)).toBe("0:00");
    expect(formatMediaTime(65.9)).toBe("1:05");
    expect(formatMediaTime(3723)).toBe("1:02:03");
    expect(formatMediaTime(NaN)).toBe("–:––");
    expect(formatMediaTime(Infinity)).toBe("–:––");
  });
  test("speed steps along the ladder and stops at its ends", () => {
    expect(stepMediaSpeed(1, 1)).toBe(1.25);
    expect(stepMediaSpeed(1, -1)).toBe(0.75);
    expect(stepMediaSpeed(1.1, 1)).toBe(1.25);
    expect(stepMediaSpeed(1.1, -1)).toBe(1);
    expect(stepMediaSpeed(MEDIA_SPEEDS[MEDIA_SPEEDS.length - 1], 1)).toBe(3);
    expect(stepMediaSpeed(0.25, -1)).toBe(0.25);
    expect(speedLabel(1)).toBe("1×");
    expect(speedLabel(1.25)).toBe("1.25×");
  });
  test("a seek stays inside the file", () => {
    expect(clampSeek(-3, 10)).toBe(0);
    expect(clampSeek(12, 10)).toBe(10);
    expect(clampSeek(4, 10)).toBe(4);
    expect(clampSeek(4, NaN)).toBe(0);
  });
  test("the buffered span is the one under the playhead", () => {
    expect(bufferedShare([[0, 5], [20, 30]], 2, 40)).toBe(0.125);
    expect(bufferedShare([[0, 5], [20, 30]], 21, 40)).toBe(0.75);
    expect(bufferedShare([], 2, 40)).toBe(0);
    expect(bufferedShare([[0, 5]], 2, Infinity)).toBe(0);
  });
  test("keys", () => {
    expect(mediaKeyAction(" ")).toEqual({ do: "toggle" });
    expect(mediaKeyAction("ArrowLeft")).toEqual({ do: "seek", by: -5 });
    expect(mediaKeyAction("ArrowRight", true)).toEqual({ do: "seek", by: 1 });
    expect(mediaKeyAction("m")).toEqual({ do: "mute" });
    expect(mediaKeyAction("L")).toEqual({ do: "loop" });
    expect(mediaKeyAction("l")).toEqual({ do: "seek", by: 10 });
    expect(mediaKeyAction(">")).toEqual({ do: "speed", dir: 1 });
    expect(mediaKeyAction("5")).toEqual({ do: "seekTo", share: 0.5 });
    expect(mediaKeyAction("x")).toBeNull();
  });
});

describe("inline media: what plays in the timeline", () => {
  test("kind by MIME, then by extension", () => {
    expect(mediaKindOf("video/mp4", "x")).toBe("video");
    expect(mediaKindOf("audio/mpeg", "x")).toBe("audio");
    expect(mediaKindOf(undefined, "/tmp/a.MKV")).toBe("video");
    expect(mediaKindOf(undefined, "take.flac")).toBe("audio");
    expect(mediaKindOf(undefined, "a.opus")).toBe("audio");
    expect(mediaKindOf(undefined, "a.png")).toBeNull();
    expect(mediaKindOf(undefined, "/dir.mp4/readme")).toBeNull();
  });
  test("absolute paths on their own line, not in fences, not in prose, each once", () => {
    const text = [
      "Here is the run:",
      "/home/user/out/turntable.mp4",
      "and `/home/user/out/inline.mp4` in prose stays a link",
      "`/home/user/out/beep.wav`",
      "```",
      "/home/user/out/in-code.webm",
      "```",
      "/home/user/out/turntable.mp4",
      "relative/clip.mp4",
      "C:\\Users\\user\\clip.mov",
      "file:///home/user/My%20Clip.webm",
      "/home/user/out/board.png",
    ].join("\n");
    expect(ownLineMedia(text)).toEqual([
      { path: "/home/user/out/turntable.mp4", kind: "video" },
      { path: "/home/user/out/beep.wav", kind: "audio" },
      { path: "C:\\Users\\user\\clip.mov", kind: "video" },
      { path: "/home/user/My Clip.webm", kind: "video" },
    ]);
  });
});
