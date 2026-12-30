/** A press on what lies around a dialog closes it. Not the second press of a double one that opened the dialog: it lands there because
 *  the dialog has just come up under the pointer. Nor a drag that began in the dialog (its words being selected) and ended outside. */
export function closeOutside(backdrop: HTMLElement, close: () => void): void {
  let within = false;
  backdrop.addEventListener("mousedown", (e) => { within = e.target !== backdrop; });
  backdrop.addEventListener("click", (e) => {
    if (e.target === backdrop && !within && !(e.detail > 1)) close();
  });
}
