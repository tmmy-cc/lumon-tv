/** What the picture and the sound are, as the info menu says it and as the marks at the bottom of the player show it. */

import type { Item, PlayerStatus } from "./data";
import { t } from "./locale.ts";

export type HdrFormat = "Dolby Vision" | "HDR10+" | "HDR10" | "HLG" | "SDR";

/** The HDR format that plays: Dolby Vision when the session outputs it, else what the file is (HDR10+ is known from the
 * server's media information only), else the transfer function of the stream. */
export function hdrFormat(live: PlayerStatus | null, item: Item | undefined): { format: HdrFormat; detail: string } {
  const range = item?.media?.video?.range;
  if (live?.dolbyVision) {
    const profile = item?.media?.video?.dvProfile;
    const detail = live.dolbyVisionConverted ? t("profile 7 converted to 8.1") : live.dolbyVision === "layered" ? t("profile 7, both layers") : profile ? t("profile {n}", { n: profile }) : t("single layer");
    return { format: "Dolby Vision", detail };
  }
  if (live?.transfer === "pq") return range === "HDR10+" ? { format: "HDR10+", detail: "PQ with dynamic metadata" } : { format: "HDR10", detail: "PQ, static metadata" };
  if (live?.transfer === "hlg") return { format: "HLG", detail: "hybrid log-gamma" };
  if (!live && range === "Dolby Vision") return { format: "Dolby Vision", detail: item?.media?.video?.dvProfile ? t("profile {n}", { n: item.media.video.dvProfile }) : "" };
  if (!live && (range === "HDR10+" || range === "HDR10" || range === "HLG")) return { format: range, detail: "" };
  return { format: "SDR", detail: "" };
}

const primariesName: Record<string, string> = { Bt709: "BT.709", Bt2020: "BT.2020", Smpte170: "BT.601", Bt601: "BT.601", SmpteRp432_2: "DCI-P3 (D65)", SmpteSt428_1: "DCI-P3" };

/** `BT.2020 · 10-bit · 4:2:0`: the colour space comes from the file, or from the transfer function when it says nothing. */
export function colourSpace(live: PlayerStatus | null): string {
  if (!live?.width) return "";
  const primaries = live.primaries && live.primaries !== "Unknown" ? (primariesName[live.primaries] ?? live.primaries) : live.transfer === "pq" || live.transfer === "hlg" ? "BT.2020" : "BT.709";
  return [primaries, `${live.bitDepth ?? 8}-bit`, live.chroma ?? "4:2:0"].join(" · ");
}

export type Mark =
  | { kind: "text"; label: string }
  | { kind: "dolby-vision" | "hdr10" | "hdr10-plus" | "hlg" | "dolby-digital" | "dolby-digital-plus" | "dolby-truehd" | "dolby-atmos" | "dts" | "dts-hd-ma" | "dts-hd-hra" | "dts-x" | "auro-3d" };

/** Which audio track of the file plays, by position: the session lists the tracks in file order, like the server's media information. */
function playingTrack(live: PlayerStatus | null, item: Item | undefined) {
  const index = live?.audioTracks?.findIndex((t) => t.id === live.audioTrack) ?? -1;
  return index >= 0 ? item?.media?.audio[index] : undefined;
}

/** The mark of a DTS track by what the receiver gets of it: the core, High Resolution, or Master Audio, which is DTS:X when the
 * server's track information says so. Without the profile of the session it is the core. */
function dtsMark(profile: string | null | undefined, dtsx: boolean): Mark["kind"] {
  if (profile === "dts-hd-ma") return dtsx ? "dts-x" : "dts-hd-ma";
  if (profile === "dts-hd-hra") return "dts-hd-hra";
  return "dts";
}

/** The marks at the bottom of the player: the resolution, the HDR format and the sound, with the logos of the formats. */
export function playerMarks(live: PlayerStatus | null, item: Item | undefined, fallback: string[]): Mark[] {
  if (!live?.width) return fallback.map((label) => ({ kind: "text", label }) as Mark);
  const marks: Mark[] = [{ kind: "text", label: live.width >= 3800 ? "4K" : live.width >= 1900 ? "HD" : "SD" }];
  const hdr = hdrFormat(live, item).format;
  if (hdr === "Dolby Vision") marks.push({ kind: "dolby-vision" });
  else if (hdr === "HDR10+") marks.push({ kind: "hdr10-plus" });
  else if (hdr === "HDR10") marks.push({ kind: "hdr10" });
  else if (hdr === "HLG") marks.push({ kind: "hlg" });
  const [codec = "", layout = ""] = (live.audio ?? "").split(" ");
  const atmos = playingTrack(live, item)?.atmos === true;
  const auro = playingTrack(live, item)?.auro3d === true;
  const audio: Record<string, Mark["kind"]> = { AC3: "dolby-digital", EAC3: "dolby-digital-plus", TRUEHD: "dolby-truehd", DTS: "dts" };
  let kind = audio[codec.toUpperCase()];
  if (kind === "dts") kind = dtsMark(live.audioTracks?.find((track) => track.id === live.audioTrack)?.profile, playingTrack(live, item)?.dtsx === true);
  if (kind) {
    marks.push({ kind } as Mark);
    if (atmos && (kind === "dolby-digital-plus" || kind === "dolby-truehd")) marks.push({ kind: "dolby-atmos" });
    if (layout) marks.push({ kind: "text", label: layout });
  } else if (codec) {
    marks.push({ kind: "text", label: live.audio ?? codec });
  }
  if (auro) marks.push({ kind: "auro-3d" });
  return marks;
}
