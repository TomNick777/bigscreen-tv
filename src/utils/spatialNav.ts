export type NavDir = "up" | "down" | "left" | "right";

/**
 * Finds the best next focusable element in a 2D TV layout using bounding rects.
 * Preserves horizontal shelf isolation and prevents vertical jumps from skipping
 * shorter adjacent shelves or incomplete grid rows.
 */
export function findNextFocusable(
  current: HTMLElement | null,
  dir: NavDir,
  selector = "[data-tv-idx]"
): HTMLElement | null {
  const candidates = Array.from(document.querySelectorAll<HTMLElement>(selector)).filter(
    (el) => el.offsetParent !== null && !el.hasAttribute("disabled")
  );
  if (candidates.length === 0) return null;
  if (!current || !candidates.includes(current)) {
    return candidates[0];
  }

  const horizontal = dir === "left" || dir === "right";
  const currentRow = current.closest<HTMLElement>("[data-tv-horizontal-row]");
  const cr = current.getBoundingClientRect();
  const cx = cr.left + cr.width / 2;
  const cy = cr.top + cr.height / 2;
  const rowRectCache = new Map<HTMLElement, DOMRect>();

  const getRowRect = (row: HTMLElement) => {
    let rect = rowRectCache.get(row);
    if (!rect) {
      rect = row.getBoundingClientRect();
      rowRectCache.set(row, rect);
    }
    return rect;
  };

  let best: HTMLElement | null = null;
  let bestScore = Number.POSITIVE_INFINITY;

  for (const el of candidates) {
    if (el === current) continue;
    if (horizontal && currentRow && !currentRow.contains(el)) continue;

    const elRow = !horizontal ? el.closest<HTMLElement>("[data-tv-horizontal-row]") : null;
    if (!horizontal && currentRow && elRow === currentRow) continue;

    const r = el.getBoundingClientRect();
    const ex = r.left + r.width / 2;
    const ey = r.top + r.height / 2;
    const dx = ex - cx;
    const dy = ey - cy;

    let primary = 0;
    let secondary = 0;
    let score = Number.POSITIVE_INFINITY;

    if (dir === "right") {
      if (dx <= 10) continue;
      primary = dx;
      secondary = Math.abs(dy);
      score = primary + secondary * 2.2;
    } else if (dir === "left") {
      if (dx >= -10) continue;
      primary = -dx;
      secondary = Math.abs(dy);
      score = primary + secondary * 2.2;
    } else {
      if (dir === "down" && dy <= 10) continue;
      if (dir === "up" && dy >= -10) continue;
      primary = Math.abs(dy);

      const columnDistance = Math.max(0, r.left - cx, cx - r.right);
      if (elRow) {
        const rr = getRowRect(elRow);
        const shelfSpanDistance = Math.max(0, rr.left - cx, cx - rr.right);
        if (shelfSpanDistance <= 40) {
          // Adjacent horizontal shelf directly above/below: prioritize nearest shelf
          // so shorter shelves (1-3 cards) are never skipped from far-right focus.
          score = primary + Math.min(columnDistance, 300) * 0.12 + columnDistance * 0.02;
        } else {
          score = primary + shelfSpanDistance * 2.2 + columnDistance * 0.1;
        }
      } else if (
        el.parentElement &&
        el.parentElement === current.parentElement &&
        el.parentElement.classList.contains("tv-card-row")
      ) {
        // Same grid container: gently pull toward incomplete final row instead of escaping grid.
        score = primary + Math.min(Math.abs(dx), 600) * 0.35 + Math.abs(dx) * 0.02;
      } else {
        score = primary + Math.abs(dx) * 2.2;
      }
    }

    if (score < bestScore) {
      bestScore = score;
      best = el;
    }
  }

  return best;
}
