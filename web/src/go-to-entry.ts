/** What going to a message needs of the thread on show. */
export interface EntryWay {
  /** Still the thread, and still the message, that was asked for. */
  wanted(): boolean;
  /** Scrolls to the message; false when its row is not held. */
  show(id: string): boolean;
  /** The cursor of the next older page, null at the beginning. */
  cursor(): string | null;
  /** Reads the pages before the cursor, back to the message where the hub can. Waits for a page that is already on its way. */
  older(until: string): Promise<void>;
  /** The whole thread is read and the message is not in it. */
  gone(): void;
}

/** Goes to a message, however far back: a search result, a link to a message, a reply's quote. A page that could not be read ends it (the thread says so). */
export async function goToEntry(id: string, way: EntryWay): Promise<boolean> {
  while (way.wanted()) {
    if (way.show(id)) return true;
    const before = way.cursor();
    if (!before) {
      way.gone();
      return false;
    }
    await way.older(id);
    if (way.wanted() && way.cursor() === before) return way.show(id);
  }
  return false;
}
