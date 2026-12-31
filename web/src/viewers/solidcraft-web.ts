// Embedded self-hosted SolidCraft Web (WASM) controller for the Web UI Mech/CAD pane.
// Communicates strictly same-origin with /solidcraft-web/ over postMessage (zero external solidcraft.io calls).

import { t } from "../i18n";

export interface SolidCraftWebStatus {
  installed: boolean;
  version: string;
  source: string;
  available: boolean;
  size: number;
  from: string;
  folder: string;
  installing: boolean;
  copy?: boolean;
  install?: {
    state: string;
    note: string;
    done: number;
    total: number;
  };
}

export interface SolidCraftWebCallbacks {
  onStage?: (stage: string, detail: string, done: number, total: number) => void;
  onReady?: (loadMs: number, warning: string) => void;
  onSaving?: () => void;
  onSaved?: (path: string, size: number) => void;
  onError?: (op: string, message: string) => void;
}

export { isSolidCraftCad, isImportOnlyStep } from "./files-model";

export class SolidCraftWebEmbed {
  private iframe: HTMLIFrameElement;
  private relPath: string;
  private onMsg: (ev: MessageEvent) => void;
  private destroyed = false;

  constructor(
    stage: HTMLElement,
    threadId: string,
    relPath: string,
    light: boolean,
    readOnly: boolean,
    cbs: SolidCraftWebCallbacks = {},
    // The files the design links and their project paths, staged beside the design.
    links: [string, string][] = []
  ) {
    this.relPath = relPath;

    this.iframe = document.createElement("iframe");
    this.iframe.className = "bp-sc-frame";
    this.iframe.setAttribute("data-testid", "solidcraft-web-frame");
    this.iframe.setAttribute("title", t("solidcraft.web.open", "SolidCraft Web"));
    // Trust boundary: same-origin iframe executes pinned, SHA-256-verified self-hosted WASM under strict CSP
    // (zero external solidcraft.io requests, no sw.js) and shares the paired session to read/save via hub endpoints.
    this.iframe.setAttribute("sandbox", "allow-scripts allow-same-origin allow-downloads");
    const q = new URLSearchParams({
      thread: threadId,
      path: relPath,
      theme: light ? "light" : "dark",
    });
    if (readOnly) q.set("readonly", "1");
    if (links.length) q.set("links", JSON.stringify(links.slice(0, 200)));
    this.iframe.src = `/solidcraft-web/?${q.toString()}`;
    stage.replaceChildren(this.iframe);

    this.onMsg = (ev: MessageEvent) => {
      if (this.destroyed) return;
      if (ev.origin !== window.location.origin) return;
      if (ev.source !== this.iframe.contentWindow) return;
      const d = ev.data as Record<string, unknown> | null;
      if (!d || typeof d !== "object") return;
      switch (d.type) {
        case "bp:solidcraft:stage":
          cbs.onStage?.(
            typeof d.stage === "string" ? d.stage : "",
            typeof d.detail === "string" ? d.detail : "",
            typeof d.done === "number" ? d.done : 0,
            typeof d.total === "number" ? d.total : 0
          );
          break;
        case "bp:solidcraft:ready":
          cbs.onReady?.(typeof d.loadMs === "number" ? d.loadMs : 0, typeof d.warning === "string" ? d.warning : "");
          break;
        case "bp:solidcraft:saving":
          cbs.onSaving?.();
          break;
        case "bp:solidcraft:saved":
          cbs.onSaved?.(
            typeof d.path === "string" ? d.path : this.relPath,
            typeof d.size === "number" ? d.size : 0
          );
          break;
        case "bp:solidcraft:error":
          cbs.onError?.(
            typeof d.op === "string" ? d.op : "error",
            typeof d.error === "string" ? d.error : "SolidCraft Web error"
          );
          break;
      }
    };
    window.addEventListener("message", this.onMsg);
  }

  private post(msg: Record<string, unknown>): void {
    if (this.destroyed || !this.iframe.contentWindow) return;
    this.iframe.contentWindow.postMessage(msg, window.location.origin);
  }

  /** Switch the warm SolidCraft Web iframe to another CAD document without destroying the WASM engine. */
  open(threadId: string, relPath: string, readOnly: boolean, links: [string, string][] = []): void {
    if (this.destroyed) return;
    this.relPath = relPath;
    this.post({
      type: "bp:solidcraft:open",
      thread: threadId,
      path: relPath,
      readonly: readOnly,
      links: links.slice(0, 200),
    });
  }

  save(): void {
    this.post({ type: "bp:solidcraft:save" });
  }

  fit(): void {
    this.post({ type: "bp:solidcraft:fit" });
  }

  setTheme(light: boolean): void {
    this.post({ type: "bp:solidcraft:theme", light });
  }

  destroy(): void {
    if (this.destroyed) return;
    this.destroyed = true;
    window.removeEventListener("message", this.onMsg);
    this.iframe.src = "about:blank";
    this.iframe.remove();
  }
}
