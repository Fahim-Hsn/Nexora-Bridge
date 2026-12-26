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

// Warm graphite and paper instead of blue-black and neon: the accent is a muted teal that
// marks only what is live (the screen with the cursor, the edge it crosses). See DECISIONS
// 2026-12-26 for the departure from AGENT_PLAN §2b.
export const palettes: Record<ThemeName, Palette> = {
  dark: {
    bg: "#151514",
    surface: "#1C1C1A",
    surfaceRaised: "#252523",
    hairline: "#2E2E2B",
    text: "#ECEBE6",
    textMuted: "#A6A59E",
    textFaint: "#73726B",
    accent: "#5BC2AE",
    accentSoft: "rgba(91, 194, 174, 0.14)",
    onAccent: "#0E2621",
    warning: "#E0A04A",
    error: "#E5687A",
    idle: "#4A4A46",
  },
  light: {
    bg: "#F6F5F1",
    surface: "#FFFFFF",
    surfaceRaised: "#EDECE7",
    hairline: "#E0DED7",
    text: "#1B1B19",
    textMuted: "#5D5C56",
    textFaint: "#8F8D85",
    accent: "#1E8C79",
    accentSoft: "rgba(30, 140, 121, 0.10)",
    onAccent: "#FFFFFF",
    warning: "#A86A10",
    error: "#C2414F",
    idle: "#C9C7BF",
  },
};

/** One family for words, a mono for numbers and codes; Hind Siliguri for Bangla. */
export const fonts = {
  heading: '"Inter", "Hind Siliguri", system-ui, sans-serif',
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
  display: 26,
};

/** Spacing steps in px. */
export const space = [0, 4, 8, 12, 16, 20, 24, 32, 40];

export const radius = { small: 4, medium: 6, large: 8 };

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
