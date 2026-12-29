/** How long the caret blinks after the last key, press or return to the terminal: the desktop's text boxes rest after the same time. */
export const CARET_RESTS_AFTER = 10_000;
const WAKES = ["keydown", "pointerdown", "paste", "compositionstart", "focusin"] as const;

/**
 * A terminal left alone shows a steady caret (class `bp-caret-rest`). xterm blinks with a CSS animation, and while one runs the browser
 * styles the page again for every frame of the screen. What a program prints does not wake it: only the person does.
 * Answers how to stop.
 */
export function restCaret(host: HTMLElement, after = CARET_RESTS_AFTER): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const wake = (): void => {
    clearTimeout(timer);
    host.classList.remove("bp-caret-rest");
    timer = setTimeout(() => host.classList.add("bp-caret-rest"), after);
  };
  for (const e of WAKES) host.addEventListener(e, wake, true);
  wake();
  return () => {
    clearTimeout(timer);
    for (const e of WAKES) host.removeEventListener(e, wake, true);
  };
}
