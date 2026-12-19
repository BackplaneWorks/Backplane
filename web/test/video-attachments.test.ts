import { describe, expect, it } from "bun:test";
import { attachedFileUrl, isAllowedPdfFile, isAllowedVideoFile, isVideoAttachment } from "../src/video-attach";

describe("web video attachments", () => {
  it("recognizes video MIME types and extensions without matching images or PDFs", () => {
    expect(isVideoAttachment("video/mp4", "clip.bin")).toBe(true);
    expect(isVideoAttachment("video/quicktime", "clip.bin")).toBe(true);
    expect(isVideoAttachment("video/webm", undefined)).toBe(true);
    expect(isVideoAttachment(undefined, "/h/attachments/t1/k1-demo.mp4")).toBe(true);
    expect(isVideoAttachment(undefined, "/h/attachments/t1/k1-demo.MOV")).toBe(true);
    expect(isVideoAttachment(undefined, "clip.m4v")).toBe(true);
    expect(isVideoAttachment(undefined, "clip.webm")).toBe(true);
    expect(isVideoAttachment(undefined, "clip.3gp")).toBe(true);
    expect(isVideoAttachment("image/png", "photo.png")).toBe(false);
    expect(isVideoAttachment(undefined, "datasheet.pdf")).toBe(false);
    expect(isVideoAttachment(undefined, "")).toBe(false);
  });

  it("takes a PDF by its type or, untyped, by its name, and nothing else (#2556)", () => {
    expect(isAllowedPdfFile({ type: "application/pdf", name: "datasheet.pdf" })).toBe(true);
    expect(isAllowedPdfFile({ type: "application/pdf", name: "" })).toBe(true);
    expect(isAllowedPdfFile({ type: "", name: "LM358 Datasheet.PDF" })).toBe(true);
    expect(isAllowedPdfFile({ type: "image/png", name: "photo.png" })).toBe(false);
    expect(isAllowedPdfFile({ type: "application/zip", name: "board.zip" })).toBe(false);
    expect(isAllowedPdfFile({ type: "", name: "notes.pdf.txt" })).toBe(false);
    expect(isAllowedVideoFile({ type: "application/pdf", name: "datasheet.pdf" })).toBe(false);
  });

  it("builds inline and download /file URLs with percent-encoded paths", () => {
    expect(attachedFileUrl("/home/user/attachments/t1/a1-my video.mp4", true)).toBe(
      "/file?path=%2Fhome%2Fuser%2Fattachments%2Ft1%2Fa1-my%20video.mp4&inline=1",
    );
    expect(attachedFileUrl("/home/user/attachments/t1/a1-my video.mp4", false)).toBe(
      "/file?path=%2Fhome%2Fuser%2Fattachments%2Ft1%2Fa1-my%20video.mp4",
    );
  });
});
