// Settings modal and its sub-pages (Accounts, Sandbox settings, Machine setup, Fleet update, Notifications,
// Permissions grants, Timezone dropdown) live in their own lazy chunk (/assets/settings.js), prefetched after
// the first picture is up and idle so opening Settings waits for nothing while keeping cold start lean.
import { closeOutside } from "./backdrop";
import { trapDialog } from "./dom";
import type { SettingsCallbacks, SettingsModal } from "./settings";
import type { AccountsPanel } from "./accounts";
import type { FleetUpdateSnapshot } from "./fleet-update";
import { t } from "./i18n";
import { assetUrl } from "./asset-url";

export interface SettingsChunkModule {
  SettingsModal: typeof SettingsModal;
  AccountsPanel: typeof AccountsPanel;
}

export type SettingsChunkLoader = (attempt: number) => Promise<SettingsChunkModule>;

export interface SettingsLazyHub {
  getState: () => string;
  onState: (fn: (state: string) => void) => () => void;
}

type PendingOpen =
  | { kind: "open"; page?: string; target?: string }
  | { kind: "account"; profile: string }
  | { kind: "accounts" };

let attempts = 0;
let loaded: Promise<SettingsChunkModule> | null = null;

/** Each try has a name of its own (the part after # is not sent): a browser may keep a failed import and answer it from memory. */
const fetchChunk: SettingsChunkLoader = (attempt) =>
  import(/* @vite-ignore */ assetUrl("settings.js", attempt ? String(attempt) : ""));

function loadSettingsChunk(load: SettingsChunkLoader): Promise<SettingsChunkModule> {
  if (!loaded) {
    const p = load(attempts++);
    loaded = p;
    p.catch(() => { if (loaded === p) loaded = null; });
  }
  return loaded;
}

export class LazySettingsModal {
  private modal: SettingsModal | null = null;
  private mod: SettingsChunkModule | null = null;
  private pendingOpen: PendingOpen | null = null;
  private lastFleetUpdate: FleetUpdateSnapshot | null = null;
  private state: "" | "loading" | "failed" = "";
  /** The chunk came but does not fit this page (it wants a name app.js does not give): the hub was updated since the page was loaded. */
  private mismatch = false;
  private backdrop: HTMLElement | null = null;
  private releaseTrap: (() => void) | null = null;
  private loading = false;

  constructor(
    private root: HTMLElement,
    private cb: SettingsCallbacks,
    private hub: SettingsLazyHub,
    private load: SettingsChunkLoader = fetchChunk,
  ) {
    this.hub.onState((s) => {
      if (this.state !== "failed" || this.mismatch) return;
      if (s === "connected" && this.pendingOpen) void this.start(true);
      else this.drawPlaceholder();
    });
  }

  /** Asking again can't help, or did not although the hub answers: only a fresh page can. */
  private mustReload(): boolean {
    return this.mismatch || (this.hub.getState() === "connected" && (typeof navigator === "undefined" || navigator.onLine !== false));
  }

  private hidePlaceholder(): void {
    this.releaseTrap?.();
    this.releaseTrap = null;
    if (this.backdrop) {
      this.backdrop.remove();
      this.backdrop = null;
    }
    this.state = "";
  }

  private drawPlaceholder(): void {
    if (!this.state) return;
    const backdrop = this.backdrop ?? document.createElement("div");
    backdrop.className = "bp-modal-backdrop";
    backdrop.setAttribute("data-testid", "settings-modal");
    const panel = document.createElement("div");
    panel.className = "bp-modal bp-settings-modal";
    panel.setAttribute("data-testid", `settings-chunk-${this.state}`);

    const bar = document.createElement("div");
    bar.className = "bp-viewer-bar";
    const close = document.createElement("button");
    close.type = "button";
    close.className = "icon";
    close.textContent = "×";
    close.setAttribute("aria-label", t("common.close", "Close"));
    close.addEventListener("click", () => this.close());
    bar.append(document.createElement("span"), close);

    const msg = document.createElement("div");
    msg.className = "bp-dim bp-viewer-msg";
    msg.setAttribute("role", "status");
    const reload = this.state === "failed" && this.mustReload();
    msg.textContent = this.state === "loading"
      ? t("viewer.loading", "Loading…")
      : reload
        ? t("viewer.reload.page", "This part of the page did not load. Reload the page to use it.")
        : t("gpui.acct.the.hub.is.not.reachable", "The hub is not reachable. Try again.");
    if (this.state === "failed") {
      const retry = document.createElement("button");
      retry.type = "button";
      retry.className = "bp-v-btn is-primary";
      retry.textContent = reload ? t("common.reload", "Reload") : t("tools.retry", "Retry");
      retry.addEventListener("click", () => {
        if (reload && this.mustReload()) location.reload();
        else void this.start(true);
      });
      msg.append(document.createElement("br"), retry);
    }

    panel.replaceChildren(bar, msg);
    backdrop.replaceChildren(panel);
    if (!this.backdrop) {
      closeOutside(backdrop, () => this.close());
      this.backdrop = backdrop;
      this.root.append(backdrop);
      this.releaseTrap = trapDialog(panel, { onEscape: () => this.close(), label: t("palette.settings", "Settings") });
    }
  }

  private ensureModal(mod: SettingsChunkModule): SettingsModal {
    this.mod = mod;
    if (!this.modal) {
      this.modal = new mod.SettingsModal(this.root, this.cb);
      if (this.lastFleetUpdate) {
        this.modal.setFleetUpdate(this.lastFleetUpdate);
      }
    }
    return this.modal;
  }

