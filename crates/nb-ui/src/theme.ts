// Design tokens: every color, font, size and motion value of the UI comes from here
// (AGENT_PLAN.md §2b). Components only use the CSS variables that `applyTheme` sets.

export type ThemeName = "dark" | "light";

/** Colors of one theme. The light theme is derived from the same roles. */
export interface Palette {
  bg: string;
  surface: string;
  surfaceRaised: string;
  hairline: string;
  text: string;
  textMuted: string;
  textFaint: string;
  accent: string;
  /** The accent at low strength, for glows and selected backgrounds. */
  accentSoft: string;
  /** Text drawn on the accent. */
  onAccent: string;
  warning: string;
  error: string;
  /** The arc and device line art when nothing is connected. */
  idle: string;
}

export const palettes: Record<ThemeName, Palette> = {
  dark: {
    bg: "#0B0F14",
    surface: "#111821",
    surfaceRaised: "#16202B",
    hairline: "#1E2A36",
    text: "#E6EDF3",
    textMuted: "#8FA1B3",
    textFaint: "#5B6B7B",
    accent: "#2DE2C4",
    accentSoft: "rgba(45, 226, 196, 0.12)",
    onAccent: "#05201B",
    warning: "#FFB547",
    error: "#FF5D73",
    idle: "#3A4A5A",
  },
  light: {
    bg: "#F4F7FA",
    surface: "#FFFFFF",
    surfaceRaised: "#EEF2F6",
    hairline: "#D9E1E8",
    text: "#0B0F14",
    textMuted: "#4A5A6A",
    textFaint: "#8494A4",
    // The same teal, darkened so that it keeps contrast on white.
    accent: "#0FA58C",
    accentSoft: "rgba(15, 165, 140, 0.10)",
    onAccent: "#FFFFFF",
    warning: "#C77A00",
    error: "#D93A52",
    idle: "#B4C0CC",
  },
};

export const fonts = {
  heading: '"Space Grotesk", "Hind Siliguri", system-ui, sans-serif',
  body: '"Inter", "Hind Siliguri", system-ui, sans-serif',
  mono: '"JetBrains Mono", ui-monospace, monospace',
};

/** Type scale in px. */
export const size = {
  caption: 11,
  small: 12,
  body: 13,
  title: 15,
  heading: 20,
  display: 34,
};

/** Spacing steps in px. */
export const space = [0, 4, 8, 12, 16, 20, 24, 32, 40];

export const radius = { small: 6, medium: 10, large: 14 };

/** Motion: 150–250 ms, ease-out, never springy. */
export const motion = {
  fast: 150,
  base: 200,
  slow: 250,
  ease: "cubic-bezier(0.22, 0.61, 0.36, 1)",
};

/** The window, as in AGENT_PLAN §2b. */
export const windowSize = { width: 420, height: 640 };

function kebab(name: string): string {
  return name.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
}

/** Set every token as a CSS variable on the document. */
export function applyTheme(name: ThemeName, root: HTMLElement = document.documentElement) {
  const p = palettes[name];
  for (const [key, value] of Object.entries(p)) {
    root.style.setProperty(`--c-${kebab(key)}`, value);
  }
  for (const [key, value] of Object.entries(fonts)) {
    root.style.setProperty(`--f-${key}`, value);
  }
  for (const [key, value] of Object.entries(size)) {
    root.style.setProperty(`--s-${key}`, `${value}px`);
  }
  space.forEach((value, i) => root.style.setProperty(`--sp-${i}`, `${value}px`));
  for (const [key, value] of Object.entries(radius)) {
    root.style.setProperty(`--r-${key}`, `${value}px`);
  }
  root.style.setProperty("--m-fast", `${motion.fast}ms`);
  root.style.setProperty("--m-base", `${motion.base}ms`);
  root.style.setProperty("--m-slow", `${motion.slow}ms`);
  root.style.setProperty("--m-ease", motion.ease);
  root.dataset.theme = name;
  root.style.colorScheme = name;
}

/** The theme the OS asks for, unless the URL forces one (`?theme=light`, for screenshots). */
export function preferredTheme(): ThemeName {
  const forced = new URLSearchParams(location.search).get("theme");
  if (forced === "dark" || forced === "light") return forced;
  return matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
}

export function reducedMotion(): boolean {
  return matchMedia("(prefers-reduced-motion: reduce)").matches;
}
