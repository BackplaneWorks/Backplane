// American Embedded Dark & Light KiCad color themes for Web 2D viewers.
// Exact RGB + alpha values derived from `assets/kicad/colors/american-embedded-{dark,light}.json`
// and verified against the vendored JSONs by `bp_kicad_core::ae_theme::tests::cross_client_tables_match_vendored_jsons`.

export interface AePalette {
  readonly boardBg: number;
  readonly boardBgCss: string;
  readonly schBg: number;
  readonly schBgCss: string;
  /** Board layer `[0xRRGGBB, alpha_0_1]` indexed by `board::layer_id` (0..=24). */
  readonly board: readonly (readonly [number, number])[];
  /** Gerber layer `[0xRRGGBB, alpha_0_1]` indexed by `board::layer_id` (0..=24). */
  readonly gerber: readonly (readonly [number, number])[];
  /** Schematic layer `[0xRRGGBB, alpha_0_1]` indexed by `schematic` layer constants (0..=23). */
  readonly sch: readonly (readonly [number, number])[];
  readonly boardFallback: readonly [number, number];
  readonly schFallback: readonly [number, number];
}

const DARK_BOARD: readonly (readonly [number, number])[] = [
  [0x96a0aa, 0 / 255],   // 0  B.Fab
  [0x8fbcbb, 0 / 255],   // 1  B.CrtYd
  [0x8fbcbb, 0 / 255],   // 2  B.Paste
  [0x8fbcbb, 217 / 255], // 3  B.SilkS
  [0x7eb8da, 0 / 255],   // 4  B.Mask
  [0x7eb8da, 191 / 255], // 5  B.Cu
  [0xb48cb4, 179 / 255], // 6  In6.Cu
  [0xc88cc8, 179 / 255], // 7  In5.Cu
  [0x8cc8c8, 179 / 255], // 8  In4.Cu
  [0xa0c8c8, 179 / 255], // 9  In3.Cu
  [0xd4a574, 179 / 255], // 10 In2.Cu
  [0x8fbcbb, 179 / 255], // 11 In1.Cu
  [0xe07a5f, 191 / 255], // 12 F.Cu
  [0x8fbcbb, 191 / 255], // 13 *.Cu
  [0xe07a5f, 0 / 255],   // 14 F.Mask
  [0xdca08c, 0 / 255],   // 15 F.Paste
  [0xdcdcdc, 230 / 255], // 16 F.SilkS
  [0xc8c8c8, 0 / 255],   // 17 F.CrtYd
  [0xdcb4aa, 0 / 255],   // 18 F.Fab
  [0xc8c8c8, 150 / 255], // 19 Dwgs.User
  [0xd4a574, 160 / 255], // 20 Cmts.User
  [0xe07a5f, 180 / 255], // 21 Margin
  [0xc9a57c, 255 / 255], // 22 Edge.Cuts
  [0xc8c8c8, 255 / 255], // 23 via
  [0x1e1e1e, 255 / 255], // 24 hole
];

const DARK_SCH: readonly (readonly [number, number])[] = [
  [0xc9a57c, 255 / 255], // 0  PAGE
  [0x3c4146, 153 / 255], // 1  SHEET_FILL
  [0x323237, 255 / 255], // 2  BODY_FILL
  [0x8fbcbb, 255 / 255], // 3  SHEET
  [0xd4a574, 255 / 255], // 4  GRAPHIC
  [0xd4a574, 255 / 255], // 5  NOTE
  [0xe07a5f, 255 / 255], // 6  BODY
  [0xe07a5f, 255 / 255], // 7  PIN
  [0xc8c8c8, 255 / 255], // 8  PIN_NAME
  [0xe07a5f, 255 / 255], // 9  PIN_NUM
  [0xc8c8c8, 255 / 255], // 10 FIELD
  [0x8fbcbb, 255 / 255], // 11 FIELD_OTHER
  [0x7eb8da, 255 / 255], // 12 BUS
  [0x7eb8da, 255 / 255], // 13 BUS_ENTRY
  [0x8fbcbb, 255 / 255], // 14 WIRE
  [0x99e1ff, 255 / 255], // 15 NC
  [0x8fbcbb, 255 / 255], // 16 JUNCTION
  [0xc8c8c8, 255 / 255], // 17 LABEL
  [0x7eb8da, 255 / 255], // 18 GLOBAL
  [0xd4a574, 255 / 255], // 19 HIER
  [0x7eb8da, 255 / 255], // 20 SHEET_NAME
  [0xd4a574, 255 / 255], // 21 SHEET_FILE
  [0xd4a574, 255 / 255], // 22 SHEET_PIN
  [0xdc090d, 217 / 255], // 23 DNP
];