  private async runPending(modal: SettingsModal, req: PendingOpen): Promise<void> {
    if (req.kind === "open") await modal.open(req.page, req.target);
    else if (req.kind === "account") await modal.openAccount(req.profile);
    else await modal.openToAccounts();
  }

  private async start(interactive: boolean): Promise<void> {
    if (this.modal) {
      const req = this.pendingOpen;
      this.pendingOpen = null;
      this.hidePlaceholder();
      if (req) await this.runPending(this.modal, req);
      return;
    }
    if (interactive) {
      this.state = "loading";
      this.drawPlaceholder();
    }
    if (this.loading) return;
    this.loading = true;
    try {
      const mod = await loadSettingsChunk(this.load);
      this.loading = false;
      const modal = this.ensureModal(mod);
      const req = this.pendingOpen;
      this.pendingOpen = null;
      this.hidePlaceholder();
      if (req) await this.runPending(modal, req);
    } catch (e) {
      this.loading = false;
      this.mismatch = e instanceof SyntaxError;
      if (this.pendingOpen) {
        this.state = "failed";
        this.drawPlaceholder();
      }
    }
  }

  /** Fetch the chunk quietly in the background once the page is idle. */
  public prefetch(): void {
    if (this.modal || this.loading || this.mismatch) return;
    if (typeof navigator !== "undefined" && navigator.onLine === false) return;
    void this.start(false);
  }

  public async loadAccountsPanel(): Promise<typeof AccountsPanel> {
    if (this.mod) return this.mod.AccountsPanel;
    const mod = await loadSettingsChunk(this.load);
    this.mod = mod;
    return mod.AccountsPanel;
  }

  /**
   * Mount AccountsPanel into an onboarding step host. Shows loading while the chunk fetches,
   * and shows the same Retry / Reload message as Settings if the chunk cannot be fetched.
   */
  public mountAccountsPanel(
    host: HTMLElement,
    opts: ConstructorParameters<typeof AccountsPanel>[0],
    isActive: () => boolean,
    onMounted?: (panel: AccountsPanel) => void,
  ): void {
    const attempt = () => {
      if (!isActive()) return;
      if (this.mod) {
        const panel = new this.mod.AccountsPanel(opts);
        host.replaceChildren(panel.root);
        onMounted?.(panel);
        void panel.load();
        return;
      }
      const loadingEl = document.createElement("div");
      loadingEl.className = "bp-dim bp-viewer-msg";
      loadingEl.setAttribute("role", "status");
      loadingEl.setAttribute("data-testid", "ob-accounts-loading");
      loadingEl.textContent = t("viewer.loading", "Loading…");
      host.replaceChildren(loadingEl);
      loadSettingsChunk(this.load).then((mod) => {
        this.mod = mod;
        if (!isActive()) return;
        const panel = new mod.AccountsPanel(opts);
        host.replaceChildren(panel.root);
        onMounted?.(panel);
        void panel.load();
      }, (e) => {
        this.mismatch = e instanceof SyntaxError;
        if (!isActive()) return;
        const msg = document.createElement("div");
        msg.className = "bp-dim bp-viewer-msg";
        msg.setAttribute("role", "status");
        msg.setAttribute("data-testid", "ob-accounts-failed");
        const reload = this.mustReload();
        msg.textContent = reload
          ? t("viewer.reload.page", "This part of the page did not load. Reload the page to use it.")
          : t("gpui.acct.the.hub.is.not.reachable", "The hub is not reachable. Try again.");
        const retry = document.createElement("button");
        retry.type = "button";
        retry.className = "bp-v-btn is-primary";
        retry.textContent = reload ? t("common.reload", "Reload") : t("tools.retry", "Retry");
        retry.addEventListener("click", () => {
          if (reload && this.mustReload()) location.reload();
          else attempt();
        });
        msg.append(document.createElement("br"), retry);
        host.replaceChildren(msg);
      });
    };
    attempt();
  }

  public async open(page?: string, target?: string): Promise<void> {
    if (this.modal) { await this.modal.open(page, target); return; }
    this.pendingOpen = { kind: "open", page, target };
    await this.start(true);
  }

  public async openAccount(profile: string): Promise<void> {
    if (this.modal) { await this.modal.openAccount(profile); return; }
    this.pendingOpen = { kind: "account", profile };
    await this.start(true);
  }

  public async openToAccounts(): Promise<void> {
    if (this.modal) { await this.modal.openToAccounts(); return; }
    this.pendingOpen = { kind: "accounts" };
    await this.start(true);
  }

  public close(): void {
    this.pendingOpen = null;
    this.hidePlaceholder();
    this.modal?.close();
  }

  public isOpen(): boolean {
    return this.state !== "" || Boolean(this.modal?.isOpen());
  }

  public handleEscape(): void {
    if (this.state !== "") {
      this.close();
      return;
    }
    this.modal?.handleEscape();
  }

  public async refresh(): Promise<void> {
    if (this.modal) await this.modal.refresh();
  }

  public refreshLocale(): void {
    if (this.state !== "") this.drawPlaceholder();
    this.modal?.refreshLocale();
  }

  public resetMachineSetup(): void {
    this.modal?.resetMachineSetup();
  }

  public refreshMcpIfOpen(): void {
    this.modal?.refreshMcpIfOpen();
  }

  public setFleetUpdate(state: FleetUpdateSnapshot): void {
    this.lastFleetUpdate = state;
    this.modal?.setFleetUpdate(state);
  }
}
