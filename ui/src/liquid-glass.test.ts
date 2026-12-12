import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { borderPosition, containFit, coverFit, defaultLook, dimToDarken, edgeProfile, lookFor } from "./liquid-glass.ts";

const frag = readFileSync(new URL("./shaders/glass.frag", import.meta.url), "utf8");
const vert = readFileSync(new URL("./shaders/glass.vert", import.meta.url), "utf8");

test("coverFit fills the page and centres the overflow", () => {
  const f = coverFit({ w: 3840, h: 2160 }, { w: 1920, h: 1080 });
  assert.equal(f.scale, 0.5);
  assert.equal(f.x, 0);
  const g = coverFit({ w: 1000, h: 1000 }, { w: 1920, h: 1080 });
  assert.equal(g.scale, 1.92);
  assert.equal(g.y, (1080 - 1920) / 2);
});

test("containFit puts a wide film inside the page with bars above and below", () => {
  const f = containFit({ w: 3840, h: 1606 }, { w: 1920, h: 1080 });
  assert.equal(f.scale, 0.5);
  assert.equal(f.x, 0);
  assert.equal(f.y, (1080 - 1606 * 0.5) / 2);
  const tall = containFit({ w: 1000, h: 2000 }, { w: 1920, h: 1080 });
  assert.equal(tall.scale, 0.54);
  assert.ok(tall.x > 0 && tall.y === 0);
});

test("the disturbance is zero at the inner border, grows towards the edge and never falls", () => {
  assert.equal(edgeProfile(0), 0);
  assert.equal(edgeProfile(1), 1);
  let last = -1;
  for (let i = 0; i <= 100; i++) {
    const v = edgeProfile(i / 100);
    assert.ok(v >= last, `falls at ${i}`);
    last = v;
  }
  // the slope at the inner border is zero: the flat top meets the bevel without a seam
  assert.ok(edgeProfile(0.01) < 0.0001);
  // and no curvature either: the profile stays below a cubic near the start
  assert.ok(edgeProfile(0.1) < 0.0005 && edgeProfile(0.2) < 0.0035);
  // steeper near the rim than at the start of the bevel
  assert.ok(edgeProfile(1) - edgeProfile(0.9) > 4 * (edgeProfile(0.5) - edgeProfile(0.4)));
});

test("the position along the bevel is 0 inside the inner border and 1 at the edge", () => {
  assert.equal(borderPosition(0, 100), 1);
  assert.equal(borderPosition(50, 100), 0.5);
  assert.equal(borderPosition(100, 100), 0);
  assert.equal(borderPosition(400, 100), 0);
  assert.equal(borderPosition(-5, 100), 1);
});

test("the shader uses the same profile as edgeProfile", () => {
  assert.match(frag, /float profile\(float s\) \{\s*return 0\.4 \* s \* s \* s \+ 0\.6 \* pow\(s, 8\.0\);/);
});

test("the shader files have their entry points and the uniforms the renderer sets", () => {
  assert.match(vert, /void main/);
  assert.match(frag, /void main/);
  for (const name of ["u_tex", "u_uv", "u_size", "u_origin", "u_cover", "u_image", "u_look", "u_look2", "u_mode", "u_yuv", "u_hide"]) assert.ok(frag.includes(`uniform`) && frag.includes(name), name);
});

test("the bevel is 25 % of the object's shorter side and the shift follows it", () => {
  const menu = lookFor(640, 230, 28);
  assert.ok(Math.abs(menu.bezel - 0.25 * 230) < 1e-9);
  assert.ok(Math.abs(menu.strength / menu.bezel - defaultLook.strength / defaultLook.bezel) < 1e-9);
  const big = lookFor(1500, 900, 48);
  assert.ok(Math.abs(big.bezel - 225) < 1e-9);
  // the flat top is what is left inside the inner border: half of the shorter side
  assert.ok(Math.abs((230 - 2 * menu.bezel) / 230 - 0.5) < 1e-9);
  assert.ok(lookFor(40, 40, 48).radius <= 20);
});

test("the HDR tone mapping converts BT.2020 to BT.709 before the display curve", () => {
  assert.match(frag, /bt2020_to_709 \* nits/);
});

test("the glass dimming runs from the tuned look to a dark glass", () => {
  assert.equal(dimToDarken(0), 0.24);
  assert.equal(dimToDarken(100), 0.74);
  assert.equal(dimToDarken(50), 0.49);
  assert.equal(dimToDarken(-20), 0.24);
  assert.equal(dimToDarken(400), 0.74);
  assert.equal(dimToDarken(NaN), 0.24);
  let last = 0;
  for (let p = 0; p <= 100; p += 10) { assert.ok(dimToDarken(p) >= last); last = dimToDarken(p); }
});

test("the whole panel carries a small lens, so that the middle is not perfectly flat", () => {
  assert.match(frag, /const float LENS = 0\.0\d+;/);
  assert.match(frag, /vec2 at = u_origin \+ p - c \* LENS;/);
});