const LIGHT_BOARD: readonly (readonly [number, number])[] = [
  [0x505a64, 0 / 255],   // 0  B.Fab
  [0x3d7a7a, 0 / 255],   // 1  B.CrtYd
  [0x3d7a7a, 0 / 255],   // 2  B.Paste
  [0x002868, 217 / 255], // 3  B.SilkS
  [0x002868, 0 / 255],   // 4  B.Mask
  [0x002868, 191 / 255], // 5  B.Cu
  [0x785078, 179 / 255], // 6  In6.Cu
  [0x8c508c, 179 / 255], // 7  In5.Cu
  [0x287878, 179 / 255], // 8  In4.Cu
  [0x3c7878, 179 / 255], // 9  In3.Cu
  [0x8b6914, 179 / 255], // 10 In2.Cu
  [0x3d7a7a, 179 / 255], // 11 In1.Cu
  [0xbf0a30, 191 / 255], // 12 F.Cu
  [0x3d7a7a, 191 / 255], // 13 *.Cu
  [0xbf0a30, 0 / 255],   // 14 F.Mask
  [0xb45050, 0 / 255],   // 15 F.Paste
  [0x282828, 230 / 255], // 16 F.SilkS
  [0x3c3c3c, 0 / 255],   // 17 F.CrtYd
  [0xa06464, 0 / 255],   // 18 F.Fab
  [0x3c3c3c, 150 / 255], // 19 Dwgs.User
  [0x8b6914, 160 / 255], // 20 Cmts.User
  [0xbf0a30, 180 / 255], // 21 Margin
  [0x8b6914, 255 / 255], // 22 Edge.Cuts
  [0x3c3c3c, 255 / 255], // 23 via
  [0xf5f5f5, 255 / 255], // 24 hole
];

const LIGHT_SCH: readonly (readonly [number, number])[] = [
  [0x8b6914, 255 / 255], // 0  PAGE
  [0xe1e4e8, 204 / 255], // 1  SHEET_FILL
  [0xebebe6, 255 / 255], // 2  BODY_FILL
  [0x3d7a7a, 255 / 255], // 3  SHEET
  [0x8b6914, 255 / 255], // 4  GRAPHIC
  [0x8b6914, 255 / 255], // 5  NOTE
  [0xbf0a30, 255 / 255], // 6  BODY
  [0xbf0a30, 255 / 255], // 7  PIN
  [0x282828, 255 / 255], // 8  PIN_NAME
  [0xbf0a30, 255 / 255], // 9  PIN_NUM
  [0x282828, 255 / 255], // 10 FIELD
  [0x3d7a7a, 255 / 255], // 11 FIELD_OTHER
  [0x002868, 255 / 255], // 12 BUS
  [0x002868, 255 / 255], // 13 BUS_ENTRY
  [0x3d7a7a, 255 / 255], // 14 WIRE
  [0xbf0a30, 255 / 255], // 15 NC
  [0x3d7a7a, 255 / 255], // 16 JUNCTION
  [0x282828, 255 / 255], // 17 LABEL
  [0x002868, 255 / 255], // 18 GLOBAL
  [0x8b6914, 255 / 255], // 19 HIER
  [0x002868, 255 / 255], // 20 SHEET_NAME
  [0x8b6914, 255 / 255], // 21 SHEET_FILE
  [0x8b6914, 255 / 255], // 22 SHEET_PIN
  [0xdc090d, 217 / 255], // 23 DNP
];

