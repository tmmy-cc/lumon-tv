import { test } from "node:test";
import assert from "node:assert/strict";
import { cssGlassFilter, cssGlassWanted } from "./css-glass.ts";
import { dimToDarken, lookFor, lumonGlassArgs } from "./liquid-glass.ts";

test("is enabled by default whenever WebKit supports lumon-glass() unless cssglass=0", () => {
  assert.equal(cssGlassWanted("?cssglass=1", true), true);
  assert.equal(cssGlassWanted("?x=1&cssglass=yes", true), true);
  assert.equal(cssGlassWanted("", true), true);
  assert.equal(cssGlassWanted("?video=1&state=abc", true), true);
  assert.equal(cssGlassWanted("?cssglass=1", false), false);
  assert.equal(cssGlassWanted("", false), false);
  assert.equal(cssGlassWanted("?cssglass=0", true), false);
});

test("gives WebKit the arguments that lookFor derives for any size", () => {
  const [bezel, strength, dispersion, frost, frostEdge, darken, lift] = lumonGlassArgs(0.24).split(" ").map(Number);
  for (const [w, h, r] of [[1540, 940, 48], [800, 600, 48], [60, 60, 30], [800, 420, 48]] as const) {
    const look = lookFor(w, h, r);
    const px = bezel * Math.min(w, h);
    assert.ok(Math.abs((px) - (look.bezel)) < 10 ** -3 / 2);
    assert.ok(Math.abs((strength * px) - (look.strength)) < 0.05);
    assert.ok(Math.abs((Math.max(frost, frostEdge * px)) - (look.frostEdge)) < 0.05);
    assert.equal(dispersion, look.dispersion);
    assert.equal(frost, look.frost);
    assert.equal(lift, look.lift);
    assert.equal(darken, 0.24);
  }
});

test("maps the setting Glass dimming onto the argument darken", () => {
  assert.equal(cssGlassFilter(0), `lumon-glass(${lumonGlassArgs(dimToDarken(0))})`);
  assert.ok(Math.abs((Number(cssGlassFilter(100).split(" ")[5])) - (0.74)) < 10 ** -3 / 2);
  assert.equal(cssGlassFilter(0), "lumon-glass(0.25 1.4167 0.12 2 0.1 0.24 0.03)");
});
