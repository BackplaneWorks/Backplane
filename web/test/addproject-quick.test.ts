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

test("quick clone never sends a pending prompt or overrides an edited destination", async () => {
  for (const edit of [{ firstText: "pending" }, { userParent: "/chosen" }, { nameTouched: true }]) {
    const { dialog, calls } = fixture();
    Object.assign(dialog, edit);
    await dialog.startClone(suggestion);
    expect(calls).toHaveLength(0);
  }
});

test("moving a folder preserves the project and returns the hub warning", async () => {
  const calls: unknown[] = [];
  const dialog = new AddProjectDialog({} as HTMLElement, {
    hub: { async rpc(method: string, args: unknown) {
      calls.push({method, args});
      return {warning: "Repair thread A", unrepaired: ["t1"]};
    } },
  } as unknown as AddProjectHost) as unknown as {
    moveFolder(project: string, path: string): Promise<string>;
  };
  expect(await dialog.moveFolder("p7", "/new place")).toBe("Repair thread A");
  expect(calls).toEqual([{method:"project.move", args:{project:"p7", path:"/new place"}}]);
});