function makeGerber(board: readonly (readonly [number, number])[]): readonly (readonly [number, number])[] {
  const g = board.map((x) => [x[0], x[1]] as [number, number]);
  g[0] = [board[0][0], 120 / 255];
  g[1] = [board[1][0], 110 / 255];
  g[2] = [board[2][0], 179 / 255];
  g[4] = [board[4][0], 166 / 255];
  g[14] = [board[14][0], 166 / 255];
  g[15] = [board[15][0], 179 / 255];
  g[17] = [board[17][0], 110 / 255];
  g[18] = [board[18][0], 120 / 255];
  return g;
}

export const AE_DARK: AePalette = {
  boardBg: 0x1e1e1e,
  boardBgCss: "#1e1e1e",
  schBg: 0x1e1e1e,
  schBgCss: "#1e1e1e",
  board: DARK_BOARD,
  gerber: makeGerber(DARK_BOARD),
  sch: DARK_SCH,
  boardFallback: [0xc8c8c8, 90 / 255],
  schFallback: [0xc8c8c8, 200 / 255],
};

export const AE_LIGHT: AePalette = {
  boardBg: 0xf5f5f5,
  boardBgCss: "#f5f5f5",
  schBg: 0xf5f5f5,
  schBgCss: "#f5f5f5",
  board: LIGHT_BOARD,
  gerber: makeGerber(LIGHT_BOARD),
  sch: LIGHT_SCH,
  boardFallback: [0x3c3c3c, 90 / 255],
  schFallback: [0x282828, 200 / 255],
};

export function aePalette(light: boolean): AePalette {
  return light ? AE_LIGHT : AE_DARK;
}

export function frameKindOf(frameKey: string): number {
  const sep = frameKey.indexOf("|");
  const head = sep >= 0 ? frameKey.slice(0, sep) : frameKey;
  const n = Number.parseInt(head, 10);
  return Number.isFinite(n) ? n : 0;
}

export function aeCanvasBgCss(light: boolean, frameKey: string): string {
  const p = aePalette(light);
  return (frameKindOf(frameKey) & 7) === 1 ? p.schBgCss : p.boardBgCss;
}

export function aeProbeDimCss(light: boolean, frameKey: string): string {
  const p = aePalette(light);
  const c = (frameKindOf(frameKey) & 7) === 1 ? p.schBg : p.boardBg;
  const r = (c >>> 16) & 0xff;
  const g = (c >>> 8) & 0xff;
  const b = c & 0xff;
  return `rgba(${r},${g},${b},0.72)`;
}

export function aeChunkColor(
  light: boolean,
  frameKey: string,
  layer: number,
  chunkRgb: number,
  chunkAlpha: number,
  own: boolean,
): readonly [number, number] {
  const kind = frameKindOf(frameKey);
  const isDiff = kind >= 8;
  const baseKind = kind & 7;
  if (own || (isDiff && layer >= 26 && layer <= 28) || (isDiff && baseKind === 2)) {
    return [chunkRgb, chunkAlpha];
  }
  const p = aePalette(light);
  const entry =
    baseKind === 1
      ? (p.sch[layer] ?? p.schFallback)
      : baseKind === 2
        ? (p.gerber[layer] ?? p.boardFallback)
        : (p.board[layer] ?? p.boardFallback);
  const effAlpha = isDiff ? entry[1] / 3 : entry[1] === 0 && chunkAlpha > 0 ? chunkAlpha : entry[1];
  return [entry[0], effAlpha];
}

export function aeLayerSwatchRgb(light: boolean, frameKey: string, layer: number, fallback: number): number {
  const baseKind = frameKindOf(frameKey) & 7;
  const p = aePalette(light);
  const entry = baseKind === 1 ? p.sch[layer] : baseKind === 2 ? p.gerber[layer] : p.board[layer];
  return entry ? entry[0] : fallback;
}
