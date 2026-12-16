/** The rows and the keys of the power dialog, without the screen. */

export const powerChoices = [
  { id: "poweroff", label: "Power off", desc: "Switch the box off." },
  { id: "reboot", label: "Restart", desc: "Restart the box." },
] as const;

export type PowerChoice = (typeof powerChoices)[number];

/** The actions the server offers, of those the dialog shows; all of them until it has answered. */
export const choicesFor = (actions: string[] | null): PowerChoice[] => powerChoices.filter((c) => actions === null || actions.includes(c.id));

export type PowerStep = { row: number; chosen: string; close: boolean };

/** One key in the dialog: up and down choose, Enter runs the action, Back closes. A chosen action locks the dialog. */
export function powerStep(row: number, chosen: string, actions: string[] | null, key: string): PowerStep {
  const list = choicesFor(actions);
  const clampRow = (r: number) => Math.max(0, Math.min(list.length - 1, r));
  if (chosen) return { row, chosen, close: false };
  if (key === "Escape" || key === "Backspace") return { row, chosen, close: true };
  if (key === "ArrowUp") return { row: clampRow(row - 1), chosen, close: false };
  if (key === "ArrowDown") return { row: clampRow(row + 1), chosen, close: false };
  if (key === "Enter") return list[row] ? { row, chosen: list[row].id, close: false } : { row, chosen, close: true };
  return { row, chosen, close: false };
}
