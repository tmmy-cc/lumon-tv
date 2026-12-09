import assert from "node:assert/strict";
import { test } from "node:test";
import { focusedKey, keyboardKey, keyboardRows, moveKeyboard, newKeyboard, pressKey, type KbState } from "./keyboard-logic.ts";

const at = (kb: KbState, key: string): KbState => {
  for (let r = 0; r < keyboardRows(kb).length; r++) {
    const c = keyboardRows(kb)[r].indexOf(key);
    if (c >= 0) return { ...kb, row: r, col: c };
  }
  throw new Error(`no key ${key}`);
};
const type = (kb: KbState, key: string): KbState => pressKey(at(kb, key)).kb;

test("typing letters, with shift for one letter only", () => {
  let kb = newKeyboard("Server", "url", "", false);
  kb = type(kb, "h");
  kb = type(kb, "⇧");
  kb = type(kb, "t");
  kb = type(kb, "p");
  assert.equal(kb.text, "hTp");
  assert.equal(kb.shift, false);
});

test("the symbol page has the characters of an address and a password", () => {
  let kb = newKeyboard("x", "url", "", false);
  kb = type(kb, "123");
  assert.ok(kb.symbols);
  kb = type(kb, "@");
  kb = type(kb, "#");
  assert.equal(kb.text, "@#");
  kb = type(kb, "abc");
  assert.ok(!kb.symbols);
  // the address characters are on the letter page too
  for (const c of [".", "/", ":", "-"]) assert.ok(keyboardRows(kb).flat().includes(c), c);
});

test("space, backspace and done", () => {
  let kb = newKeyboard("x", "user", "ab", false);
  kb = type(kb, "space");
  assert.equal(kb.text, "ab ");
  kb = type(kb, "⌫");
  kb = type(kb, "⌫");
  assert.equal(kb.text, "a");
  assert.deepEqual(pressKey(at(kb, "Done")).done, true);
});

test("the cursor moves between rows of different widths by position", () => {
  let kb = { ...newKeyboard("x", "u", "", false), row: 3, col: 9 }; // ":" at the right end of the letters
  kb = moveKeyboard(kb, "ArrowDown");
  assert.equal(focusedKey(kb), "Done", "the right end of the last row");
  kb = moveKeyboard(kb, "ArrowUp");
  assert.equal(kb.row, 3);
  assert.equal(focusedKey(kb), ":");
  const left = moveKeyboard({ ...kb, col: 0 }, "ArrowDown");
  assert.equal(focusedKey(left), "⇧");
  const middle = moveKeyboard({ ...kb, col: 4 }, "ArrowDown");
  assert.equal(focusedKey(middle), "space");
  // the edges stay put
  assert.equal(moveKeyboard({ ...kb, row: 0 }, "ArrowUp").row, 0);
  assert.equal(moveKeyboard({ ...kb, col: 0 }, "ArrowLeft").col, 0);
});

test("a pad: arrows move, Enter presses, Escape deletes and closes when empty", () => {
  let kb = { ...newKeyboard("x", "u", "", false), row: 1, col: 0 };
  let r = keyboardKey(kb, "Enter");
  assert.ok(r !== "close" && r.kb.text === "q");
  kb = (r as { kb: KbState }).kb;
  r = keyboardKey(kb, "ArrowRight");
  r = keyboardKey((r as { kb: KbState }).kb, "Enter");
  assert.equal((r as { kb: KbState }).kb.text, "qw");
  r = keyboardKey((r as { kb: KbState }).kb, "Escape");
  assert.equal((r as { kb: KbState }).kb.text, "q");
  r = keyboardKey((r as { kb: KbState }).kb, "Escape");
  assert.equal(r === "close", false, "one character was left");
  r = keyboardKey((r as { kb: KbState }).kb, "Escape");
  assert.equal(r, "close");
});

test("a physical keyboard types characters and Enter finishes", () => {
  let r = keyboardKey(newKeyboard("x", "u", "", false), "a");
  r = keyboardKey((r as { kb: KbState }).kb, "B");
  assert.equal((r as { kb: KbState }).kb.text, "aB");
  r = keyboardKey((r as { kb: KbState }).kb, "Backspace");
  assert.equal((r as { kb: KbState }).kb.text, "a");
  r = keyboardKey((r as { kb: KbState }).kb, "Enter");
  assert.ok(r !== "close" && r.done);
});
