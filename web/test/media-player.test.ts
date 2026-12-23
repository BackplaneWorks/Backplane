import { expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

test("media copy offers a PNG bitmap or the original media type, never a text path", async () => {
  const { clipboardType, copyMedia } = await import("../src/media-copy");
  const { attachedFileUrl } = await import("../src/video-attach");
  expect(clipboardType("frame.JPEG", false)).toBe("image/png");
  expect(clipboardType("movie.MP4", false)).toBe("video/mp4");
  expect(clipboardType("sound.wav", false)).toBe("audio/wav");
  expect(await copyMedia("/file", clipboardType("unknown.zip", false))).toBe("unsupported");
  expect(attachedFileUrl("/clip #1.mp4", false, "peer~t")).toBe("/file?path=%2Fclip%20%231.mp4&thread=peer~t");
});
