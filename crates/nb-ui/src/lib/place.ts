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
