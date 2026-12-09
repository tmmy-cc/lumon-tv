import assert from "node:assert/strict";
import { ACTIONS, firstChar, focusedItem, itemsOf, keyboardKey, moveKeyboard, newKeyboard, pressKey, type KbState } from "./keyboard-logic.ts";

const press = (kb: KbState): KbState => pressKey(kb).kb;
const right = (kb: KbState, n = 1): KbState => { for (let i = 0; i < n; i++) kb = moveKeyboard(kb, "ArrowRight"); return kb; };
const left = (kb: KbState, n = 1): KbState => { for (let i = 0; i < n; i++) kb = moveKeyboard(kb, "ArrowLeft"); return kb; };
/** Moves the focus to an item of the current set. */
const focus = (kb: KbState, item: string): KbState => {
  const index = itemsOf(kb).indexOf(item);
  assert.ok(index >= 0, `no item ${item}`);
  return { ...kb, index };
};
import { test } from "node:test";

test("the focus starts on the first character, after the actions", () => {
  const kb = newKeyboard("User name", "user", "", false);
  assert.equal(focusedItem(kb), "a");
  assert.deepEqual(itemsOf(kb).slice(0, 3), [...ACTIONS]);
});

test("choosing with left and right and selecting adds characters", () => {
  let kb = newKeyboard("User name", "user", "", false);
  kb = press(right(kb, 7)); // h
  kb = press(right(kb, 3)); // k
  assert.equal(kb.text, "hk");
  kb = press(left(kb, 100)); // clamped to the first item, Done... but the focus moved, press only adds
  assert.equal(focusedItem(kb), "Done");
});

test("up and down switch between lowercase, uppercase, digits and symbols and keep the place", () => {
  let kb = right(newKeyboard("x", "user", "", false), 2); // c
  assert.equal(focusedItem(kb), "c");
  kb = moveKeyboard(kb, "ArrowDown");
  assert.equal(focusedItem(kb), "C");
  kb = moveKeyboard(kb, "ArrowDown");
  assert.equal(focusedItem(kb), "2", "digits are shorter: the same place");
  kb = moveKeyboard(kb, "ArrowDown");
  assert.equal(kb.set, 3);
  kb = moveKeyboard(kb, "ArrowDown");
  assert.equal(kb.set, 0, "it wraps around");
  assert.equal(moveKeyboard(newKeyboard("x", "user", "", false), "ArrowUp").set, 3);
});

test("a long jump onto a short set stays inside it", () => {
  let kb = { ...newKeyboard("x", "user", "", false), index: itemsOf(newKeyboard("x", "user", "", false)).length - 1 }; // z
  kb = moveKeyboard(kb, "ArrowDown");
  kb = moveKeyboard(kb, "ArrowDown");
  assert.equal(focusedItem(kb), "9");
});

test("on an action the focus stays when the set changes", () => {
  let kb = { ...newKeyboard("x", "user", "", false), index: 1 };
  kb = moveKeyboard(kb, "ArrowDown");
  assert.equal(focusedItem(kb), "⌫");
});

test("delete, space and done", () => {
  let kb = { ...newKeyboard("x", "user", "ab", false) };
  kb = press(focus(kb, "␣"));
  assert.equal(kb.text, "ab ");
  kb = press(focus(kb, "⌫"));
  kb = press(focus(kb, "⌫"));
  assert.equal(kb.text, "a");
  assert.equal(pressKey(focus(kb, "Done")).done, true);
});

test("address fields have the scheme shortcuts, other fields do not", () => {
  const url = newKeyboard("Server address", "url", "", false);
  assert.ok(itemsOf(url).includes("https://") && itemsOf(url).includes(".com"));
  assert.equal(focusedItem(url), "a");
  assert.equal(firstChar(url), 6);
  let kb = press(focus(url, "https://"));
  kb = press(focus(kb, "h"));
  assert.equal(kb.text, "https://h");
  assert.ok(!itemsOf(newKeyboard("User name", "user", "", false)).includes("https://"));
});

test("the symbols include what addresses, tokens and passwords need", () => {
  const kb = { ...newKeyboard("x", "password", "", false), set: 3 };
  for (const c of [".", "-", "_", "/", ":", "@", "#", "!", "&", "+"]) assert.ok(itemsOf(kb).includes(c), c);
});

test("a pad: arrows choose, Enter selects, Escape deletes and closes when empty", () => {
  let r = keyboardKey(newKeyboard("x", "user", "", false), "Enter");
  assert.ok(r !== "close");
  let kb = (r as { kb: KbState }).kb;
  assert.equal(kb.text, "a");
  r = keyboardKey(kb, "ArrowRight");
  r = keyboardKey((r as { kb: KbState }).kb, "Enter");
  assert.equal((r as { kb: KbState }).kb.text, "ab");
  r = keyboardKey((r as { kb: KbState }).kb, "Escape");
  r = keyboardKey((r as { kb: KbState }).kb, "Escape");
  assert.equal((r as { kb: KbState }).kb.text, "");
  assert.equal(keyboardKey((r as { kb: KbState }).kb, "Escape"), "close");
});

test("a physical keyboard types characters and Enter finishes", () => {
  let r = keyboardKey(newKeyboard("x", "user", "", false), "a");
  r = keyboardKey((r as { kb: KbState }).kb, "B");
  assert.equal((r as { kb: KbState }).kb.text, "aB");
  r = keyboardKey((r as { kb: KbState }).kb, "Backspace");
  assert.equal((r as { kb: KbState }).kb.text, "a");
  r = keyboardKey((r as { kb: KbState }).kb, "Enter");
  assert.ok(r !== "close" && r.done);
});
