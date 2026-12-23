import { describe, expect, it } from "bun:test";
import { attachedFileUrl } from "../src/video-attach";

describe("web video attachments", () => {

  it("builds inline and download /file URLs with percent-encoded paths", () => {
    expect(attachedFileUrl("/home/user/attachments/t1/a1-my video.mp4", true)).toBe(
      "/file?path=%2Fhome%2Fuser%2Fattachments%2Ft1%2Fa1-my%20video.mp4&inline=1",
    );
    expect(attachedFileUrl("/home/user/attachments/t1/a1-my video.mp4", false)).toBe(
      "/file?path=%2Fhome%2Fuser%2Fattachments%2Ft1%2Fa1-my%20video.mp4",
    );
  });
});
