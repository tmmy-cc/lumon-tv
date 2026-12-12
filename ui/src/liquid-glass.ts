/** Liquid glass: a drop of glass drawn by a fragment shader that bends, splits and blurs the picture behind it.
 *
 * The drop is a rounded rectangle with a flat top. Its signed distance field gives the edge, the normal and two borders: the
 * outer one is the edge of the panel, the inner one lies `bezel` px inside it. Inside the inner border the top is flat and the
 * picture behind it is not disturbed. From the inner to the outer border the surface curves down and the disturbance grows
 * (see `edgeProfile`): the picture is looked up at a position shifted along the normal, the three colour channels with slightly
 * different shifts (the dispersion), averaged over a ring of taps that widens with the disturbance (the frost). Then the glass
 * is tinted and lit: a bright rim on the side the light comes from, a faint one opposite, a glow in the bevel.
 * The picture is the artwork behind a screen (cover fit, with the scrims of the page) or the live frame of the video layer
 * (fit inside the page like the video, HDR tone mapped); without either the glass is translucent and shows the video unbent.
 * The GLSL is in shaders/glass.vert and shaders/glass.frag and runs on the GPU; the TypeScript here only does the placement.
 * Pure functions here; the canvas and the component are in glass-panel.tsx. */

export type Fit = { scale: number; x: number; y: number };

/** Where the artwork lands on a page of `page` px when it covers it: scale and offset of the image in page pixels. */
export function coverFit(image: { w: number; h: number }, page: { w: number; h: number }): Fit {
  const scale = Math.max(page.w / image.w, page.h / image.h);
  return { scale, x: (page.w - image.w * scale) / 2, y: (page.h - image.h * scale) / 2 };
}

/** Where a video lands on the page when it is fitted inside it (bars where the aspect differs). */
export function containFit(image: { w: number; h: number }, page: { w: number; h: number }): Fit {
  const scale = Math.min(page.w / image.w, page.h / image.h);
  return { scale, x: (page.w - image.w * scale) / 2, y: (page.h - image.h * scale) / 2 };
}

/** The settings of the glass, in pixels of the page. */
export type GlassLook = {
  /** Corner radius of the panel. */
  radius: number;
  /** Distance between the outer border (the edge) and the inner border, where the flat top ends. */
  bezel: number;
  /** How far the picture is shifted at the outer border. */
  strength: number;
  /** Extra shift of the red and blue channels against the green one, as a fraction. */
  dispersion: number;
  /** Radius of the frost at the inner border and the radius it grows to at the outer one, in pixels of the page. */
  frost: number;
  frostEdge: number;
  /** How much the interior is darkened and lifted towards white. */
  darken: number;
  lift: number;
};

export const defaultLook: GlassLook = { radius: 48, bezel: 120, strength: 170, dispersion: 0.12, frost: 2, frostEdge: 12, darken: 0.24, lift: 0.03 };

/** What the glass shows behind it. */
export const SOURCE = { none: 0, art: 1, video: 2 } as const;

/** The disturbance between the inner and the outer border: `s` is 0 at the inner border and 1 at the outer one. It is 0 at the
 * inner border with zero slope and zero curvature (the flat top meets the bevel without a crease), rises gently and then steeply towards the
 * rim. The same formula is in the shader (`profile`). */
export function edgeProfile(s: number): number {
  const t = Math.min(Math.max(s, 0), 1);
  return 0.4 * t * t * t + 0.6 * Math.pow(t, 8);
}

/** The position along the depth: 0 at the inner border (and everywhere inside it), 1 at the outer border. */
export function borderPosition(distanceInside: number, bezel: number): number {
  return 1 - Math.min(Math.max(distanceInside / bezel, 0), 1);
}

/** The darkening of the lightest glass: the look the glass was tuned with. */
export const LIGHTEST_DARKEN = 0.24;

/** How much the glass is darkened towards the ink colour for the setting "Glass dimming" (0 to 100 percent): 0 is the lightest glass
 * (the tuned look, 0.24), 100 the darkest (0.74); in between it is linear. */
export function dimToDarken(percent: number): number {
  const p = Math.min(Math.max(Number.isFinite(percent) ? percent : 0, 0), 100);
  return Math.round((LIGHTEST_DARKEN + p * 0.005) * 1000) / 1000;
}

/** The share of the object's shorter side between the outer border (its edge) and the inner border, where the flat top ends. */
export const BEZEL_SHARE = 0.25;

/** The look for an object of the given size: the bevel is 25 % of its shorter side, so every object has a flat top whatever its
 * size, and the shift and the frost at the outer border scale with the bevel (the reference look is the one for a bevel of
 * `base.bezel`). */
export function lookFor(w: number, h: number, radius: number, base: GlassLook = defaultLook): GlassLook {
  const bezel = BEZEL_SHARE * Math.min(w, h);
  const ratio = bezel / base.bezel;
  return { ...base, radius: Math.min(radius, Math.min(w, h) / 2), bezel, strength: base.strength * ratio, frostEdge: Math.max(base.frost, base.frostEdge * ratio) };
}

/** The arguments of the CSS function `lumon-glass()` (WebKit patch 0002, docs/webkit-glass.md) for the look of `base`: bezel as a share of the
 * shorter side, strength and frost at the edge in bezels, then dispersion, frost at the flat top, darken and lift. WebKit derives from them and
 * from the box and the border radius of the element what `lookFor` gives for the same object, so the arguments do not depend on its size. */
export function lumonGlassArgs(darken: number, base: GlassLook = defaultLook): string {
  const n = (v: number) => String(Math.round(v * 10000) / 10000);
  return [BEZEL_SHARE, base.strength / base.bezel, base.dispersion, base.frost, base.frostEdge / base.bezel, darken, base.lift].map(n).join(" ");
}
