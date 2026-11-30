// Searchable IANA Time zone dropdown (pure ranking/formatting model + DOM widget).
// Matches Desktop GPUI's screens/dropdown.rs and host present/tz.rs behavior.

export interface TzOption {
  value: string;
  label: string;
  offset: string;
  abbr: string;
}

export interface TzDropdownProps {
  id?: string;
  current: string;
  currentLabel?: string;
  placeholder?: string;
  options: readonly TzOption[];
  onSelect: (zone: string) => void;
}

const FALLBACK_ZONES: readonly string[] = [
  "UTC",
  "America/Los_Angeles",
  "America/Denver",
  "America/Chicago",
  "America/New_York",
  "America/Sao_Paulo",
  "Europe/London",
  "Europe/Paris",
  "Europe/Berlin",
  "Europe/Helsinki",
  "Asia/Dubai",
  "Asia/Kolkata",
  "Asia/Singapore",
  "Asia/Shanghai",
  "Asia/Tokyo",
  "Australia/Sydney",
  "Pacific/Auckland",
];

/** Format a UTC offset in minutes (positive east of UTC, negative west) as `UTC+HH:MM` or `UTC-HH:MM`. */
export function formatUtcOffset(offsetMinutesEast: number): string {
  const sign = offsetMinutesEast < 0 ? "-" : "+";
  const abs = Math.abs(Math.round(offsetMinutesEast));
  const h = Math.floor(abs / 60);
  const m = abs % 60;
  return `UTC${sign}${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
}

/** Parse an Intl `shortOffset` string like `"GMT-5"`, `"GMT+5:30"`, `"GMT"`, `"UTC+09:00"` into `UTC±HH:MM`. */
export function normalizeIntlOffset(raw: string): string {
  const s = raw.trim();
  if (!s || s === "GMT" || s === "UTC") return "UTC+00:00";
  const m = s.match(/^(?:GMT|UTC)([+-])(\d{1,2})(?::?(\d{2}))?$/i);
  if (!m) return "UTC+00:00";
  const sign = m[1] === "-" ? -1 : 1;
  const hh = Number.parseInt(m[2], 10);
  const mm = m[3] ? Number.parseInt(m[3], 10) : 0;
  return formatUtcOffset(sign * (hh * 60 + mm));
}

function zoneOffsetAndAbbr(zone: string, now: Date): { offset: string; abbr: string } {
  let offset = "UTC+00:00";
  let abbr = "";
  try {
    const offParts = new Intl.DateTimeFormat("en-US", {
      timeZone: zone,
      timeZoneName: "shortOffset",
    }).formatToParts(now);
    const offPart = offParts.find((p) => p.type === "timeZoneName")?.value ?? "";
    offset = normalizeIntlOffset(offPart);
  } catch {
    offset = "UTC+00:00";
  }

  try {
    const shortParts = new Intl.DateTimeFormat("en-US", {
      timeZone: zone,
      timeZoneName: "short",
    }).formatToParts(now);
    const shortVal = (shortParts.find((p) => p.type === "timeZoneName")?.value ?? "").trim();
    if (/^[A-Za-z]{2,6}$/.test(shortVal) && !/^GMT$/i.test(shortVal)) {
      abbr = shortVal;
    } else if (zone === "UTC" || zone === "Etc/UTC") {
      abbr = "UTC";
    }
  } catch {
    abbr = "";
  }
  return { offset, abbr };
}

/** Build a single TzOption (`America/New_York (UTC-05:00)`). */
export function formatTzOption(zone: string, now: Date = new Date()): TzOption {
  const { offset, abbr } = zoneOffsetAndAbbr(zone, now);
  return {
    value: zone,
    label: `${zone} (${offset})`,
    offset,
    abbr,
  };
}

/** Return the browser's detected IANA time zone (or `"UTC"`). */
export function detectBrowserZone(): string {
  try {
    const z = Intl.DateTimeFormat().resolvedOptions().timeZone;
    return z && z.trim() ? z.trim() : "UTC";
  } catch {
    return "UTC";
  }
}

/** Validate an IANA time zone name. */
export function isValidIanaZone(zone: string, known?: readonly TzOption[]): boolean {
  const trimmed = zone.trim();
  if (!trimmed) return false;
  if (known && known.some((o) => o.value === trimmed)) return true;
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: trimmed });
    return true;
  } catch {
    return false;
  }
}

let cachedOptions: TzOption[] | null = null;

/** Build the full IANA time zone option list via `Intl.supportedValuesOf("timeZone")`. */
export function buildTzOptions(zones?: readonly string[], now: Date = new Date()): TzOption[] {
  if (!zones && cachedOptions) return cachedOptions;
  let list: string[];
  if (zones) {
    list = Array.from(zones);
  } else {
    const intl = Intl as typeof Intl & { supportedValuesOf?: (key: string) => string[] };
    try {
      const supported = typeof intl.supportedValuesOf === "function" ? intl.supportedValuesOf("timeZone") : [];
      list = supported.length > 0 ? Array.from(supported) : Array.from(FALLBACK_ZONES);
    } catch {
      list = Array.from(FALLBACK_ZONES);
    }
  }
  if (!list.includes("UTC")) list.push("UTC");
  list.sort((a, b) => a.localeCompare(b));
  const out = list.map((z) => formatTzOption(z, now));
  if (!zones) cachedOptions = out;
  return out;
}

/** Short offset variants for matching queries like `UTC-5`, `-5`, `GMT+2`, `UTC+5:30`, `UTC+0`. */
export function offsetTokens(offset: string): string[] {
  const low = offset.trim().toLowerCase();
  if (!low) return [];
  const out = [low];
  if (low.startsWith("utc")) {
    const rest = low.slice(3);
    out.push(rest);
    out.push(`gmt${rest}`);
    const sign = rest[0];
    if (sign === "+" || sign === "-") {
      const hm = rest.slice(1);
      const colon = hm.indexOf(":");
      if (colon > 0) {
        const hh = hm.slice(0, colon);
        const mm = hm.slice(colon + 1);
        const hTrim = hh.replace(/^0+/, "");
        const hShort = hTrim || "0";
        out.push(`utc${sign}${hShort}:${mm}`);
        out.push(`gmt${sign}${hShort}:${mm}`);
        out.push(`${sign}${hShort}:${mm}`);
        if (mm === "00") {
          out.push(`utc${sign}${hShort}`);
          out.push(`gmt${sign}${hShort}`);
          out.push(`${sign}${hShort}`);
          if (hShort === "0") {
            out.push("utc", "utc0", "gmt", "gmt0");
          }
        }
      }
    }
  }
  return out;
}

/** Normalize an IANA name for human-friendly matching (`America/New_York` -> `america new york`). */
export function normWords(s: string): string {
  return s.replace(/[/_\-]/g, " ").toLowerCase();
}

/** Rank how well `opt` matches query `q` (0 = no match, higher = better match). */
export function rankTzOption(opt: TzOption, q: string): number {
  const trimmed = q.trim();
  if (!trimmed) return 1;
  const qLow = trimmed.toLowerCase();
  const qNorm = normWords(trimmed);
  const terms = qLow.split(/\s+/).filter(Boolean);
  if (terms.length === 0) return 1;

  const valLow = opt.value.toLowerCase();
  const valNorm = normWords(opt.value);
  const slash = opt.value.lastIndexOf("/");
  const cityRaw = slash >= 0 ? opt.value.slice(slash + 1) : opt.value;
  const cityNorm = normWords(cityRaw);
  const abbrLow = opt.abbr.toLowerCase();
  const abbrWords = abbrLow ? abbrLow.split(/\s+/).filter(Boolean) : [];
  const offToks = offsetTokens(opt.offset);

  const termMatches = (t: string): boolean => {
    const tNorm = normWords(t).trim();
    return (
      valLow.includes(t) ||
      (tNorm.length > 0 && valNorm.includes(tNorm)) ||
      abbrWords.some((a) => a.startsWith(t)) ||
      offToks.some((o) => o === t || o.startsWith(t))
    );
  };

  if (!terms.every(termMatches)) return 0;

  if (valLow === qLow || cityNorm === qNorm || abbrWords.some((a) => a === qLow)) {
    return 4;
  }
  if (cityNorm.startsWith(qNorm) || cityRaw.toLowerCase().startsWith(qLow)) {
    return 3;
  }
  if (valLow.startsWith(qLow) || valNorm.startsWith(qNorm) || offToks.some((o) => o === qLow)) {
    return 2;
  }
  return 1;
}

/** Indices into `options` matching `q`: all options in order when `q` is blank, else best matches first (stable). */
export function filterTzOptions(options: readonly TzOption[], q: string): number[] {
  if (!q.trim()) return options.map((_, i) => i);
  const scored: Array<{ idx: number; rank: number }> = [];
  for (let i = 0; i < options.length; i++) {
    const r = rankTzOption(options[i], q);
    if (r > 0) scored.push({ idx: i, rank: r });
  }
  scored.sort((a, b) => b.rank - a.rank || a.idx - b.idx);
  return scored.map((s) => s.idx);
}

/** Highlighted index in `rows`: keyboard `ix`, else the currently selected option when present, else 0. */
export function shownTzIndex(
  ix: number | null,
  rows: readonly number[],
  options: readonly TzOption[],
  current: string,
): number | null {
  if (rows.length === 0) return null;
  if (ix !== null) return Math.min(ix, rows.length - 1);
  const curPos = rows.findIndex((i) => options[i]?.value === current);
  return curPos >= 0 ? curPos : 0;
}

const STYLE_ID = "bp-tz-dropdown-style";

function ensureDropdownStyles(): void {
  if (typeof document === "undefined" || document.getElementById(STYLE_ID)) return;
  const style = document.createElement("style");
  style.id = STYLE_ID;
  style.textContent = `
.bp-tz-wrap {
  position: relative;
  display: inline-flex;
  flex-direction: column;
  min-width: 240px;
  max-width: 100%;
}
.bp-tz-trigger {
  display: inline-flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  min-width: 240px;
  max-width: 340px;
  padding: 6px 10px;
  background: var(--bg);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: 0;
  font: inherit;
  font-size: 12.5px;
  text-align: left;
  cursor: pointer;
}
.bp-tz-trigger:hover,
.bp-tz-trigger[aria-expanded="true"] {
  border-color: var(--accent);
}
.bp-tz-trigger-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.bp-tz-caret {
  color: var(--dim);
  font-size: 11px;
  flex-shrink: 0;
}
.bp-tz-menu {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 40;
  width: 340px;
  max-width: min(340px, 85vw);
  background: var(--panel);
  border: 1px solid var(--border);
  box-shadow: 0 10px 28px rgba(0, 0, 0, 0.35);
  display: flex;
  flex-direction: column;
}
.bp-tz-menu.bp-hidden {
  display: none;
}
.bp-tz-search-wrap {
  padding: 6px;
  border-bottom: 1px solid var(--border);
  background: var(--bg);
}
.bp-tz-search {
  width: 100%;
  box-sizing: border-box;
  padding: 5px 8px;
  background: var(--panel);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: 0;
  font: inherit;
  font-size: 12px;
  outline: none;
}
.bp-tz-search:focus {
  border-color: var(--accent);
}
.bp-tz-list {
  max-height: 240px;
  overflow-y: auto;
  padding: 4px 0;
}
.bp-tz-opt {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 10px;
  background: transparent;
  color: var(--text);
  border: none;
  border-radius: 0;
  font: inherit;
  font-size: 12px;
  text-align: left;
  cursor: pointer;
}
.bp-tz-opt:hover,
.bp-tz-opt.active {
  background: var(--raise);
}
.bp-tz-opt.selected {
  color: var(--accent);
}
.bp-tz-opt-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.bp-tz-opt-meta {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  color: var(--dim);
  font-family: var(--mono, monospace);
  font-size: 11px;
  flex-shrink: 0;
}
.bp-tz-empty {
  padding: 12px 10px;
  color: var(--dim);
  font-size: 12px;
  text-align: center;
}
.bp-settings-limit-controls {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 6px;
  flex-shrink: 0;
}
.bp-settings-limit-input-row {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.bp-settings-limit-input {
  width: 120px;
  padding: 5px 8px;
  background: var(--bg);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: 0;
  font: inherit;
  font-size: 12px;
  outline: none;
}
.bp-settings-limit-input:focus {
  border-color: var(--accent);
}
.bp-settings-row-detail.bp-bad {
  color: var(--bad);
}
`;
  document.head.appendChild(style);
}

/** Create an interactive searchable IANA Time zone dropdown widget. */
export function createTzDropdown(props: TzDropdownProps): HTMLElement {
  ensureDropdownStyles();

  const wrap = document.createElement("div");
  wrap.className = "bp-tz-wrap";
  if (props.id) wrap.setAttribute("data-tz-id", props.id);

  const trigger = document.createElement("button");
  trigger.type = "button";
  trigger.className = "bp-tz-trigger";
  trigger.setAttribute("aria-haspopup", "listbox");
  trigger.setAttribute("aria-expanded", "false");
  trigger.setAttribute("data-testid", "settings-tz-trigger");

  const labelEl = document.createElement("span");
  labelEl.className = "bp-tz-trigger-label";
  const matchedCur = props.options.find((o) => o.value === props.current);
  labelEl.textContent = props.currentLabel || matchedCur?.label || props.current || "UTC (UTC+00:00)";

  const caret = document.createElement("span");
  caret.className = "bp-tz-caret";
  caret.textContent = "▾";
  trigger.append(labelEl, caret);

  const menu = document.createElement("div");
  menu.className = "bp-tz-menu bp-hidden";
  menu.setAttribute("data-testid", "settings-tz-menu");

  const searchWrap = document.createElement("div");
  searchWrap.className = "bp-tz-search-wrap";
  const searchInput = document.createElement("input");
  searchInput.type = "text";
  searchInput.className = "bp-tz-search";
  searchInput.placeholder = props.placeholder || "Search time zones…";
  searchInput.setAttribute("aria-label", props.placeholder || "Search time zones");
  searchInput.setAttribute("data-testid", "settings-tz-search");
  searchWrap.appendChild(searchInput);

  const listEl = document.createElement("div");
  listEl.className = "bp-tz-list";
  listEl.setAttribute("role", "listbox");
  listEl.setAttribute("data-testid", "settings-tz-list");

  menu.append(searchWrap, listEl);
  wrap.append(trigger, menu);

  let isOpen = false;
  let query = "";
  let activeIx: number | null = null;
  let filtered: number[] = filterTzOptions(props.options, "");

  const closeMenu = (restoreFocus = false) => {
    if (!isOpen) return;
    isOpen = false;
    menu.classList.add("bp-hidden");
    trigger.setAttribute("aria-expanded", "false");
    document.removeEventListener("mousedown", onDocMouseDown, true);
    if (restoreFocus) trigger.focus();
  };

  const onDocMouseDown = (e: MouseEvent) => {
    if (!wrap.contains(e.target as Node)) closeMenu(false);
  };

  const commit = (idx: number) => {
    const opt = props.options[idx];
    if (!opt) return;
    closeMenu(true);
    props.onSelect(opt.value);
  };

  const renderList = () => {
    filtered = filterTzOptions(props.options, query);
    const shown = shownTzIndex(activeIx, filtered, props.options, props.current);
    activeIx = shown;

    const frag = document.createDocumentFragment();
    if (filtered.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bp-tz-empty";
      empty.setAttribute("data-testid", "settings-tz-empty");
      empty.textContent = "No matching time zones";
      frag.appendChild(empty);
      listEl.replaceChildren(frag);
      return;
    }

    const cap = Math.min(filtered.length, 160);
    for (let pos = 0; pos < cap; pos++) {
      const optIdx = filtered[pos];
      const opt = props.options[optIdx];
      const isSelected = opt.value === props.current;
      const isActive = pos === shown;

      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "bp-tz-opt" + (isActive ? " active" : "") + (isSelected ? " selected" : "");
      btn.setAttribute("role", "option");
      btn.setAttribute("aria-selected", isSelected ? "true" : "false");
      btn.setAttribute("data-tz-value", opt.value);

      const name = document.createElement("span");
      name.className = "bp-tz-opt-name";
      name.textContent = opt.value;

      const meta = document.createElement("span");
      meta.className = "bp-tz-opt-meta";
      const metaParts = [opt.offset];
      if (opt.abbr) metaParts.push(opt.abbr);
      if (isSelected) metaParts.push("✓");
      meta.textContent = metaParts.join(" · ");

      btn.append(name, meta);
      btn.addEventListener("mouseenter", () => {
        activeIx = pos;
        listEl.querySelectorAll(".bp-tz-opt.active").forEach((el) => el.classList.remove("active"));
        btn.classList.add("active");
      });
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        commit(optIdx);
      });
      frag.appendChild(btn);
    }

    listEl.replaceChildren(frag);
    if (shown !== null && shown < cap) {
      const activeEl = listEl.children[shown] as HTMLElement | undefined;
      activeEl?.scrollIntoView({ block: "nearest" });
    }
  };

  const openMenu = () => {
    if (isOpen) return;
    isOpen = true;
    query = "";
    activeIx = null;
    searchInput.value = "";
    menu.classList.remove("bp-hidden");
    trigger.setAttribute("aria-expanded", "true");
    renderList();
    document.addEventListener("mousedown", onDocMouseDown, true);
    requestAnimationFrame(() => searchInput.focus());
  };

  trigger.addEventListener("click", () => {
    if (isOpen) closeMenu(true);
    else openMenu();
  });

  trigger.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      openMenu();
    }
  });

  searchInput.addEventListener("input", () => {
    query = searchInput.value;
    activeIx = 0;
    renderList();
  });

  searchInput.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      closeMenu(true);
      return;
    }
    if (filtered.length === 0) return;
    const cap = Math.min(filtered.length, 160);
    const cur = activeIx ?? 0;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      activeIx = (cur + 1) % cap;
      renderList();
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      activeIx = (cur - 1 + cap) % cap;
      renderList();
    } else if (e.key === "Home") {
      e.preventDefault();
      activeIx = 0;
      renderList();
    } else if (e.key === "End") {
      e.preventDefault();
      activeIx = cap - 1;
      renderList();
    } else if (e.key === "Enter") {
      e.preventDefault();
      const idx = filtered[Math.min(cur, filtered.length - 1)];
      if (idx !== undefined) commit(idx);
    }
  });

  return wrap;
}
