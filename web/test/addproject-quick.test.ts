import { expect, mock, test } from "bun:test";
import type { AddProjectHost, CloneRepo } from "../src/addproject";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
const { AddProjectDialog } = await import("../src/addproject");

const suggestion = { name: "example/widget", value: "https://alex@github.com/example/widget.git" };

function fixture() {
  const calls: unknown[] = [];
  const host = {
    hub: {
      async rpc(method: string, args: { id: string }) {
        calls.push({ method, args });
        return { id: args.id, state: "running" };
      },
    },
  };
  // Exercise the dialog's request handling without mounting the browser DOM.
  const dialog = new AddProjectDialog({} as HTMLElement, host as unknown as AddProjectHost) as unknown as {
    startClone(suggestion: CloneRepo): Promise<void>;
    firstText: string;
    nameTouched: boolean;
    userParent: string;
    dest: { parent: string; folder: string };
  };
  return { dialog, calls };
}

test("quick clone keeps the selected GitHub account and ignores a stale destination", async () => {
  const { dialog, calls } = fixture();
  dialog.dest = { parent: "/old", folder: "previous" };
  await Promise.all([dialog.startClone(suggestion), dialog.startClone(suggestion)]);
  expect(calls).toEqual([{
    method: "clone.start",
    args: { id: expect.any(String), repo: suggestion.value, parent: "", name: "", thread: true, text: "" },
  }]);
});

test("quick clone never sends a pending prompt or overrides an edited destination", async () => {
  for (const edit of [{ firstText: "pending" }, { userParent: "/chosen" }, { nameTouched: true }]) {
    const { dialog, calls } = fixture();
    Object.assign(dialog, edit);
    await dialog.startClone(suggestion);
    expect(calls).toHaveLength(0);
  }
});
