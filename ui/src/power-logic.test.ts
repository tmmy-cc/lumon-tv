import assert from "node:assert/strict";
import { test } from "node:test";
import { choicesFor, powerStep } from "./power-logic.ts";

const all = ["poweroff", "reboot", "kodi"];

test("the dialog lists the actions the server offers, all of them before it has answered", () => {
  assert.deepEqual(choicesFor(null).map((c) => c.id), all);
  assert.deepEqual(choicesFor(["kodi", "poweroff"]).map((c) => c.id), ["poweroff", "kodi"]);
});

test("up and down stay inside the actions and the Cancel row after them", () => {
  assert.equal(powerStep(0, "", all, "ArrowUp").row, 0);
  assert.equal(powerStep(0, "", all, "ArrowDown").row, 1);
  assert.equal(powerStep(3, "", all, "ArrowDown").row, 3, "Cancel is the last row");
});

test("Enter on an action chooses it and Enter on Cancel closes", () => {
  assert.deepEqual(powerStep(1, "", all, "Enter"), { row: 1, chosen: "reboot", close: false });
  assert.deepEqual(powerStep(3, "", all, "Enter"), { row: 3, chosen: "", close: true });
  assert.equal(powerStep(2, "", ["poweroff"], "Enter").close, true, "with one action the second row is Cancel");
});

test("Escape closes, and once an action is chosen no key does anything", () => {
  assert.equal(powerStep(0, "", all, "Escape").close, true);
  assert.deepEqual(powerStep(0, "poweroff", all, "Escape"), { row: 0, chosen: "poweroff", close: false });
  assert.deepEqual(powerStep(0, "poweroff", all, "Enter"), { row: 0, chosen: "poweroff", close: false });
});
