import { describe, expect, test, beforeEach, afterEach } from "bun:test";
import { Window } from "happy-dom";
import { Sidebar, type BotItem, type RoomItem } from "../src/sidebar";

describe("web sidebar crew delete (bot.delete / room.delete)", () => {
  let win: Window;

  beforeEach(() => {
    win = new Window();
    (globalThis as unknown as { window: Window }).window = win;
    (globalThis as unknown as { document: Document }).document = win.document as unknown as Document;
    (globalThis as unknown as { HTMLElement: typeof HTMLElement }).HTMLElement = win.HTMLElement as unknown as typeof HTMLElement;
    (globalThis as unknown as { MouseEvent: typeof MouseEvent }).MouseEvent = win.MouseEvent as unknown as typeof MouseEvent;
  });

  afterEach(() => {
    win.document.body.innerHTML = "";
  });

  test("right-clicking a deletable bot confirms Delete / Cancel and calls onDeleteBot", async () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const deletedBots: string[] = [];
    const sb = new Sidebar(host, {
      onSelectThread: () => {},
      onNewThread: () => {},
      onSelectBot: () => {},
      onDeleteBot: async (bot) => { deletedBots.push(bot.id); },
    });

    const bots: BotItem[] = [
      { id: "bub", name: "Bub", thread: "t-uber", uber: true, delete: false },
      { id: "b1", name: "helper", thread: "t-b1", delete: true, ask: "Delete helper?" },
      { id: "b2", name: "readonly", thread: "t-b2", delete: false },
    ];
    sb.setData([], [], bots, []);

    // Non-deletable bot does not open a delete menu
    const roTag = host.querySelector('[data-testid="crew-bot-b2"]') as HTMLElement;
    roTag.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    expect(document.querySelector('[data-testid="crew-bot-delete-b2-menu"]')).toBeNull();

    // Deletable bot opens menu -> Cancel leaves it alone
    const b1Tag = host.querySelector('[data-testid="crew-bot-b1"]') as HTMLElement;
    b1Tag.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    const actionBtn = document.querySelector('[data-testid="crew-bot-delete-b1-action"]') as HTMLButtonElement;
    expect(actionBtn).not.toBeNull();
    expect(actionBtn.textContent).toBe("Delete bot");
    actionBtn.click();

    const cancelBtn = document.querySelector('[data-testid="crew-bot-delete-b1-cancel"]') as HTMLButtonElement;
    expect(cancelBtn).not.toBeNull();
    cancelBtn.click();
    expect(document.querySelector('[data-testid="crew-bot-delete-b1-menu"]')).toBeNull();
    expect(deletedBots).toEqual([]);

    // Confirm calls onDeleteBot
    b1Tag.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    (document.querySelector('[data-testid="crew-bot-delete-b1-action"]') as HTMLButtonElement).click();
    (document.querySelector('[data-testid="crew-bot-delete-b1-confirm"]') as HTMLButtonElement).click();
    await new Promise((r) => setTimeout(r, 10));
    expect(deletedBots).toEqual(["b1"]);
    expect(document.querySelector('[data-testid="crew-bot-delete-b1-menu"]')).toBeNull();
  });

  test("right-clicking a deletable room confirms and calls onDeleteRoom", async () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const deletedRooms: string[] = [];
    const sb = new Sidebar(host, {
      onSelectThread: () => {},
      onNewThread: () => {},
      onSelectBot: () => {},
      onSelectRoom: () => {},
      onDeleteRoom: async (room) => { deletedRooms.push(room.id); },
    });

    const rooms: RoomItem[] = [
      { id: "r1", name: "lab", members: 2, delete: true, ask: "Delete #lab?" },
    ];
    sb.setData([], [], [], rooms);

    const chip = host.querySelector('[data-testid="crew-room-r1"]') as HTMLElement;
    chip.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    const actionBtn = document.querySelector('[data-testid="crew-room-delete-r1-action"]') as HTMLButtonElement;
    expect(actionBtn).not.toBeNull();
    expect(actionBtn.textContent).toBe("Delete room");
    actionBtn.click();
    (document.querySelector('[data-testid="crew-room-delete-r1-confirm"]') as HTMLButtonElement).click();
    await new Promise((r) => setTimeout(r, 10));
    expect(deletedRooms).toEqual(["r1"]);
  });
});
