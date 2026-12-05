// Second-machine Needs-you prompt + remote-tool refusal notice (present/prompts.rs, net/rpc.rs).
// On browsers where `prompt.second_machine.act` is Denied by webpolicy, renders read-only with a calm
// line saying where to decide (computer or phone) and zero dead buttons. Never shows `target_mid`.
import { formatKeyedLine, type KeyedArg } from "./delivery-ladder";
import { getLocale } from "./i18n";

export interface PromptAction {
  id: string;
  label_key: string;
}

export interface SecondMachinePromptView {
  label_key: string;
  settings_hint_key?: string;
  args: KeyedArg[];
  target_mid: string;
  allowed_actions: PromptAction[];
  revision?: string;
}

export interface BotToolsRefusalView {
  reason_code?: string;
  label_key: string;
  args: KeyedArg[];
  prompt?: SecondMachinePromptView;
}

export interface SecondMachinePromptState {
  text: string;
  settingsHint: string | null;
  buttons: Array<{ id: string; label: string; primary: boolean }>;
  readOnly: boolean;
  readOnlyHint: string | null;
}

function browserDecideHint(locale = getLocale()): string {
  if (locale === "ja") return "コンピューターまたはスマートフォンの Backplane で許可・変更できます。";
  if (locale === "es") return "Decide esto en tu computadora o teléfono.";
  return "Decide this on your computer or phone.";
}

/** Pure state projection for the second-machine consent prompt. */
export function secondMachinePromptState(
  p: SecondMachinePromptView | null | undefined,
  readOnly = true,
  locale = getLocale(),
): SecondMachinePromptState | null {
  if (!p || !p.label_key) return null;
  const text = formatKeyedLine(p.label_key, p.args, locale);
  if (!text) return null;
  const settingsHint = p.settings_hint_key ? formatKeyedLine(p.settings_hint_key, [], locale) : null;
  const buttons: Array<{ id: string; label: string; primary: boolean }> = [];
  if (!readOnly) {
    for (const a of p.allowed_actions || []) {
      const label = formatKeyedLine(a.label_key, [], locale);
      if (label) buttons.push({ id: a.id, label, primary: a.id === "allow_tools" });
    }
  }
  return {
    text,
    settingsHint,
    buttons,
    readOnly,
    readOnlyHint: readOnly ? browserDecideHint(locale) : null,
  };
}

/** Pure state projection for a remote-tool refusal (`bot.tools.not.allowed.on.machine`). */
export function botToolsRefusalState(
  refusal: BotToolsRefusalView | null | undefined,
  locale = getLocale(),
): string | null {
  if (!refusal || !refusal.label_key) return null;
  return formatKeyedLine(refusal.label_key, refusal.args, locale);
}

/** Render the second-machine prompt card in Needs-you. */
export function renderSecondMachinePrompt(
  p: SecondMachinePromptView | null | undefined,
  opts: { readOnly?: boolean; onAction?: (mid: string, actionId: string) => void } = {},
): HTMLElement | null {
  const st = secondMachinePromptState(p, opts.readOnly ?? true);
  if (!st || !p) return null;
  const el = document.createElement("div");
  el.className = "bp-second-machine-prompt";
  el.dataset.testid = "second-machine-prompt";
  el.style.display = "flex";
  el.style.flexDirection = "column";
  el.style.gap = "8px";
  el.style.padding = "10px 12px";
  el.style.border = "1px solid var(--line, #2a2f36)";
  el.style.background = "var(--panel, #16191e)";
  el.style.fontSize = "13px";

  const txt = document.createElement("div");
  txt.dataset.testid = "second-machine-text";
  txt.style.color = "var(--text, #e6ebf2)";
  txt.style.whiteSpace = "pre-line";
  txt.style.overflowWrap = "anywhere";
  txt.textContent = st.text;
  el.appendChild(txt);

  if (st.settingsHint) {
    const hint = document.createElement("div");
    hint.dataset.testid = "second-machine-settings-hint";
    hint.style.fontSize = "12px";
    hint.style.color = "var(--dim, #a7b0bd)";
    hint.textContent = st.settingsHint;
    el.appendChild(hint);
  }

  if (st.buttons.length > 0) {
    const bar = document.createElement("div");
    bar.style.display = "flex";
    bar.style.flexWrap = "wrap";
    bar.style.gap = "8px";
    for (const b of st.buttons) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.dataset.testid = `second-machine-act-${b.id}`;
      btn.style.padding = "5px 12px";
      btn.style.border = "1px solid var(--line, #2a2f36)";
      btn.style.background = b.primary ? "var(--accent, #3b82f6)" : "var(--raise, #1f242c)";
      btn.style.color = b.primary ? "var(--on-accent, #ffffff)" : "var(--text, #e6ebf2)";
      btn.style.fontWeight = b.primary ? "600" : "400";
      btn.style.fontSize = "12px";
      btn.style.cursor = "pointer";
      btn.textContent = b.label;
      btn.addEventListener("click", () => opts.onAction?.(p.target_mid, b.id));
      bar.appendChild(btn);
    }
    el.appendChild(bar);
  }

  if (st.readOnlyHint) {
    const ro = document.createElement("div");
    ro.dataset.testid = "second-machine-readonly";
    ro.style.fontSize = "12px";
    ro.style.color = "var(--faint, #808a99)";
    ro.textContent = st.readOnlyHint;
    el.appendChild(ro);
  }
  return el;
}

/** Render the refusal line when a bot tries to run a tool on a machine that is not allowed. */
export function renderBotToolsRefusal(refusal: BotToolsRefusalView | null | undefined): HTMLElement | null {
  const text = botToolsRefusalState(refusal);
  if (!text) return null;
  const el = document.createElement("div");
  el.className = "bp-bot-tools-refusal";
  el.dataset.testid = "bot-tools-refusal";
  el.style.padding = "8px 10px";
  el.style.border = "1px solid var(--bad, #c94a4a)";
  el.style.background = "var(--panel, #16191e)";
  el.style.color = "var(--bad, #e06c6c)";
  el.style.fontSize = "12px";
  el.style.overflowWrap = "anywhere";
  el.textContent = text;
  return el;
}
