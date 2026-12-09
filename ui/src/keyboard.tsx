/** The on-screen keyboard as drawn: the logic is in keyboard-logic.ts. */
import { keyboardRows, lastRowWidths, type KbState } from "./keyboard-logic";

export { keyboardKey, newKeyboard, type KbState } from "./keyboard-logic";

export function Keyboard({ kb }: { kb: KbState }) {
  const rows = keyboardRows(kb);
  const shown = kb.secret ? "•".repeat(kb.text.length) : kb.text;
  const unit = 128;
  const gap = 12;
  return (
    <div className="kb">
      <div className="kb-label">{kb.label}</div>
      <div className="kb-field">{shown}<i className="caret" /></div>
      {rows.map((row, r) => {
        const last = r === rows.length - 1;
        let x = 0;
        return row.map((key, c) => {
          const w = (last ? lastRowWidths[c] : 1) * unit - gap;
          const left = x;
          x += (last ? lastRowWidths[c] : 1) * unit;
          const text = !last && kb.shift && /[a-z]/.test(key) ? key.toUpperCase() : key;
          const state = key === "⇧" && kb.shift ? "on" : "";
          return (
            <div key={`${r}-${c}`} className={["key", kb.row === r && kb.col === c ? "f" : "", state, last ? "special" : ""].join(" ").trim()}
              style={{ left, top: 200 + r * 108, width: w }}>
              {text}
            </div>
          );
        });
      })}
    </div>
  );
}
