// Where the other computer is, as geometry. Both screens count as equally large, as in the
// daemon (crates/nb-core/src/layout.rs), so a place is an offset between the two centers in
// screen widths and heights: (1, 0) is on the right with the edges lined up.
import type { Side } from "./ipc";

export interface Place {
  side: Side;
  /** Along the edge, down or to the right, in thousandths of it. */
  shift: number;
}

const MAX_SHIFT = 900;
/** Closer than this to lined up counts as lined up. */
const SNAP = 60;

const clamp = (v: number) => Math.round(Math.min(MAX_SHIFT, Math.max(-MAX_SHIFT, v)));

export function offset({ side, shift }: Place): [number, number] {
  const s = shift / 1000;
  switch (side) {
    case "left":
      return [-1, s];
    case "right":
      return [1, s];
    case "top":
      return [s, -1];
    case "bottom":
      return [s, 1];
  }
}

/** The place nearest to where the user let go. */
export function snap(u: number, v: number): Place {
  const sideways = Math.abs(u) >= Math.abs(v);
  const shift = clamp((sideways ? v : u) * 1000);
  return {
    side: sideways ? (u < 0 ? "left" : "right") : v < 0 ? "top" : "bottom",
    shift: Math.abs(shift) < SNAP ? 0 : shift,
  };
}

/** One arrow key press: along the edge, round the corner, or over to the opposite side. */
export function step(place: Place, key: string): Place | null {
  const [du, dv] = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[key] ?? [0, 0];
  if (!du && !dv) return null;
  const towards: Side = du ? (du < 0 ? "left" : "right") : dv < 0 ? "top" : "bottom";
  const sideways = place.side === "left" || place.side === "right";
  if (sideways === (du !== 0)) return { side: towards, shift: place.shift };
  const by = du + dv;
  if (place.shift * by >= MAX_SHIFT) {
    const before = place.side === "left" || place.side === "top" ? -1 : 1;
    return { side: towards, shift: before * MAX_SHIFT };
  }
  return { ...place, shift: clamp(place.shift + by * 50) };
}

export const words: Record<Side, string> = {
  left: "on the left",
  right: "on the right",
  top: "above",
  bottom: "below",
};

/** A screen inside its computer's tile, from (0, 0) at the top left to (1, 1). */
export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** The screens of one computer relative to the box around them, in the units the OS reports:
 * the daemon works with the same ones. */
export function inTile(screens: Rect[]): Rect[] {
  const x = Math.min(...screens.map((s) => s.x));
  const y = Math.min(...screens.map((s) => s.y));
  const w = Math.max(...screens.map((s) => s.x + s.w)) - x;
  const h = Math.max(...screens.map((s) => s.y + s.h)) - y;
  return screens.map((s) => ({ x: (s.x - x) / w, y: (s.y - y) / h, w: s.w / w, h: s.h / h }));
}

export interface Line {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

/** Where the cursor crosses: the outline of the screens on the other computer's side, as far as
 * the other computer reaches. Like `Edge::of` in the daemon. */
export function crossing(screens: Rect[], place: Place): Line[] {
  const sideways = place.side === "left" || place.side === "right";
  const far = place.side === "right" || place.side === "bottom";
  const spans = screens.map((s) =>
    sideways
      ? { from: s.y, to: s.y + s.h, line: far ? s.x + s.w : s.x }
      : { from: s.x, to: s.x + s.w, line: far ? s.y + s.h : s.y },
  );
  const shift = place.shift / 1000;
  const [first, last] = [Math.max(0, shift), Math.min(1, 1 + shift)];
  const ends = [first, last, ...spans.flatMap((s) => [s.from, s.to])]
    .filter((e) => e >= first && e <= last)
    .sort((a, b) => a - b);
  const parts: { from: number; to: number; line: number }[] = [];
  for (let i = 1; i < ends.length; i++) {
    const [from, to] = [ends[i - 1], ends[i]];
    const middle = (from + to) / 2;
    const lines = spans.filter((s) => s.from <= middle && middle <= s.to).map((s) => s.line);
    // Rounding can leave slivers between screens that touch.
    if (to - from < 1e-6 || lines.length === 0) continue;
    const line = far ? Math.max(...lines) : Math.min(...lines);
    const before = parts[parts.length - 1];
    if (before && Math.abs(before.line - line) < 1e-6 && Math.abs(before.to - from) < 1e-6) before.to = to;
    else parts.push({ from, to, line });
  }
  return parts.map((p) =>
    sideways ? { x1: p.line, x2: p.line, y1: p.from, y2: p.to } : { x1: p.from, x2: p.to, y1: p.line, y2: p.line },
  );
}
