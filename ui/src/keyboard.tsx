/** The text entry as drawn: a field and one row of characters that scrolls under a fixed focus point. The logic is in keyboard-logic.ts. */
import { focusedItem, itemsOf, setNames, ACTIONS, type KbState } from "./keyboard-logic";
import { t } from "./locale";

export { keyboardKey, newKeyboard, type KbState } from "./keyboard-logic";

/** Width of one item of the row, in pixels. */
const ITEM = 150;

export function Keyboard({ kb }: { kb: KbState }) {
  const items = itemsOf(kb);
  const shown = kb.secret ? "•".repeat(kb.text.length) : kb.text;
  const long = (item: string) => item.length > 1 && !ACTIONS.includes(item as never);
  return (
    <div className="entry">
      <div className="entry-label">{kb.label}</div>
      <div className="entry-field">{shown}<i className="caret" /></div>
      <div className="entry-strip">
        <div className="entry-track" style={{ transform: `translate3d(${-(kb.index * ITEM + ITEM / 2)}px, 0, 0)` }}>
          {items.map((item, i) => (
            <div key={`${kb.set}-${i}`} className={["entry-item", i === kb.index ? "f" : "", i < ACTIONS.length ? "action" : "", long(item) ? "long" : ""].join(" ").trim()} style={{ left: i * ITEM }}>
              {item === "Done" && i < ACTIONS.length ? t("Done") : item}
            </div>
          ))}
        </div>
      </div>
      <div className="entry-sets">
        {setNames.map((name, i) => <span key={name} className={i === kb.set ? "on" : ""}>{name}</span>)}
      </div>
      <div className="entry-hint">{focusedItem(kb) === "Done" ? t("Select to confirm") : t("◀ ▶ choose    ▲ ▼ letters, capitals, digits, symbols    Select adds    Back deletes")}</div>
    </div>
  );
}
