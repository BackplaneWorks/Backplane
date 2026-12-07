// A row of controls that may not fit (the pop-out's tabs, the viewer toolbar, the history bar, the BOM / Checks strip):
// it stays one line and scrolls sideways; when something is cut off, a ‹ or › edge button says so and scrolls to it
// (named for screen readers), like the phone rail's edges (rail.ts). Keyboard focus scrolls a button into view anyway.
// The row element must persist; its children may be rebuilt (watched).

export interface OverflowEdges {
  sync(): void;
  destroy(): void;
}

export function overflowEdges(row: HTMLElement, label: string, testId: string): OverflowEdges {
  const wrap = document.createElement("div");
  wrap.className = "bp-ovf";
  row.parentElement?.insertBefore(wrap, row);
  row.classList.add("bp-ovf-row");
  if (!row.getAttribute("role")) row.setAttribute("role", "toolbar");
  if (!row.getAttribute("aria-label")) row.setAttribute("aria-label", label);

  const edge = (dir: "left" | "right"): HTMLButtonElement => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = `bp-ovf-edge bp-ovf-${dir}`;
    b.textContent = dir === "left" ? "‹" : "›";
    b.setAttribute("aria-label", `${label}: ${dir === "left" ? "more on the left" : "more on the right"}`);
    b.setAttribute("data-testid", `${testId}-more-${dir}`);
    b.hidden = true;
    b.addEventListener("click", () => {
      row.scrollBy({ left: (dir === "left" ? -1 : 1) * Math.max(80, Math.round(row.clientWidth * 0.7)), behavior: "smooth" });
    });
    return b;
  };
  const left = edge("left");
  const right = edge("right");
  wrap.append(left, row, right);

  const sync = (): void => {
    const canLeft = row.scrollLeft > 2;
    const canRight = row.scrollLeft + row.clientWidth < row.scrollWidth - 2;
    left.hidden = !canLeft;
    right.hidden = !canRight;
    wrap.classList.toggle("is-cut", canLeft || canRight);
  };
  row.addEventListener("scroll", sync, { passive: true });
  const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(sync) : null;
  ro?.observe(row);
  const mo = typeof MutationObserver !== "undefined" ? new MutationObserver(() => requestAnimationFrame(sync)) : null;
  mo?.observe(row, { childList: true, subtree: true, attributes: true, attributeFilter: ["hidden", "class"] });
  requestAnimationFrame(sync);
  return {
    sync,
    destroy: () => {
      ro?.disconnect();
      mo?.disconnect();
    },
  };
}
