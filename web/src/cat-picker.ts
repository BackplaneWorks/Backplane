// The uberbot's cat with its name and its colours: setup's last step (onboard.ts) and Create Uberbot in the app draw this one control.
// The row is the hub's (`cat_row`, native/host/src/present/onboard_uber.rs); the cat is the one the sidebar draws.
import { closeOutside } from "./backdrop";
import { isImeEvent, trapDialog } from "./dom";
import { t, trs } from "./i18n";
import type { OnboardRow } from "./onboard";
import { makeCatSprite } from "./sidebar";

export interface CatPickerCallbacks {
  onAction: (action: string, value: string) => void;
  onFieldChange: (name: string, text: string) => void;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls = "", text = ""): HTMLElementTagNameMap[K] {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text) n.textContent = text;
  return n;
}

/** The control. A colour pressed is on the cat at once; the press then goes out as the row's `act`, `color` and the hex ("" for the cat's own). */
export function catPicker(r: OnboardRow, cb: CatPickerCallbacks, submit: () => void): HTMLElement {
  const wrap = el("div", "bp-cat-pick");
  wrap.setAttribute("data-testid", "ob-cat");
  const stage = el("div", "bp-cat-pick-stage");
  stage.setAttribute("data-testid", "ob-cat-preview");
  const side = el("div", "bp-cat-pick-side");
  const field = r.fields?.[0];
  if (field) {
    const inp = el("input", "bp-input bp-ob-input-full");
    inp.type = "text";
    inp.setAttribute("data-field", field.name);
    inp.setAttribute("aria-label", t("bots.name.uber", "Name your uberbot"));
    inp.placeholder = trs(field.hint);
    inp.value = field.value ?? "";
    inp.autocomplete = "off";
    inp.spellcheck = false;
    inp.addEventListener("input", () => cb.onFieldChange(field.name, inp.value));
    inp.addEventListener("keydown", (ev) => {
      if (ev.key !== "Enter" || isImeEvent(ev)) return;
      ev.preventDefault();
      submit();
    });
    side.append(inp);
  }
  const row = el("div", "bp-cat-pick-colors");
  row.setAttribute("role", "group");
  row.setAttribute("aria-label", trs("Colour"));
  const custom = el("input", "bp-cat-pick-custom");
  custom.type = "color";
  const buttons: Array<[string, HTMLElement]> = [];
  const show = (color: string): void => {
    stage.replaceChildren(makeCatSprite(96, { name: field?.value ?? "", color, uber: true, mood: "idle" }));
    stage.setAttribute("data-color", color);
    for (const [c, b] of buttons) b.setAttribute("aria-pressed", String(c === color));
    const own = color !== "" && !buttons.some(([c]) => c === color);
    custom.setAttribute("data-on", String(own));
    custom.value = own ? color : "#8fa8ff";
  };
  const pick = (color: string): void => {
    show(color);
    cb.onAction(r.act ?? "", `color\u001f${color}`);
  };
  for (const p of [{ name: r.words?.own ?? "", color: "" }, ...(r.presets ?? [])]) {
    const b = el("button", p.color ? "bp-cat-pick-color" : "bp-ob-btn bp-ob-btn-sm", p.color ? "" : trs(p.name));
    b.type = "button";
    b.setAttribute("data-testid", `ob-cat-color-${p.color.slice(1) || "own"}`);
    b.setAttribute("aria-label", trs(p.name));
    b.title = trs(p.name);
    if (p.color) b.style.backgroundColor = p.color;
    b.addEventListener("click", () => pick(p.color));
    buttons.push([p.color, b]);
    row.append(b);
  }
  custom.setAttribute("data-testid", "ob-cat-custom");
  custom.setAttribute("aria-label", trs(r.words?.custom ?? "Custom"));
  custom.title = trs(r.words?.custom ?? "Custom");
  custom.addEventListener("change", () => pick(custom.value));
  row.append(custom);
  side.append(row);
  wrap.append(stage, side);
  show(r.color ?? "");
  return wrap;
}

/** Create Uberbot: the same control in a window of its own. `create` throws the hub's words when it refuses. */
export function openUberbotDialog(root: HTMLElement, presets: OnboardRow["presets"], create: (name: string, color: string) => Promise<void>): void {
  const back = el("div", "bp-modal-backdrop");
  back.setAttribute("data-testid", "uberbot-modal");
  const box = el("div", "bp-modal");
  box.setAttribute("role", "dialog");
  box.setAttribute("aria-modal", "true");
  const title = t("bots.uber.create", "Create Uberbot");
  box.setAttribute("aria-label", title);
  const head = el("div", "bp-modal-head");
  head.append(el("h2", "", title));
  let name = "";
  let color = "";
  const err = el("div", "bp-move-err");
  err.setAttribute("role", "alert");
  const cancel = el("button", "bp-ob-btn", trs("Cancel"));
  const go = el("button", "bp-ob-btn is-primary", trs("Create"));
  cancel.type = go.type = "button";
  go.setAttribute("data-testid", "uberbot-create");
  let releaseTrap: (() => void) | null = null;
  const close = (): void => { releaseTrap?.(); releaseTrap = null; back.remove(); };
  const send = (): void => {
    if (go.disabled) return;
    go.disabled = true;
    err.textContent = "";
    create(name.trim(), color).then(close, (e: unknown) => {
      err.textContent = trs(e instanceof Error ? e.message : String(e));
      go.disabled = false;
    });
  };
  const pick = catPicker(
    { label: "", fields: [{ name: "name", hint: "Assistant" }], presets, words: { own: "Its own", custom: "Custom" } },
    { onAction: (_, v) => { color = v.slice(v.indexOf("\u001f") + 1); }, onFieldChange: (_, v) => { name = v; err.textContent = ""; } },
    send,
  );
  const foot = el("div", "bp-cat-pick-foot");
  foot.append(cancel, go);
  const body = el("div", "bp-modal-body");
  body.append(pick, err, foot);
  box.append(head, body);
  back.append(box);
  cancel.addEventListener("click", close);
  go.addEventListener("click", send);
  closeOutside(back, close);
  root.append(back);
  releaseTrap = trapDialog(box, { initialFocus: pick.querySelector("input"), onEscape: close, keepTextFocus: true });
}
