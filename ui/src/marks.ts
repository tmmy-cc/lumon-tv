import type { Item } from "./data";

/** The formats shown on the details page: resolution and HDR as text, `DOLBY VISION` and `ATMOS` for their marks. */
export function detailMarks(item: Item): string[] {
  const media = item.media;
  if (!media?.video) return item.badges;
  const out: string[] = [];
  const { width, range } = media.video;
  out.push(width >= 3800 ? "4K" : width >= 1900 ? "HD" : "SD");
  // a Dolby Vision file can carry HDR10+ too; the badges of the server say so
  if (range === "Dolby Vision") out.push(...(item.badges.includes("HDR10+") ? ["DOLBY VISION", "HDR10+"] : ["DOLBY VISION"]));
  else if (range === "HDR10+" || range === "HDR10" || range === "HLG") out.push(range);
  const best = [...media.audio].sort((a, b) => b.channels - a.channels)[0];
  if (media.audio.some((a) => a.atmos)) out.push("ATMOS");
  else if (media.audio.some((a) => a.dtsx)) out.push("DTS:X");
  else if (best) out.push([best.format, best.channels === 8 ? "7.1" : best.channels === 6 ? "5.1" : best.channels === 2 ? "2.0" : ""].filter(Boolean).join(" "));
  if (media.audio.some((a) => a.auro3d)) out.push("AURO-3D");
  return out;
}
