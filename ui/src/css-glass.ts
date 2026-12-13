/** Liquid glass as a CSS filter: `backdrop-filter: lumon-glass(...)` of the patched WPE WebKit (docs/webkit-glass.md), on every glass element
 * including the player controls, menus and dialogs over the video layer. It is chosen with the query parameter `cssglass=1` and only where the
 * WebKit knows the function; everywhere else the glass layers of the page and of the shell stay. */
import { dimToDarken, lumonGlassArgs } from "./liquid-glass.ts";

/** Whether the page is to use the CSS glass: on by default whenever WebKit supports `lumon-glass()`,
 * unless explicitly disabled with `cssglass=0`. */
export function cssGlassWanted(search: string, supports: boolean): boolean {
  const value = new URLSearchParams(search).get("cssglass");
  return supports && value !== "0";
}

let on: boolean | null = null;
export function cssGlassOn(): boolean {
  if (on === null) {
    try {
      on = cssGlassWanted(location.search, CSS.supports("backdrop-filter", `lumon-glass(${lumonGlassArgs(0.24)})`));
    } catch {
      on = false;
    }
  }
  return on;
}

/** The text of the filter for a setting "Glass dimming" in percent: the darkening of the glass is the argument `darken`. */
export function cssGlassFilter(dimPercent: number): string {
  return `lumon-glass(${lumonGlassArgs(dimToDarken(dimPercent))})`;
}

let shownDim = -1;
/** Puts the filter for the setting on the page as the custom property `--lumon-glass`, which the style sheet uses for `.cg` elements. */
export function setCssGlassDim(percent: number): void {
  if (!cssGlassOn() || percent === shownDim) return;
  shownDim = percent;
  document.documentElement.style.setProperty("--lumon-glass", cssGlassFilter(percent));
}
