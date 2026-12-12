// Liquid glass, fragment stage (GLSL ES 1.00, WebGL 1). A drop of glass with a flat top: the picture behind it is not disturbed
// inside the inner border and is bent, split and frosted more and more from the inner border to the outer one (the edge).
// profile() has the same formula as edgeProfile() in liquid-glass.ts, which the unit tests check.
precision highp float;
varying vec2 v_pos;
uniform sampler2D u_tex;   // the artwork (RGBA), or the luma plane of the video frame
uniform sampler2D u_uv;    // the interleaved chroma plane of the video frame (luminance + alpha = first + second byte)
uniform vec2 u_size;      // the panel, px
uniform vec2 u_origin;    // its top left corner on the page, px
uniform vec4 u_cover;     // scale, offset x, offset y of the picture on the page
uniform vec2 u_image;     // picture size, px (the size the fit was computed for)
uniform vec4 u_look;      // radius, bezel, strength, dispersion
uniform vec4 u_look2;     // frost at the inner border, frost at the outer border, darken, lift
uniform float u_hide;     // 0 draws the glass as it is, 1 not at all (the fade of its element); an unset uniform is 0
uniform vec2 u_mode;      // source: 0 none, 1 artwork, 2 video, 3 the page as rendered before a dialog opened; 1 when the video plane is PQ coded
uniform float u_osd;      // source 2: how strongly the two dark gradients of the player controls are put over the picture (the opacity of the controls); 0 is none, an unset uniform is 0
uniform vec4 u_scrim;     // source 3: the colour and the opacity of the scrim that the dialog puts over the page (the picture was taken before it)
uniform vec3 u_yuv;       // video plane: 1 when the chroma is V first (NV21), 1 for full range, matrix 0 BT.601, 1 BT.709, 2 BT.2020
vec3 scrimmed(vec3 c, vec2 q) {
  vec3 ink = vec3(6.0, 7.0, 10.0) / 255.0;
  c = mix(c, ink, 0.7 * (1.0 - smoothstep(0.0, 220.0, q.y)));
  float t = clamp((q.y - 480.0) / 600.0, 0.0, 1.0);
  c = mix(c, ink, t < 0.55 ? 0.88 * t / 0.55 : mix(0.88, 1.0, (t - 0.55) / 0.45));
  float x = q.x / 1920.0;
  float a = x < 0.3 ? mix(0.96, 0.72, x / 0.3) : x < 0.62 ? mix(0.72, 0.18, (x - 0.3) / 0.32) : mix(0.18, 0.0, (x - 0.62) / 0.38);
  return mix(c, ink, a);
}
vec3 pq_to_sdr(vec3 c) {
  vec3 p = pow(clamp(c, 0.0, 1.0), vec3(1.0 / 78.84375));
  vec3 num = max(p - 0.8359375, 0.0);
  vec3 den = 18.8515625 - 18.6875 * p;
  vec3 nits = pow(num / den, vec3(1.0 / 0.1593017578125)) * 10000.0;
  // HDR10 is BT.2020: to the primaries of the SDR display (BT.709), in linear light
  const mat3 bt2020_to_709 = mat3(1.6605, -0.1246, -0.0182, -0.5876, 1.1329, -0.1006, -0.0728, -0.0083, 1.1187);
  nits = max(bt2020_to_709 * nits, 0.0);
  // 203 nits (the HDR reference white of BT.2408) is SDR white. The curve is applied to the largest channel and the other two follow in
  // proportion, so that the colour keeps its hue and its saturation: linear up to a knee at 0.7 of SDR white, above it the highlights roll
  // off smoothly towards 1.0
  vec3 x = nits / 203.0;
  const float knee = 0.7;
  float m = max(max(x.r, x.g), x.b);
  float over = max(m - knee, 0.0) / (1.0 - knee);
  float mapped_m = m <= knee ? m : knee + (1.0 - knee) * (1.0 - exp(-over));
  vec3 mapped = x * (mapped_m / max(m, 1e-6));
  return pow(clamp(mapped, 0.0, 1.0), vec3(1.0 / 2.2));
}
// the video frame as the decoder wrote it (8-bit NV12 or NV21 planes) to R'G'B': range expansion and the matrix of the stream
vec3 video_rgb(vec2 uv) {
#ifdef VIDEO_IS_RGB
  // the shell hands over the decoded R'G'B' picture in u_tex
  return texture2D(u_tex, uv).rgb;
#else
  float y = texture2D(u_tex, uv).r;
  vec2 c = texture2D(u_uv, uv).ra;
  if (u_yuv.x > 0.5) c = c.yx;
  if (u_yuv.y < 0.5) { y = (y - 16.0 / 255.0) * (255.0 / 219.0); c = (c - 128.0 / 255.0) * (255.0 / 224.0); } else { c = c - 128.0 / 255.0; }
  float cb = c.x, cr = c.y;
  vec3 rgb;
  if (u_yuv.z < 0.5)      rgb = vec3(y + 1.402 * cr, y - 0.344136 * cb - 0.714136 * cr, y + 1.772 * cb);
  else if (u_yuv.z < 1.5) rgb = vec3(y + 1.5748 * cr, y - 0.187324 * cb - 0.468124 * cr, y + 1.8556 * cb);
  else                    rgb = vec3(y + 1.4746 * cr, y - 0.164553 * cb - 0.571353 * cr, y + 1.8814 * cb);
  return clamp(rgb, 0.0, 1.0);
#endif
}
float sdRound(vec2 p, vec2 half_size, float r) {
  vec2 q = abs(p) - half_size + r;
  return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}
