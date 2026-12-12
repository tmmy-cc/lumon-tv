/**
 * Text entry in the style of the Apple TV: one row of characters that scrolls under a fixed focus point.
 * Left and right choose, up and down switch between lowercase, uppercase, digits and symbols, select adds
 * the character. The first items of the row are the actions (done, delete, space), and fields that take an
 * address start with shortcuts for its scheme. Pure functions; the component is in keyboard.tsx.
 */

export type KbState = {
  /** What is being typed, shown above the field. */
  label: string;
  /** The field the text goes to when the entry is closed with Done. */
  target: string;
  text: string;
  secret: boolean;
  /** The character set: 0 lowercase, 1 uppercase, 2 digits, 3 symbols. */
  set: number;
  /** The focused item of the row. */
  index: number;
  /** Printable keys came from a physical keyboard: Enter then finishes the text. */
  physical: boolean;
};

export const setNames = ["abc", "ABC", "123", "#+="];

const lower = "abcdefghijklmnopqrstuvwxyz".split("");
const upper = lower.map((c) => c.toUpperCase());
const digits = "0123456789".split("");
const symbols = [".", "-", "_", "/", ":", "@", "#", "$", "%", "&", "*", "+", "=", "?", "!", ",", ";", "(", ")", "[", "]", "{", "}", "<", ">", "~", "'", "\"", "`", "^", "|", "\\"];
const sets = [lower, upper, digits, symbols];

/** Actions at the start of the row. */
export const ACTIONS = ["Done", "⌫", "␣"] as const;
/** Shortcuts after the actions for the fields that take a server address. */
const addressShortcuts = ["https://", "http://", ".com"];

export const isAddress = (target: string) => target === "url";

/** The items of the row: actions, shortcuts (addresses only), then the characters of the set. */
export const itemsOf = (kb: KbState): string[] => [
  ...ACTIONS,
  ...(isAddress(kb.target) ? addressShortcuts : []),
  ...sets[kb.set],
];

/** The index of the first character of a set in the row: where the focus starts. */
export const firstChar = (kb: Pick<KbState, "target">) => ACTIONS.length + (isAddress(kb.target) ? addressShortcuts.length : 0);

export const newKeyboard = (label: string, target: string, text: string, secret: boolean): KbState => {
  const kb: KbState = { label, target, text, secret, set: 0, index: 0, physical: false };
  return { ...kb, index: firstChar(kb) };
};

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

export const focusedItem = (kb: KbState): string => itemsOf(kb)[kb.index];

/** Left and right move along the row; up and down change the character set, keeping the position among the characters. */
export function moveKeyboard(kb: KbState, key: string): KbState {
  const items = itemsOf(kb);
  if (key === "ArrowLeft") return { ...kb, index: clamp(kb.index - 1, 0, items.length - 1) };
  if (key === "ArrowRight") return { ...kb, index: clamp(kb.index + 1, 0, items.length - 1) };
  if (key === "ArrowUp" || key === "ArrowDown") {
    const set = (kb.set + (key === "ArrowDown" ? 1 : sets.length - 1)) % sets.length;
    const start = firstChar(kb);
    // on a character: the same place in the new set (the sets differ in length); on an action: stay
    const index = kb.index < start ? kb.index : clamp(kb.index, start, start + sets[set].length - 1);
    return { ...kb, set, index };
  }
  return kb;
}

export type Typed = { kb: KbState; done?: boolean };

/** Selects the focused item. */
export function pressKey(kb: KbState): Typed {
  const item = focusedItem(kb);
  switch (item) {
    case "Done": return { kb, done: true };
    case "⌫": return { kb: { ...kb, text: kb.text.slice(0, -1) } };
    case "␣": return { kb: { ...kb, text: kb.text + " " } };
    default: return { kb: { ...kb, text: kb.text + item } };
  }
}

/** A key of a physical keyboard or a pad: typed text, Backspace, Enter, the arrows and Escape. */
export function keyboardKey(kb: KbState, key: string): Typed | "close" {
  if (key.length === 1) return { kb: { ...kb, text: kb.text + key, physical: true } };
  if (key === "Backspace") return { kb: { ...kb, text: kb.text.slice(0, -1) } };
  if (key === "Escape") return kb.text.length === 0 ? "close" : { kb: { ...kb, text: kb.text.slice(0, -1) } };
  if (key === "Enter") return kb.physical ? { kb, done: true } : pressKey(kb);
  return { kb: moveKeyboard(kb, key) };
}
