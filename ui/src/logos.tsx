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

export function DolbyVisionLogo() {
  return (
    <span className="logo-dolby" role="img" aria-label="Dolby Vision">
      <DolbyMark height={26} />
      <span className="words"><b>DOLBY</b><i>VISION</i></span>
    </span>
  );
}

export function DolbyAtmosLogo() {
  return (
    <span className="logo-dolby" role="img" aria-label="Dolby Atmos">
      <DolbyMark height={26} />
      <span className="words"><b>DOLBY</b><i>ATMOS</i></span>
    </span>
  );
}

export function ImdbMark({ score }: { score: number }) {
  return (
    <span className="chip imdb" title="IMDb">
      <i>IMDb</i>
      <b>{score.toFixed(1)}</b>
    </span>
  );
}

/** A fresh (red) or rotten (green) tomato for a Tomatometer score. */
export function TomatoMark({ score }: { score: number }) {
  const fresh = score >= 60;
  return (
    <span className="chip rt" title="Rotten Tomatoes">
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
