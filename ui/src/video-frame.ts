/** A stand-in for the video layer on a development machine. The glass over the video is drawn on the box by the browser's GPU
 * layer, which reads the decoder's own buffer without a copy into user space (see docs/wpe-on-coreelec.md); the page never gets
 * the frame. To tune the look in a desktop browser, `?videoframe=<image url>` (and `&videoaspect=3840x1606` for the picture's
 * real size) makes that image the frame the glass bends. Without the parameter the glass over the video is translucent. */

export type VideoFrame = {
  /** The luma plane, w x h bytes, rows top to bottom, and the interleaved chroma plane, w x h/2 bytes (w/2 x h/2 pairs). */
  y: Uint8Array;
  uv: Uint8Array;
  /** The size of the plane in luma samples. */
  w: number;
  h: number;
  /** The size of the picture on the video layer: the plane has its aspect, the page fits it like the video. */
  videoW: number;
  videoH: number;
  /** The chroma is V first (NV21), not U first (NV12). */
  nv21: boolean;
  fullRange: boolean;
  /** 0 BT.601, 1 BT.709, 2 BT.2020. */
  matrix: 0 | 1 | 2;
  /** The plane is PQ coded (HDR10) and has to be tone mapped. */
  pq: boolean;
  pts: number;
};

type Listener = (frame: VideoFrame | null) => void;

/** `?videoframe=<image url>` stands in for the video layer on a development machine: the image becomes NV12 planes (this
 * conversion is only for development, the box serves the decoder's planes as they are). */
let mockCache: { url: string; frame: VideoFrame | null } | null = null;
async function mockFrame(url: string): Promise<VideoFrame | null> {
  if (mockCache?.url === url) return mockCache.frame;
  const image = new Image();
  image.src = url;
  let frame: VideoFrame | null = null;
  try {
    await image.decode();
    const w = image.naturalWidth & ~1, h = image.naturalHeight & ~1;
    const canvas = document.createElement("canvas");
    canvas.width = w;
    canvas.height = h;
    const ctx = canvas.getContext("2d")!;
    ctx.drawImage(image, 0, 0);
    const rgba = ctx.getImageData(0, 0, w, h).data;
    const y = new Uint8Array(w * h), uv = new Uint8Array(w * (h / 2));
    for (let j = 0; j < h; j++) {
      for (let i = 0; i < w; i++) {
        const k = (j * w + i) * 4, r = rgba[k], g = rgba[k + 1], b = rgba[k + 2];
        y[j * w + i] = 16 + (0.2126 * 219 / 255) * r + (0.7152 * 219 / 255) * g + (0.0722 * 219 / 255) * b;
        if (j % 2 === 0 && i % 2 === 0) {
          const o = (j / 2) * w + i;
          uv[o] = 128 + (-0.1146 * r - 0.3854 * g + 0.5 * b) * 224 / 255;
          uv[o + 1] = 128 + (0.5 * r - 0.4542 * g - 0.0458 * b) * 224 / 255;
        }
      }
    }
    const aspect = new URLSearchParams(location.search).get("videoaspect");
    const [vw, vh] = aspect ? aspect.split("x").map(Number) : [w, h];
    frame = { y, uv, w, h, videoW: vw, videoH: vh, nv21: false, fullRange: false, matrix: 1, pq: false, pts: 0 };
  } catch {
    frame = null;
  }
  mockCache = { url, frame };
  return frame;
}

/** Gives the listener the stand-in frame once, when `?videoframe=` is set; otherwise nothing, and the glass stays translucent. */
export function subscribeFrames(listener: Listener): () => void {
  const mock = new URLSearchParams(location.search).get("videoframe");
  let live = true;
  if (mock) void mockFrame(mock).then((frame) => { if (live && frame) listener(frame); });
  return () => { live = false; };
}
