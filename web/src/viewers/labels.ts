import { onLocaleChange } from "../i18n";

/** Labels that follow the language while their view stays open: each `set` runs now and again when the language changes, until `stop`. */
export function labels(): { set(label: () => void): void; stop(): void } {
  const all: (() => void)[] = [];
  return {
    set(label) { all.push(label); label(); },
    stop: onLocaleChange(() => { for (const label of all) label(); }),
  };
}
