# Logos of trademarked formats

The UI draws simplified marks of its own for Dolby Vision, Dolby Atmos and the other formats. When a file with
the official artwork is in this folder it is shown instead (SVG first, then PNG):

| File | Shown for |
|------|-----------|
| `dolby-vision.svg` / `.png` | Dolby Vision (the vertical logo) |
| `dolby-atmos.svg` / `.png` | Dolby Atmos |

The Dolby press assets (<https://news.dolby.com/en-WW/assets/228231/> for Dolby Vision and
<https://news.dolby.com/en-WW/assets/228229/> for Dolby Atmos) cannot be fetched by a script, so they are downloaded
by hand. Their use is governed by Dolby's trademark guidelines; the files are not committed (see `.gitignore`).

## Included

`dolby.svg`: the Dolby wordmark (Dolby logo 2019) from Wikimedia Commons
(<https://commons.wikimedia.org/wiki/File:Dolby_logo_2019.svg>), public domain as a text logo; Dolby is a trademark of
Dolby Laboratories. Only the fill was changed, from black to white. It stands above the name of Dolby Digital,
Dolby Digital Plus and Dolby TrueHD.

`hdr10-plus.svg`: the HDR10+ logo, © Samsung Group, from Wikimedia Commons
(<https://commons.wikimedia.org/wiki/File:HDR10%2B_Logo.svg>), licensed CC BY-SA 4.0
(<https://creativecommons.org/licenses/by-sa/4.0/>). The file is unchanged; the licence applies to this file only,
not to the program.

`rt-fresh.svg` and `rt-rotten.svg`: the Rotten Tomatoes icons for a fresh and a rotten Tomatometer score, from Wikimedia Commons
(<https://commons.wikimedia.org/wiki/File:Rotten_Tomatoes.svg> and
<https://commons.wikimedia.org/wiki/File:Rotten_Tomatoes_rotten.svg>), marked public domain there (simple shapes). Rotten Tomatoes
and the icons are trademarks of Fandango Media; the files are unchanged. The UI draws a simple tomato and splat when a file is
missing.
