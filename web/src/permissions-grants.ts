// Settings -> Permissions personal grants list (`approval.grants.get` / `approval.grants.revoke`)
// with two-press Revoke confirmation and clean empty state.

import { formatArgValue } from "./bot-tasks";
import { getLocale } from "./i18n";

export interface PersonalApprovalGrantView {
  id: string;
  tool: string;
  scope: "once" | "session" | "until_time" | "this_project" | string;
  thread: string;
  thread_title?: string | null;
  project_id?: string | null;
  project_name?: string | null;
  status: "active" | "expired" | "revoked";
  created_at_ms: number;
  expires_at_ms?: number | null;
  until_revoked: boolean;
  revoked_at_ms?: number | null;
}

/** A grant row as `approval.grants.get` / `approval.grants.revoke` answer it (Settings › Permissions). */
export type ApprovalGrantRow = PersonalApprovalGrantView;

export interface PermissionsGrantsCallbacks {
  onRevoke: (grantId: string) => void | Promise<void>;
  busyId?: string | null;
}

interface PermStrings {
  empty: string;
  revoke: string;
  confirmRevoke: string;
  cancel: string;
  active: string;
  expired: string;
  revoked: string;
  untilRevoked: string;
  expiresPrefix: string;
  expiredPrefix: string;
  revokedPrefix: string;
  grantedPrefix: string;
  onProject: (name: string) => string;
}

function stringsForLocale(locale = getLocale()): PermStrings {
  if (locale === "ja") {
    return {
      empty: "保存された権限はありません。",
      revoke: "取り消す",
      confirmRevoke: "取り消す: もう一度押す",
      cancel: "キャンセル",
      active: "有効",
      expired: "期限切れ",
      revoked: "取消済み",
      untilRevoked: "取り消すまで有効",
      expiresPrefix: "期限",
      expiredPrefix: "期限切れ",
      revokedPrefix: "取消日時",
      grantedPrefix: "許可日時",
      onProject: (name) => `${name}`,
    };
  }
  if (locale === "es") {
    return {
      empty: "No hay permisos guardados.",
      revoke: "Revocar",
      confirmRevoke: "Revocar: pulsa de nuevo",
      cancel: "Cancelar",
      active: "activo",
      expired: "caducado",
      revoked: "revocado",
      untilRevoked: "Hasta revocar",
      expiresPrefix: "Caduca",
      expiredPrefix: "Caducó",
      revokedPrefix: "Revocado",
      grantedPrefix: "Concedido",
      onProject: (name) => `en ${name}`,
    };
  }
  return {
    empty: "No saved permissions.",
    revoke: "Revoke",
    confirmRevoke: "Revoke: press again",
    cancel: "Cancel",
    active: "active",
    expired: "expired",
    revoked: "revoked",
    untilRevoked: "Until revoked",
    expiresPrefix: "Expires",
    expiredPrefix: "Expired",
    revokedPrefix: "Revoked",
    grantedPrefix: "Granted",
    onProject: (name) => `in ${name}`,
  };
}

