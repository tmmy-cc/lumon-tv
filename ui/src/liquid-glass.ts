/** Liquid glass: a panel drawn by a fragment shader that bends, splits and blurs the artwork behind it like a lens.
 *
 * The panel is a rounded rectangle whose signed distance field gives the edge, its normal and the depth of the bevel.
 * Inside the bevel the background is looked up at a shifted position (the refraction, stronger the nearer the edge), the
 * three colour channels with slightly different shifts (the dispersion), averaged over a ring of taps (the frost), then
 * tinted and lit: a bright rim on the side the light comes from, a faint one opposite, an inner glow in the bevel.
 * The background is the artwork the page shows behind the panel, drawn with the same cover fit and the same scrims, so
 * the glass shows what is really there. Pure functions here; the canvas and the component are in liquid-glass.tsx. */

/** Where the artwork lands on a page of `page` px when it covers it: scale and offset of the image in page pixels. */
export function coverFit(image: { w: number; h: number }, page: { w: number; h: number }): { scale: number; x: number; y: number } {
  const scale = Math.max(page.w / image.w, page.h / image.h);
  return { scale, x: (page.w - image.w * scale) / 2, y: (page.h - image.h * scale) / 2 };
}

/** The settings of the glass, in pixels of the page. */
export type GlassLook = {
  /** Corner radius of the panel. */
  radius: number;
  /** Width of the bevel in which the background bends. */
  bezel: number;
  /** How far the background is shifted at the very edge. */
  strength: number;
  /** Extra shift of the red and blue channels against the green one, as a fraction. */
  dispersion: number;
  /** Radius of the frost, in pixels of the page. */
  frost: number;
  /** How much the interior is darkened and lifted towards white. */
  darken: number;
  lift: number;
};

export const defaultLook: GlassLook = { radius: 48, bezel: 80, strength: 78, dispersion: 0.09, frost: 5, darken: 0.30, lift: 0.04 };

export const VERTEX = `
attribute vec2 a_pos;
varying vec2 v_pos;
void main() {
  v_pos = a_pos * 0.5 + 0.5;
  gl_Position = vec4(a_pos, 0.0, 1.0);
}`;

/** The scrims of the page over its artwork (CSS `.backdrop .scrim` and the page scrims), as a function of the position. */
const SCRIMS = `
vec3 scrimmed(vec3 c, vec2 q) {
  vec3 ink = vec3(6.0, 7.0, 10.0) / 255.0;
  // top
  c = mix(c, ink, 0.7 * (1.0 - smoothstep(0.0, 220.0, q.y)));
  // bottom: 0 at 480, 0.88 at 55 %, 1 at the end of its 600 px
  float t = clamp((q.y - 480.0) / 600.0, 0.0, 1.0);
  c = mix(c, ink, t < 0.55 ? 0.88 * t / 0.55 : mix(0.88, 1.0, (t - 0.55) / 0.45));
  // left: 0.96 at 0, 0.72 at 30 %, 0.18 at 62 %, 0 at 100 %
  float x = q.x / 1920.0;
  float a = x < 0.3 ? mix(0.96, 0.72, x / 0.3) : x < 0.62 ? mix(0.72, 0.18, (x - 0.3) / 0.32) : mix(0.18, 0.0, (x - 0.62) / 0.38);
  return mix(c, ink, a);
}`;

