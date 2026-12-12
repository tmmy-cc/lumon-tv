import { test } from "node:test";
import assert from "node:assert/strict";
import { coverFit, FRAGMENT } from "./liquid-glass.ts";

test("coverFit fills the page and centres the overflow", () => {
  const f = coverFit({ w: 3840, h: 2160 }, { w: 1920, h: 1080 });
  assert.equal(f.scale, 0.5);
  assert.equal(f.x, 0);
  const g = coverFit({ w: 1000, h: 1000 }, { w: 1920, h: 1080 });
  assert.equal(g.scale, 1.92);
  assert.equal(g.y, (1080 - 1920) / 2);
});

test("the fragment shader has an entry point and the uniforms the component sets", () => {
  for (const name of ["void main", "u_tex", "u_size", "u_origin", "u_cover", "u_image", "u_look", "u_look2"]) assert.ok(FRAGMENT.includes(name), name);
});