/** Render the Settings -> Permissions grants list with two-press Revoke confirmation. */
export function renderPermissionsGrants(
  grants: PersonalApprovalGrantView[],
  cb: PermissionsGrantsCallbacks,
  initialConfirmId: string | null = null,
): HTMLElement {
  const locale = getLocale();
  const str = stringsForLocale(locale);
  const root = document.createElement("div");
  root.className = "bp-grants-list";

  if (grants.length === 0) {
    const empty = document.createElement("div");
    empty.className = "bp-grants-empty";
    empty.textContent = str.empty;
    root.appendChild(empty);
    return root;
  }

  let confirmingId: string | null = initialConfirmId;

  const paint = () => {
    root.innerHTML = "";
    for (const grant of grants) {
      const inactive = grant.status !== "active";
      const row = document.createElement("div");
      row.className = `bp-grant-row${inactive ? " bp-muted" : ""}`;
      row.dataset.status = grant.status;

      const head = document.createElement("div");
      head.className = "bp-grant-head";

      const main = document.createElement("div");
      main.className = "bp-grant-main";

      const toolEl = document.createElement("span");
      toolEl.className = "bp-grant-tool";
      const loc = getLocale();
      const th = (grant.thread_title || "").trim();
      const proj = (grant.project_name || "").trim();
      if (grant.scope === "this_project") {
        const p = proj || (loc === "ja" ? "このプロジェクト" : loc === "es" ? "este proyecto" : "this project");
        toolEl.textContent =
          loc === "ja"
            ? `${p} の ${grant.tool} をすべて許可`
            : loc === "es"
              ? `Todo ${grant.tool} en ${p}`
              : `All ${grant.tool} in ${p}`;
      } else if (th && proj) {
        toolEl.textContent =
          loc === "ja"
            ? `スレッド「${th}」(${proj}) の ${grant.tool} をすべて許可`
            : loc === "es"
              ? `Todo ${grant.tool} en el hilo ${th} (${proj})`
              : `All ${grant.tool} in thread ${th} (${proj})`;
      } else if (th) {
        toolEl.textContent =
          loc === "ja"
            ? `スレッド「${th}」の ${grant.tool} をすべて許可`
            : loc === "es"
              ? `Todo ${grant.tool} en el hilo ${th}`
              : `All ${grant.tool} in thread ${th}`;
      } else if (proj) {
        toolEl.textContent =
          loc === "ja"
            ? `このスレッド (${proj}) の ${grant.tool} をすべて許可`
            : loc === "es"
              ? `Todo ${grant.tool} en este hilo (${proj})`
              : `All ${grant.tool} in this thread (${proj})`;
      } else {
        toolEl.textContent =
          loc === "ja"
            ? `このスレッドの ${grant.tool} をすべて許可`
            : loc === "es"
              ? `Todo ${grant.tool} en este hilo`
              : `All ${grant.tool} in this thread`;
      }
      main.appendChild(toolEl);

      const tag = document.createElement("span");
      tag.className = `bp-tag bp-tag-${grant.status}`;
      tag.textContent =
        grant.status === "active"
          ? str.active
          : grant.status === "expired"
            ? str.expired
            : str.revoked;
      main.appendChild(tag);
      head.appendChild(main);

      if (grant.status === "active") {
        const actWrap = document.createElement("div");
        actWrap.className = "bp-grant-actions";
        if (confirmingId === grant.id) {
          const confirmBtn = document.createElement("button");
          confirmBtn.type = "button";
          confirmBtn.className = "bp-btn bp-btn-danger";
          confirmBtn.textContent = str.confirmRevoke;
          confirmBtn.disabled = cb.busyId === grant.id;
          confirmBtn.addEventListener("click", () => {
            confirmingId = null;
            void cb.onRevoke(grant.id);
          });
          const cancelBtn = document.createElement("button");
          cancelBtn.type = "button";
          cancelBtn.className = "bp-btn";
          cancelBtn.textContent = str.cancel;
          cancelBtn.addEventListener("click", () => {
            confirmingId = null;
            paint();
          });
          actWrap.appendChild(confirmBtn);
          actWrap.appendChild(cancelBtn);
        } else {
          const revBtn = document.createElement("button");
          revBtn.type = "button";
          revBtn.className = "bp-btn bp-btn-danger";
          revBtn.textContent = str.revoke;
          revBtn.disabled = cb.busyId === grant.id;
          revBtn.addEventListener("click", () => {
            confirmingId = grant.id;
            paint();
          });
          actWrap.appendChild(revBtn);
        }
        head.appendChild(actWrap);
      }

      row.appendChild(head);

      const meta = document.createElement("div");
      meta.className = "bp-grant-meta";
      const grantedAt = formatArgValue({ k: "at", v: grant.created_at_ms, as: "datetime" }, locale);
      if (grant.status === "revoked") {
        const revAt = grant.revoked_at_ms
          ? formatArgValue({ k: "rev", v: grant.revoked_at_ms, as: "datetime" }, locale)
          : "";
        meta.textContent = revAt
          ? `${str.grantedPrefix} ${grantedAt} · ${str.revokedPrefix} ${revAt}`
          : `${str.grantedPrefix} ${grantedAt} · ${str.revoked}`;
      } else if (grant.status === "expired") {
        const expAt = grant.expires_at_ms
          ? formatArgValue({ k: "exp", v: grant.expires_at_ms, as: "datetime" }, locale)
          : "";
        meta.textContent = expAt
          ? `${str.grantedPrefix} ${grantedAt} · ${str.expiredPrefix} ${expAt}`
          : `${str.grantedPrefix} ${grantedAt} · ${str.expired}`;
      } else if (grant.until_revoked || !grant.expires_at_ms) {
        meta.textContent = `${str.grantedPrefix} ${grantedAt} · ${str.untilRevoked}`;
      } else {
        const expAt = formatArgValue({ k: "exp", v: grant.expires_at_ms, as: "datetime" }, locale);
        meta.textContent = `${str.grantedPrefix} ${grantedAt} · ${str.expiresPrefix} ${expAt}`;
      }

      row.appendChild(meta);
      root.appendChild(row);
    }
  };

  paint();
  return root;
}
