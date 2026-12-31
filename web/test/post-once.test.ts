import { expect, test } from "bun:test";
import { PostOnce } from "../src/post-once";

test("a swarm post sent again unchanged after an error keeps its id; a changed or finished one gets a new id", () => {
  const once = new PostOnce();
  let n = 0;
  const post = (room: string, text: string, data?: string) => once.start(room, text, data ? [{ name: "a.png", data }] : [], () => `c${++n}`);
  expect([post("r1", "go"), post("r1", "go"), post("r2", "go"), post("r1", "go")]).toEqual(["c1", "c1", "c2", "c1"]);
  // another text or picture is another post
  expect([post("r1", "go on"), post("r1", "go on", "AA"), post("r1", "go on", "AB"), post("r1", "go on", "AB")]).toEqual(["c3", "c4", "c5", "c5"]);
  once.done("r1");
  expect([post("r1", "go on", "AB"), post("r2", "go")]).toEqual(["c6", "c2"]);
});

test("a space or line break around a post does not make it another one: sent again after an error it is not posted twice", () => {
  const once = new PostOnce();
  let n = 0;
  const post = (text: string) => once.start("r1", text, [], () => `c${++n}`);
  expect([post("    go()\n"), post("    go()"), post("go()"), post("go(1)")]).toEqual(["c1", "c1", "c1", "c2"]);
});
