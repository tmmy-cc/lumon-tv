/** The on-screen keyboard's layout, navigation and typing, as pure functions (the component is in keyboard.tsx). */

export type KbState = {
  /** What is being typed, shown above the keys. */
  label: string;
  /** The field the text goes to when the keyboard is closed with Done. */
  target: string;
  text: string;
  secret: boolean;
  shift: boolean;
  symbols: boolean;
  row: number;
  col: number;
  /** Printable keys came from a physical keyboard: Enter then finishes the text. */
  physical: boolean;
};

const letters = [
  ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
  ["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"],
  ["a", "s", "d", "f", "g", "h", "j", "k", "l", "-"],
  ["z", "x", "c", "v", "b", "n", "m", ".", "/", ":"],
];
const symbols = [
  ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
  ["!", "@", "#", "$", "%", "^", "&", "*", "(", ")"],
  ["_", "+", "=", "~", "`", "'", "\"", ";", ",", "?"],
  ["<", ">", "[", "]", "{", "}", "|", "\\", "-", "/"],
];
const lastRow = (kb: KbState) => ["⇧", kb.symbols ? "abc" : "123", "space", "⌫", "Done"];
/** Widths of the keys of the last row, in key units. */
export const lastRowWidths = [1.5, 1.5, 4.5, 1.5, 1];

export const keyboardRows = (kb: KbState): string[][] => [...(kb.symbols ? symbols : letters), lastRow(kb)];

export const newKeyboard = (label: string, target: string, text: string, secret: boolean): KbState => ({
  label, target, text, secret, shift: false, symbols: false, row: 1, col: 0, physical: false,
});

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

/** The label of the key under the cursor. */
export const focusedKey = (kb: KbState): string => keyboardRows(kb)[kb.row][kb.col];

/** Moves the cursor; moving between rows of different lengths keeps the horizontal position. */
export function moveKeyboard(kb: KbState, key: string): KbState {
  const rows = keyboardRows(kb);
  if (key === "ArrowLeft") return { ...kb, col: clamp(kb.col - 1, 0, rows[kb.row].length - 1) };
  if (key === "ArrowRight") return { ...kb, col: clamp(kb.col + 1, 0, rows[kb.row].length - 1) };
  if (key === "ArrowUp" || key === "ArrowDown") {
    const row = clamp(kb.row + (key === "ArrowUp" ? -1 : 1), 0, rows.length - 1);
    if (row === kb.row) return kb;
    // the last row has other key widths: use the middle of the key, as a fraction of the row
    const position = (r: number, c: number) => {
      if (r !== rows.length - 1) return (c + 0.5) / rows[r].length;
      const total = lastRowWidths.reduce((a, b) => a + b, 0);
      return (lastRowWidths.slice(0, c).reduce((a, b) => a + b, 0) + lastRowWidths[c] / 2) / total;
    };
    const target = position(kb.row, kb.col);
    let best = 0;
    for (let c = 0; c < rows[row].length; c++) {
      if (Math.abs(position(row, c) - target) < Math.abs(position(row, best) - target)) best = c;
    }
    return { ...kb, row, col: best };
  }
  return kb;
}

export type Typed = { kb: KbState; done?: boolean };

const typeChar = (kb: KbState, char: string): KbState => ({
  ...kb,
  text: kb.text + (kb.shift ? char.toUpperCase() : char),
  // the shift key is for one letter
  shift: false,
});

/** Presses the key under the cursor. `done` is true when the text is final. */
export function pressKey(kb: KbState): Typed {
  const key = focusedKey(kb);
  switch (key) {
    case "⇧": return { kb: { ...kb, shift: !kb.shift } };
    case "123": return { kb: { ...kb, symbols: true, row: kb.row, col: kb.col } };
    case "abc": return { kb: { ...kb, symbols: false } };
    case "space": return { kb: { ...kb, text: kb.text + " " } };
    case "⌫": return { kb: { ...kb, text: kb.text.slice(0, -1) } };
    case "Done": return { kb, done: true };
    default: return { kb: typeChar(kb, key) };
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

