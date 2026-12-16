import assert from "node:assert/strict";
import { test } from "node:test";
import { choicesFor, powerStep } from "./power-logic.ts";

const all = ["poweroff", "reboot", "kodi"];

test("the dialog lists power off and restart as far as the server offers them, both before it has answered", () => {
  assert.deepEqual(choicesFor(null).map((c) => c.id), ["poweroff", "reboot"]);
  assert.deepEqual(choicesFor(all).map((c) => c.id), ["poweroff", "reboot"], "Exit to Kodi is not offered");
  assert.deepEqual(choicesFor(["reboot"]).map((c) => c.id), ["reboot"]);
});

test("up and down stay inside the actions", () => {
  assert.equal(powerStep(0, "", all, "ArrowUp").row, 0);
  assert.equal(powerStep(0, "", all, "ArrowDown").row, 1);
  assert.equal(powerStep(1, "", all, "ArrowDown").row, 1, "Restart is the last row");
});

test("Enter on an action chooses it", () => {
  assert.deepEqual(powerStep(1, "", all, "Enter"), { row: 1, chosen: "reboot", close: false });
  assert.equal(powerStep(0, "", [], "Enter").close, true, "without actions Enter closes");
});

test("Escape closes, and once an action is chosen no key does anything", () => {
  assert.equal(powerStep(0, "", all, "Escape").close, true);
  assert.deepEqual(powerStep(0, "poweroff", all, "Escape"), { row: 0, chosen: "poweroff", close: false });
  assert.deepEqual(powerStep(0, "poweroff", all, "Enter"), { row: 0, chosen: "poweroff", close: false });
});
