import { expect, test } from "bun:test";
import { PressOnce } from "../src/press-once";

test("a double press starts its work once; another one, and a press later on, start theirs", async () => {
  const once = new PressOnce(20);
  const ran: string[] = [];
  let end = () => {};
  const slow = once.run("p1", () => { ran.push("p1"); return new Promise((r) => { end = r; }); });
  await once.run("p1", async () => { ran.push("again"); });
  await once.run("p2", async () => { ran.push("p2"); });
  end();
  await slow;
  await once.run("p1", async () => { ran.push("right behind"); });
  expect(ran).toEqual(["p1", "p2"]);
  await Bun.sleep(40);
  // one that failed does not lock the button either
  await once.run("p1", async () => { throw new Error("no line"); }).catch(() => {});
  await Bun.sleep(40);
  await once.run("p1", async () => { ran.push("later"); });
  expect(ran).toEqual(["p1", "p2", "later"]);
});
