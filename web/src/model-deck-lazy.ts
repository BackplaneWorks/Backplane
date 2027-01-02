// The phone's full model picker (model-deck-sheet.ts) is a chunk of its own (/assets/model-deck-sheet.js), fetched when it is first opened.
import { chunk } from "./lazy-chunk";

export const fetchDeck = chunk<typeof import("./model-deck-sheet")>("model-deck-sheet.js");

/** A window as narrow as a phone, or a touch screen up to an unfolded one: the sheet. Any other: the list at the composer. */
export const deckFits = (): boolean => typeof matchMedia === "function" && matchMedia("(max-width: 640px), (pointer: coarse) and (max-width: 960px)").matches;
