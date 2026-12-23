import { useState } from "react";

/** The marks shown next to a title's scores and formats: Dolby Vision and Dolby Atmos, IMDb, Rotten Tomatoes and Metacritic. */

/** The double D of Dolby: two D shapes back to back. */
function DolbyMark({ height }: { height: number }) {
  return (
    <svg className="dd" viewBox="0 0 38 22" height={height} width={(height * 38) / 22} aria-hidden>
      <path d="M17 0H8.5a11 11 0 0 0 0 22H17z" fill="currentColor" />
      <path d="M21 0h8.5a11 11 0 0 1 0 22H21z" fill="currentColor" />
    </svg>
  );
}

/** The official artwork when it is in `public/logos` (SVG, then PNG), the drawn mark otherwise. */
function Official({ name, label, className = "brand-img", children }: { name: string; label: string; className?: string; children: React.ReactNode }) {
  const [attempt, setAttempt] = useState(0);
  const sources = [`${import.meta.env.BASE_URL}logos/${name}.svg`, `${import.meta.env.BASE_URL}logos/${name}.png`];
  if (attempt >= sources.length) return <>{children}</>;
  return <img className={className} src={sources[attempt]} alt={label} onError={() => setAttempt(attempt + 1)} />;
}

export function DolbyVisionLogo() {
  return (
    <Official name="dolby-vision" label="Dolby Vision">
      <span className="logo-dolby" role="img" aria-label="Dolby Vision">
        <DolbyMark height={26} />
        <span className="words"><b>DOLBY</b><i>VISION</i></span>
      </span>
    </Official>
  );
}

export function DolbyAtmosLogo() {
  return (
    <Official name="dolby-atmos" label="Dolby Atmos">
      <span className="logo-dolby" role="img" aria-label="Dolby Atmos">
        <DolbyMark height={26} />
        <span className="words"><b>DOLBY</b><i>ATMOS</i></span>
      </span>
    </Official>
  );
}

/** The Dolby wordmark (public domain artwork, trademark of Dolby Laboratories) over the name of the format; the drawn double D stands in when the file is missing. */
function DolbyLockup({ bottom, label }: { bottom: string; label: string }) {
  const [missing, setMissing] = useState(false);
  return (
    <span className="logo-dolby small stacked" role="img" aria-label={label}>
      {missing ? <b className="drawn"><DolbyMark height={16} />DOLBY</b> : <img className="wordmark" src={`${import.meta.env.BASE_URL}logos/dolby.svg`} alt="" onError={() => setMissing(true)} />}
      <i>{bottom}</i>
    </span>
  );
}

export const DolbyDigitalLogo = () => <DolbyLockup bottom="DIGITAL" label="Dolby Digital" />;
export const DolbyDigitalPlusLogo = () => <DolbyLockup bottom="DIGITAL PLUS" label="Dolby Digital Plus" />;
export const DolbyTrueHdLogo = () => <DolbyLockup bottom="TRUEHD" label="Dolby TrueHD" />;

/** DTS marks are lettering: the name with its dot or its suffix. */
export function DtsLogo({ suffix = "" }: { suffix?: string }) {
  return (
    <span className="logo-dts" role="img" aria-label={`DTS${suffix}`}>
      <b>DTS</b>
      {suffix && <i>{suffix}</i>}
    </span>
  );
}

/** The DTS marks: the official artwork when it is in `public/logos` (`dts.svg`, `dts-x.svg`, `dts-hd-ma.svg` and `dts-hd.svg`, light
 * lettering for a dark screen), the drawn lettering otherwise. */
export const DtsCoreLogo = () => <Official name="dts" label="DTS"><DtsLogo /></Official>;
export const DtsHdMasterAudioLogo = () => <Official name="dts-hd-ma" label="DTS-HD Master Audio"><DtsLogo suffix="-HD MA" /></Official>;
export const DtsXLogo = () => <Official name="dts-x" label="DTS:X"><DtsLogo suffix=":X" /></Official>;
/** DTS-HD High Resolution Audio: its own artwork when `public/logos/dts-hd-hra.svg` (or `.png`) exists, else the DTS-HD mark with a
 * badge, because no logo of its own is published any more (DTS retired the product-line marks). */
export const DtsHdHighResolutionLogo = () => (
  <Official name="dts-hd-hra" label="DTS-HD High Resolution Audio">
    <Official name="dts-hd" label="DTS-HD"><DtsLogo suffix="-HD" /></Official>
    <span className="badge">HRA</span>
  </Official>
);

export function HdrLogo({ label }: { label: "HDR10" | "HDR10+" | "HLG" }) {
  const drawn = (
    <span className="logo-hdr" role="img" aria-label={label}>
      <b>{label === "HLG" ? "HLG" : "HDR"}</b>
      {label !== "HLG" && <i>{label === "HDR10+" ? "10+" : "10"}</i>}
    </span>
  );
  // the HDR10+ logo (Samsung, CC BY-SA 4.0) is in public/logos
  return label === "HDR10+" ? <Official name="hdr10-plus" label="HDR10+" className="brand-img wide">{drawn}</Official> : drawn;
}

export function ImdbMark({ score }: { score: number }) {
  return (
    <span className="chip imdb" title="IMDb">
      <i>IMDb</i>
      <b>{score.toFixed(1)}</b>
    </span>
  );
}

/** A fresh (red tomato) or rotten (green splat) icon for a Tomatometer score: the official icons of Rotten Tomatoes from
 * `public/logos` (`rt-fresh.svg`, `rt-rotten.svg`), the drawn marks when a file is missing. */
export function TomatoMark({ score }: { score: number }) {
  const fresh = score >= 60;
  const [missing, setMissing] = useState(false);
  return (
    <span className="chip rt" title="Rotten Tomatoes">
      {missing ? (
        <svg viewBox="0 0 24 24" width="30" height="30" aria-hidden>
          {fresh ? (
            <>
              <circle cx="12" cy="14" r="9" fill="#fa320a" />
              <path d="M12 6c-1-3-4-3-5-2 2 0 3 1 3 2-2-1-4 0-5 1 3 0 5 0 7 1 2-1 4-1 7-1-1-1-3-2-5-1 0-1 1-2 3-2-1-1-4-1-5 2z" fill="#3cb043" />
            </>
          ) : (
            <path d="M12 3c2 3 4 3 7 4-1 3 1 4 2 6-3 1-3 3-3 6-3-1-5 1-6 3-1-2-3-4-6-3 0-3 0-5-3-6 1-2 3-3 2-6 3-1 5-1 7-4z" fill="#6ab43e" />
          )}
        </svg>
      ) : (
        <img className="rt-icon" src={`${import.meta.env.BASE_URL}logos/${fresh ? "rt-fresh" : "rt-rotten"}.svg`} alt={fresh ? "Fresh" : "Rotten"} onError={() => setMissing(true)} />
      )}
      <b>{score}%</b>
    </span>
  );
}

/** Metacritic's Metascore: green from 75, yellow from 50, red below. */
export function MetacriticMark({ score }: { score: number }) {
  const tone = score >= 75 ? "good" : score >= 50 ? "mixed" : "bad";
  return (
    <span className="chip mc" title="Metacritic">
      <b className={tone}>{score}</b>
    </span>
  );
}

/** Auro-3D: the official artwork (dark lettering) on a light plate when it is in `public/logos`, the name in a frame otherwise. */
export function Auro3dLogo() {
  return (
    <Official name="auro-3d" label="Auro-3D" className="brand-img wide">
      <span className="badge">AURO-3D</span>
    </Official>
  );
}