// the disturbance: 0 at the inner border s = 0 with zero slope and zero curvature (no crease where the flat top meets the bevel), 1 at the outer border s = 1 (edgeProfile in liquid-glass.ts)
const float LENS = 0.03;
float profile(float s) {
  return 0.4 * s * s * s + 0.6 * pow(s, 8.0);
}
// the two dark gradients that the controls of the player draw over the video (the top 320 px and the bottom 440 px of the page), so that the glass
// bends the picture as dimmed as its surroundings
vec3 osd_scrim(vec3 c, vec2 q) {
  vec3 ink = vec3(6.0, 7.0, 10.0) / 255.0;
  float top = 0.7 * (1.0 - clamp(q.y / 320.0, 0.0, 1.0));
  float t = clamp((q.y - 640.0) / 440.0, 0.0, 1.0);
  float bottom = t < 0.55 ? 0.88 * t / 0.55 : mix(0.88, 1.0, (t - 0.55) / 0.45);
  c = mix(c, ink, top * u_osd);
  return mix(c, ink, bottom * u_osd);
}
vec3 background(vec2 page) {
  vec2 uv = ((page - u_cover.yz) / u_cover.x) / u_image;
  if (u_mode.x > 2.5) {
    // the page as it was before a dialog opened, at the size of the display; the scrim of the dialog is mixed in
    vec3 c = texture2D(u_tex, clamp(uv, 0.001, 0.999)).rgb;
    return mix(c, u_scrim.rgb, u_scrim.a);
  }
  if (u_mode.x > 1.5) {
    // the video: bars outside the picture, no page scrims
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) return vec3(0.0);
    vec3 c = video_rgb(clamp(uv, 0.002, 0.998));
    if (u_mode.y > 0.5) c = pq_to_sdr(c);
    return u_osd > 0.0 ? osd_scrim(c, page) : c;
  }
  vec3 c = texture2D(u_tex, clamp(uv, 0.001, 0.999)).rgb;
  return scrimmed(c, page);
}
// a ring of taps around the position: the frost. The offsets are the golden angle spread evenly over the unit disc, written out so
// that no tap needs a sin, a cos or a sqrt.
vec3 frosted7(vec2 page, float radius) {
  vec3 sum = background(page) * 2.0;
  sum += background(page + vec2(0.28868, 0.00000) * radius);
  sum += background(page + vec2(-0.36868, 0.33775) * radius);
  sum += background(page + vec2(0.05643, -0.64303) * radius);
  sum += background(page + vec2(0.46470, 0.60612) * radius);
  sum += background(page + vec2(-0.85279, -0.15085) * radius);
  sum += background(page + vec2(0.80783, -0.51388) * radius);
  return sum / 8.0;
}
vec3 frosted4(vec2 page, float radius) {
  vec3 sum = background(page);
  sum += background(page + vec2(0.33694, 0.23051) * radius);
  sum += background(page + vec2(-0.70003, 0.09981) * radius);
  sum += background(page + vec2(0.57934, -0.70548) * radius);
  return sum / 4.0;
}
void main() {
  vec2 p = vec2(v_pos.x, 1.0 - v_pos.y) * u_size;      // px in the panel, y down
  vec2 c = p - 0.5 * u_size;
  vec2 hs = 0.5 * u_size;
  float radius = u_look.x, bezel = u_look.y, strength = u_look.z, disp = u_look.w;
  float d = sdRound(c, hs, radius);                      // negative inside
  float aa = 1.0 - smoothstep(-1.0, 1.0, d);
  if (aa <= 0.0) { gl_FragColor = vec4(0.0); return; }
  // the field of the disturbance (its direction and its depth) comes from a corner radius that is at least the bevel: with a
  // tighter corner the direction would flip along the diagonals of the corners inside the zone where the picture is bent
  float rf = min(max(radius, bezel), min(hs.x, hs.y));
  float df = sdRound(c, hs, rf);
  vec2 e = vec2(1.5, 0.0);
  vec2 n = normalize(vec2(sdRound(c + e.xy, hs, rf) - sdRound(c - e.xy, hs, rf),
                          sdRound(c + e.yx, hs, rf) - sdRound(c - e.yx, hs, rf)) + 1e-4);   // outward
  float s = 1.0 - clamp(-df / bezel, 0.0, 1.0);          // 0 inside the inner border (flat top), 1 at the edge
  float bend = profile(s);
  // light from the top left: a bright thin rim, a soft one on the far side, a glow in the bevel
  vec2 light = normalize(vec2(-0.55, -0.83));
  float toward = dot(n, light);
  float rim = 1.0 - smoothstep(0.0, 3.2, -d);
  float rim2 = 1.0 - smoothstep(0.0, 9.0, -d);
  float glow = rim * (0.30 + 0.75 * max(toward, 0.0)) + rim * 0.20 * max(-toward, 0.0) + rim2 * 0.10 * max(toward, 0.0)
             + pow(s, 3.0) * (0.06 + 0.12 * max(toward, 0.0))
             + 0.05 * (1.0 - smoothstep(0.0, 160.0, p.y)) * smoothstep(0.0, 6.0, -d);
  if (u_mode.x < 0.5) {
    // nothing to bend: a translucent dark panel that the video shows through, with the same rim and glow
    float body = 0.70 + 0.12 * s * s;
    float alpha = clamp(body + glow, 0.0, 1.0);
    vec3 pre = min(vec3(0.05) * body + vec3(glow), vec3(alpha));
    gl_FragColor = vec4(pre, alpha) * aa * (1.0 - u_hide);
    return;
  }
  // the picture is seen from beyond the edge: at the rim it is pulled in from outside, the more the nearer the edge
  vec2 shift = n * bend * strength;
  float frost = mix(u_look2.x, u_look2.y, bend);
  // a gentle lens over the whole panel (the picture is a little larger inside it): the middle keeps a small disturbance that grows
  // smoothly into the bevel, so there is no edge where the picture starts to move
  vec2 at = u_origin + p - c * LENS;
  vec3 col;
  if (bend < 0.004) {
    // the flat top: the picture is not disturbed and the frost is a pixel or two, which one bilinear tap gives
    col = background(at);
  } else if (bend < 0.08) {
    // the start of the bevel: shifted a little, the frost still small: one tap per channel
    col = vec3(background(at + shift * (1.0 + disp)).r, background(at + shift).g, background(at + shift * (1.0 - disp)).b);
  } else {
    // the edge: the green channel with the full ring, red and blue, which carry the colour fringe, with a smaller one
    col.r = frosted4(at + shift * (1.0 + disp), frost).r;
    col.g = frosted7(at + shift, frost).g;
    col.b = frosted4(at + shift * (1.0 - disp), frost).b;
  }
  // the tint is neutral over the video, so that it does not put a cast on the picture; the artwork and the page keep their navy
  vec3 tint = (u_mode.x > 1.5 && u_mode.x < 2.5) ? vec3(0.05) : vec3(0.05, 0.06, 0.09);
  col = mix(col, tint, u_look2.z);
  col += u_look2.w;
  col += glow;
  gl_FragColor = vec4(clamp(col, 0.0, 1.0) * aa, aa) * (1.0 - u_hide);
}
