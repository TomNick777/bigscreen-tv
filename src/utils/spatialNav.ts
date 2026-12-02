export type NavDir = "up" | "down" | "left" | "right";

/**
 * Finds the best next focusable element in a 2D layout using bounding rects.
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
  const horizontalRow = horizontal ? current.closest("[data-tv-horizontal-row]") : null;
  const cr = current.getBoundingClientRect();
  const cx = cr.left + cr.width / 2;
  const cy = cr.top + cr.height / 2;

  let best: HTMLElement | null = null;
  let bestScore = Number.POSITIVE_INFINITY;

  for (const el of candidates) {
    if (el === current || (horizontalRow && !horizontalRow.contains(el))) continue;
    const r = el.getBoundingClientRect();
    const ex = r.left + r.width / 2;
    const ey = r.top + r.height / 2;
    const dx = ex - cx;
    const dy = ey - cy;
    const columnDistance = !horizontal && el.closest("[data-tv-horizontal-row]")
      ? Math.max(0, r.left - cx, cx - r.right)
      : Math.abs(dx);

    let primary = 0;
    let secondary = 0;

    if (dir === "right") {
      if (dx <= 10) continue;
      primary = dx;
      secondary = Math.abs(dy);
    } else if (dir === "left") {
      if (dx >= -10) continue;
      primary = -dx;
      secondary = Math.abs(dy);
    } else if (dir === "down") {
      if (dy <= 10) continue;
      primary = dy;
      secondary = columnDistance;
    } else if (dir === "up") {
      if (dy >= -10) continue;
      primary = -dy;
      secondary = columnDistance;
    }

    // Weight cross-axis distance so aligned items in the same row/column win
    const score = primary + secondary * 2.2;
    if (score < bestScore) {
      bestScore = score;
      best = el;
    }
  }

  return best;
}