export const FRAGMENT = `
precision highp float;
varying vec2 v_pos;
uniform sampler2D u_tex;
uniform vec2 u_size;      // the panel, px
uniform vec2 u_origin;    // its top left corner on the page, px
uniform vec4 u_cover;     // scale, offset x, offset y of the artwork on the page; w = 1 when there is none
uniform vec2 u_image;     // artwork size, px
uniform vec4 u_look;      // radius, bezel, strength, dispersion
uniform vec4 u_look2;     // frost, darken, lift, unused
${SCRIMS}
float sdRound(vec2 p, vec2 half_size, float r) {
  vec2 q = abs(p) - half_size + r;
  return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}
vec3 background(vec2 page) {
  vec2 uv = ((page - u_cover.yz) / u_cover.x) / u_image;
  vec3 c = texture2D(u_tex, clamp(uv, 0.001, 0.999)).rgb;
  return scrimmed(c, page);
}
// a ring of taps around the position: the frost
vec3 frosted(vec2 page, float radius) {
  vec3 sum = background(page) * 2.0;
  float total = 2.0;
  for (int i = 0; i < 10; i++) {
    float a = float(i) * 2.399963;
    float r = radius * sqrt((float(i) + 0.5) / 10.0);
    sum += background(page + vec2(cos(a), sin(a)) * r);
    total += 1.0;
  }
  return sum / total;
}
void main() {
  vec2 p = vec2(v_pos.x, 1.0 - v_pos.y) * u_size;      // px in the panel, y down
  vec2 c = p - 0.5 * u_size;
  vec2 hs = 0.5 * u_size;
  float radius = u_look.x, bezel = u_look.y, strength = u_look.z, disp = u_look.w;
  float d = sdRound(c, hs, radius);                      // negative inside
  float aa = 1.0 - smoothstep(-1.0, 1.0, d);
  if (aa <= 0.0) { gl_FragColor = vec4(0.0); return; }
  vec2 e = vec2(1.5, 0.0);
  vec2 n = normalize(vec2(sdRound(c + e.xy, hs, radius) - sdRound(c - e.xy, hs, radius),
                          sdRound(c + e.yx, hs, radius) - sdRound(c - e.yx, hs, radius)) + 1e-4);   // outward
  float depth = clamp(-d / bezel, 0.0, 1.0);
  // the lens: nothing in the middle, a steep bend at the rim (a circular bevel profile)
  float bend = 1.0 - sqrt(1.0 - pow(1.0 - depth, 2.0));
  vec2 shift = -n * bend * strength;                     // the background is seen from further inside
  // light from the top left: a bright thin rim, a soft one on the far side, a glow in the bevel
  vec2 light = normalize(vec2(-0.55, -0.83));
  float toward = dot(n, light);
  float rim = 1.0 - smoothstep(0.0, 3.2, -d);
  float rim2 = 1.0 - smoothstep(0.0, 9.0, -d);
  if (u_cover.w < 0.5) {
    // no artwork behind (the video lies there and the page cannot read it): a translucent dark panel that the video shows
    // through, with the same lit rim, bevel glow and top highlight as the lens
    float body = 0.70 + 0.12 * pow(1.0 - depth, 2.0);
    float glow = rim * (0.30 + 0.75 * max(toward, 0.0)) + rim * 0.20 * max(-toward, 0.0) + rim2 * 0.10 * max(toward, 0.0)
               + pow(1.0 - depth, 3.0) * (0.06 + 0.12 * max(toward, 0.0))
               + 0.05 * (1.0 - smoothstep(0.0, 160.0, p.y)) * smoothstep(0.0, 6.0, -d);
    float alpha = clamp(body + glow, 0.0, 1.0);
    vec3 pre = min(vec3(0.05, 0.06, 0.09) * body + vec3(glow), vec3(alpha));
    gl_FragColor = vec4(pre, alpha) * aa;
    return;
  }
  vec2 at = u_origin + p;
  vec3 col;
  col.r = frosted(at + shift * (1.0 + disp), u_look2.x).r;
  col.g = frosted(at + shift, u_look2.x).g;
  col.b = frosted(at + shift * (1.0 - disp), u_look2.x).b;
  // tint: darker for the text, a lift towards white
  col = mix(col, vec3(0.05, 0.06, 0.09), u_look2.y);
  col += u_look2.z;
  col += rim * (0.30 + 0.75 * max(toward, 0.0)) + rim * 0.20 * max(-toward, 0.0) + rim2 * 0.10 * max(toward, 0.0);
  // the bevel: the lens gathers light, so the band along the edge is brighter, more on the lit side
  col += pow(1.0 - depth, 3.0) * (0.10 + 0.16 * max(toward, 0.0));
  // the top edge of the interior catches a little more
  col += 0.05 * (1.0 - smoothstep(0.0, 160.0, p.y)) * smoothstep(0.0, 6.0, -d);
  gl_FragColor = vec4(clamp(col, 0.0, 1.0) * aa, aa);
}`;
