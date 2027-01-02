import { onLocaleChange } from "../i18n";

/** Labels that follow the language while their view stays open: each `set` runs now and again when the language changes, until `stop`.
 * `after`: once all are set again (their widths are others). */
export function labels(after = () => {}): { set(label: () => void): void; stop(): void } {
  const all: (() => void)[] = [];
  return {
    set(label) { all.push(label); label(); },
    stop: onLocaleChange(() => { for (const label of all) label(); after(); }),
  };
}
