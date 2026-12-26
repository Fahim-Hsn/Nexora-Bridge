// Fonts are bundled with the app (no CDN): Latin for the UI, Bengali for Bangla names.
import "@fontsource/space-grotesk/latin-500.css";
import "@fontsource/space-grotesk/latin-600.css";
import "@fontsource/inter/latin-400.css";
import "@fontsource/inter/latin-500.css";
import "@fontsource/inter/latin-600.css";
import "@fontsource/jetbrains-mono/latin-400.css";
import "@fontsource/jetbrains-mono/latin-500.css";
import "@fontsource/hind-siliguri/bengali-400.css";
import "@fontsource/hind-siliguri/bengali-500.css";
import "./app.css";

import { mount } from "svelte";
import App from "./App.svelte";
import { applyTheme, preferredTheme } from "./theme";

applyTheme(preferredTheme());

// `?frame=420x640` pins the page to the window size, for screenshots from a headless browser
// whose viewport cannot be that narrow.
const frame = new URLSearchParams(location.search).get("frame")?.match(/^(\d+)x(\d+)$/);
if (frame) {
  const app = document.getElementById("app")!;
  app.style.width = `${frame[1]}px`;
  app.style.height = `${frame[2]}px`;
}
matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => applyTheme(preferredTheme()));

export default mount(App, { target: document.getElementById("app")! });
