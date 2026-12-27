import { describe, expect, test } from "bun:test";
import { interpolate, silentFolder } from "../src/i18n-format";

describe("i18n interpolate", () => {
  test("inserts $& and other regex replacement tokens literally", () => {
    expect(interpolate("Answered: {answer}", { answer: "$&" })).toBe("Answered: $&");
    expect(interpolate("Answered: {answer}", { answer: "$$ $` $' $1" })).toBe("Answered: $$ $` $' $1");
  });

  test("does not re-interpolate placeholder tokens inside variable values", () => {
    expect(interpolate("Finished {time} · {dur}", { time: "{dur}", dur: "3s" })).toBe("Finished {dur} · 3s");
  });
});

describe("the hub's words for a folder that does not answer", () => {
  const said = (folder: string) => `This project's folder does not answer: ${folder}. Is its drive connected?`;
  test("give the folder, also one with dots and spaces", () => {
    for (const f of ["/mnt/usb/amp", "/mnt/a. b/v1.2", "D:\\boards"]) expect(silentFolder(said(f))).toBe(f);
  });
  test("are no other text", () => {
    for (const x of ["", "not in this project", said("/x") + " no", "Error: " + said("/x")]) expect(silentFolder(x)).toBeNull();
  });
});
