import { useLayoutEffect, useRef } from "react";
import { FRAGMENT, VERTEX } from "./glass-shaders.ts";
import { containFit, coverFit, lookFor, SOURCE } from "./liquid-glass.ts";
import { subscribeFrames, type VideoFrame } from "./video-frame.ts";

/** Whether the screen can run the shader: a WebGL context is there (the CPU renderer of the Ultralight shell has none). */
let glSupport: boolean | null = null;
export function glassCapable(): boolean {
  if (glSupport === null) {
    try {
      glSupport = new URLSearchParams(location.search).get("noglass") ? false : Boolean(document.createElement("canvas").getContext("webgl"));
    } catch {
      glSupport = false;
    }
  }
  return glSupport;
}

/** The setting "Liquid glass" (on by default); the page sets it from the settings while it renders. */
let glassEnabled = true;
export function setGlassEnabled(on: boolean): void {
  glassEnabled = on;
}

/** Whether the elements are drawn as liquid glass: the screen can and the user wants it. Otherwise the simple frosted look of the
 * style sheet stays. */
export function glassSupported(): boolean {
  return glassEnabled && glassCapable();
}

const PAGE = { w: 1920, h: 1080 };

function compile(gl: WebGLRenderingContext, kind: number, source: string): WebGLShader {
  const shader = gl.createShader(kind)!;
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(`shader: ${gl.getShaderInfoLog(shader)}`);
  return shader;
}

/** What one panel shows behind it: the artwork of a screen, a frame of the video layer, or nothing (translucent). */
export type Backdrop = { kind: "none" } | { kind: "art"; image: HTMLImageElement } | { kind: "video"; frame: VideoFrame };

export type Rect = { x: number; y: number; w: number; h: number };

/** One GL context for a whole layer of the page: its program and textures live as long as the layer, and every panel of the layer
 * is one draw into its own part of the canvas. */
export class GlassRenderer {
  private gl: WebGLRenderingContext;
  private program: WebGLProgram;
  private buffer: WebGLBuffer;
  private uniforms: Record<string, WebGLUniformLocation | null> = {};
  private art = new Map<HTMLImageElement, WebGLTexture>();
  private luma: WebGLTexture;
  private chroma: WebGLTexture;
  private uploaded: VideoFrame | null = null;

  constructor(private canvas: HTMLCanvasElement) {
    const gl = canvas.getContext("webgl", { premultipliedAlpha: true, alpha: true, antialias: false, preserveDrawingBuffer: true });
    if (!gl) throw new Error("no WebGL");
    this.gl = gl;
    const program = gl.createProgram()!;
    gl.attachShader(program, compile(gl, gl.VERTEX_SHADER, VERTEX));
    gl.attachShader(program, compile(gl, gl.FRAGMENT_SHADER, FRAGMENT));
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(`link: ${gl.getProgramInfoLog(program)}`);
    gl.useProgram(program);
    this.program = program;
    this.buffer = gl.createBuffer()!;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    const pos = gl.getAttribLocation(program, "a_pos");
    gl.enableVertexAttribArray(pos);
    gl.vertexAttribPointer(pos, 2, gl.FLOAT, false, 0, 0);
    this.luma = this.texture();
    this.chroma = this.texture();
    for (const name of ["u_tex", "u_uv", "u_size", "u_origin", "u_cover", "u_image", "u_look", "u_look2", "u_mode", "u_yuv", "u_hide"]) this.uniforms[name] = gl.getUniformLocation(program, name);
    gl.uniform1i(this.uniforms.u_tex, 0);
    gl.uniform1i(this.uniforms.u_uv, 1);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
  }

  private texture(): WebGLTexture {
    const { gl } = this;
    const t = gl.createTexture()!;
    gl.bindTexture(gl.TEXTURE_2D, t);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    return t;
  }

  /** Clears the layer for a new set of panels. */
  begin(): void {
    const { gl } = this;
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
  }

  /** Draws one panel (a rectangle of the 1920x1080 page, corner radius `radius`) over `backdrop`. */
  draw(rect: Rect, radius: number, backdrop: Backdrop, alpha = 1): void {
    const { gl, uniforms: u } = this;
    let source: number = SOURCE.none;
    let fit = { scale: 1, x: 0, y: 0 };
    let image = { w: 1, h: 1 };
    let pq = 0;
    let yuv: [number, number, number] = [0, 0, 1];
    if (backdrop.kind === "art") {
      source = SOURCE.art;
      image = { w: backdrop.image.naturalWidth, h: backdrop.image.naturalHeight };
      fit = coverFit(image, PAGE);
      let tex = this.art.get(backdrop.image);
      gl.activeTexture(gl.TEXTURE0);
      if (!tex) {
        tex = this.texture();
        gl.bindTexture(gl.TEXTURE_2D, tex);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, backdrop.image);
        this.art.set(backdrop.image, tex);
      }
      gl.bindTexture(gl.TEXTURE_2D, tex);
    } else if (backdrop.kind === "video") {
      const f = backdrop.frame;
      source = SOURCE.video;
      image = { w: f.videoW, h: f.videoH };
      fit = containFit(image, PAGE);
      pq = f.pq ? 1 : 0;
      yuv = [f.nv21 ? 1 : 0, f.fullRange ? 1 : 0, f.matrix];
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.luma);
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, this.chroma);
      if (this.uploaded !== f) {
        // the planes go to the GPU as they are; the conversion to RGB happens in the shader
        gl.activeTexture(gl.TEXTURE0);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.LUMINANCE, f.w, f.h, 0, gl.LUMINANCE, gl.UNSIGNED_BYTE, f.y);
        gl.activeTexture(gl.TEXTURE1);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.LUMINANCE_ALPHA, f.w / 2, f.h / 2, 0, gl.LUMINANCE_ALPHA, gl.UNSIGNED_BYTE, f.uv);
        this.uploaded = f;
      }
      gl.activeTexture(gl.TEXTURE0);
    }
    const look = lookFor(rect.w, rect.h, radius);
    gl.uniform2f(u.u_size, rect.w, rect.h);
    gl.uniform2f(u.u_origin, rect.x, rect.y);
    gl.uniform4f(u.u_cover, fit.scale, fit.x, fit.y, 1);
    gl.uniform2f(u.u_image, image.w, image.h);
    gl.uniform4f(u.u_look, look.radius, look.bezel, look.strength, look.dispersion);
    gl.uniform4f(u.u_look2, look.frost, look.frostEdge, look.darken, look.lift);
    gl.uniform2f(u.u_mode, source, pq);
    gl.uniform3f(u.u_yuv, yuv[0], yuv[1], yuv[2]);
    gl.uniform1f(u.u_hide, 1 - alpha);
    // the viewport is the panel: GL counts rows from the bottom
    gl.viewport(Math.round(rect.x), Math.round(this.canvas.height - rect.y - rect.h), Math.round(rect.w), Math.round(rect.h));
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  dispose(): void {
    const { gl } = this;
    for (const t of this.art.values()) gl.deleteTexture(t);
    gl.deleteTexture(this.luma);
    gl.deleteTexture(this.chroma);
    gl.deleteBuffer(this.buffer);
    gl.deleteProgram(this.program);
  }
}

/** An element of the page that is a drop of glass: its box, its corner radius and what is behind it. */
type Panel = { el: HTMLElement; radius: number; src: string; video: boolean };

/** Where an element is on the page right now, in page pixels, and how visible it is: its box with the transforms of itself and of its
 * ancestors (the focus zoom, a sliding list) and the product of the opacities up to the stage (the fade of the controls). A panel
 * that is invisible or empty gives null. The glass is drawn on a canvas of its own and so has to follow the element in both. */
export function measure(el: HTMLElement): { rect: Rect; alpha: number; scale: number } | null {
  const stage = document.getElementById("stage");
  if (!stage) return null;
  let alpha = 1;
  for (let e: HTMLElement | null = el; e && e !== stage; e = e.parentElement) alpha *= parseFloat(getComputedStyle(e).opacity);
  if (!(alpha > 0.01)) return null;
  const sr = stage.getBoundingClientRect();
  const k = sr.width / PAGE.w;
  const r = el.getBoundingClientRect();
  if (!(r.width > 0 && r.height > 0 && k > 0)) return null;
  return { rect: { x: (r.left - sr.left) / k, y: (r.top - sr.top) / k, w: r.width / k, h: r.height / k }, alpha: Math.min(alpha, 1), scale: el.offsetWidth > 0 ? r.width / k / el.offsetWidth : 1 };
}

/** Draws the layers again on every animation frame while something moves: after a change of the page, and as long as a transition or
 * an animation runs. It stops when three frames in a row changed nothing. */
const ticker = {
  running: false,
  quiet: 0,
  transitions: 0,
  kick(): void {
    this.quiet = 0;
    if (this.running) return;
    this.running = true;
    requestAnimationFrame(() => this.frame());
  },
  frame(): void {
    let changed = false;
    for (const l of Object.values(layers)) changed = l.draw() || changed;
    this.quiet = changed || this.transitions > 0 ? 0 : this.quiet + 1;
    if (this.quiet < 3) requestAnimationFrame(() => this.frame());
    else this.running = false;
  },
};
if (typeof document !== "undefined") {
  const start = () => { ticker.transitions += 1; ticker.kick(); };
  const end = () => { ticker.transitions = Math.max(0, ticker.transitions - 1); ticker.kick(); };
  document.addEventListener("transitionrun", start, true);
  document.addEventListener("transitionend", end, true);
  document.addEventListener("transitioncancel", end, true);
  document.addEventListener("animationstart", start, true);
  document.addEventListener("animationend", end, true);
  document.addEventListener("animationcancel", end, true);
}

const RESET = "\u0000";

/** A canvas of the page, below the content of its layer, and the panels that draw into it. A layer redraws, at most once per
 * animation frame, when a panel comes, goes or moves, or when an image or a video frame it needs arrives. */
class Layer {
  private panels = new Set<Panel>();
  private canvas: HTMLCanvasElement | null = null;
  private renderer: GlassRenderer | null = null;
  /** What the canvas shows now; `RESET` after a change of the canvas or the renderer, which differs from the signature of an empty layer so that
   * an empty layer is drawn (cleared) too. */
  private signature = RESET;
  private images = new Map<string, HTMLImageElement | null>();
  private frame: VideoFrame | null = null;
  private unsubscribe: (() => void) | null = null;

  attach(canvas: HTMLCanvasElement): void {
    this.canvas = canvas;
    try {
      this.renderer = new GlassRenderer(canvas);
      canvas.dataset.drawn = "";
    } catch (error) {
      this.renderer = null;
      canvas.dataset.drawn = "0";
      console.warn(String(error));
    }
    this.signature = RESET;
    this.invalidate();
  }

  detach(): void {
    this.renderer?.dispose();
    this.renderer = null;
    this.canvas = null;
  }

  add(panel: Panel): void {
    this.panels.add(panel);
    this.syncFrames();
    // drawn at once, in the same frame as the element (its own background is transparent): a frame without glass is a flash
    this.draw();
    this.invalidate();
  }

  /** Loads the artwork a panel will need, so that the glass has it in the frame in which the panel appears. */
  preload(src: string): void {
    if (src) this.image(src);
  }

  remove(panel: Panel): void {
    this.panels.delete(panel);
    this.syncFrames();
    this.invalidate();
  }

  private syncFrames(): void {
    const wanted = [...this.panels].some((p) => p.video);
    if (wanted && !this.unsubscribe) {
      this.unsubscribe = subscribeFrames((frame) => { this.frame = frame; this.invalidate(); });
    } else if (!wanted && this.unsubscribe) {
      this.unsubscribe();
      this.unsubscribe = null;
      this.frame = null;
    }
  }

  /** Draws again whatever the signature says. */
  redraw(): void {
    this.signature = RESET;
    this.invalidate();
  }

  /** The panels over the video of this layer, in page px, back to front. */
  videoRects(): { x: number; y: number; w: number; h: number; r: number; a: number }[] {
    const out: { x: number; y: number; w: number; h: number; r: number; a: number }[] = [];
    for (const panel of [...this.panels].sort((a, b) => (a.el.compareDocumentPosition(b.el) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1))) {
      // `a` is the opacity of the element (the fade of the controls); the shell draws the glass at that opacity
      const m = panel.video ? measure(panel.el) : null;
      if (m) out.push({ x: Math.round(m.rect.x * 10) / 10, y: Math.round(m.rect.y * 10) / 10, w: Math.round(m.rect.w * 10) / 10, h: Math.round(m.rect.h * 10) / 10, r: panel.radius * m.scale, a: Math.round(m.alpha * 100) / 100 });
    }
    return out;
  }

  invalidate(): void {
    ticker.kick();
  }

  private image(src: string): HTMLImageElement | null {
    if (!this.images.has(src)) {
      this.images.set(src, null);
      const image = new Image();
      image.onload = () => { this.images.set(src, image); this.signature = RESET; this.invalidate(); };
      image.src = src;
      // an image of the cache is complete at once
      if (image.complete && image.naturalWidth > 0) this.images.set(src, image);
    }
    return this.images.get(src) ?? null;
  }

  /** Measures the panels and draws the layer when something changed; true when it did. */
  draw(): boolean {
    const { renderer, canvas } = this;
    if (!renderer || !canvas) return false;
    const order = [...this.panels].sort((a, b) => (a.el.compareDocumentPosition(b.el) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1));
    const items: { panel: Panel; rect: Rect; alpha: number; radius: number; backdrop: Backdrop }[] = [];
    const native = nativeActive();
    for (const panel of order) {
      const m = measure(panel.el);
      if (!m) continue;
      // the shell draws the panels over the video while it is active
      if (native && panel.video) continue;
      let backdrop: Backdrop = { kind: "none" };
      if (panel.video) {
        if (this.frame) backdrop = { kind: "video", frame: this.frame };
      } else if (panel.src) {
        const image = this.image(panel.src);
        if (image) backdrop = { kind: "art", image };
      }
      items.push({ panel, rect: m.rect, alpha: m.alpha, radius: panel.radius * m.scale, backdrop });
    }
    const signature = items.map(({ panel, rect, alpha, radius, backdrop }) =>
      `${rect.x.toFixed(1)},${rect.y.toFixed(1)},${rect.w.toFixed(1)},${rect.h.toFixed(1)},${alpha.toFixed(2)},${radius.toFixed(1)},${backdrop.kind},${backdrop.kind === "art" ? panel.src : backdrop.kind === "video" ? backdrop.frame.pts : ""}`).join("|");
    postNative();
    if (signature === this.signature) return false;
    this.signature = signature;
    try {
      renderer.begin();
      for (const { rect, alpha, radius, backdrop } of items) renderer.draw(rect, radius, backdrop, alpha);
      canvas.dataset.drawn = String(items.length);
    } catch (error) {
      canvas.dataset.drawn = "0";
      console.warn(String(error));
    }
    return true;
  }
}

/** The shell of the box draws the glass over the video itself, under the page (docs/wpe-on-coreelec.md, "The glass layer of the
 * shell"): it offers a script message handler `glass`, receives the rectangles of the panels over the video and answers with
 * `window.lumonGlass = {active, reason}` and the event `lumonglass`. While it is active the page does not draw those panels. */
type NativeHandler = { postMessage(message: string): void };
function nativeHandler(): NativeHandler | null {
  const w = window as unknown as { webkit?: { messageHandlers?: { glass?: NativeHandler } } };
  return w.webkit?.messageHandlers?.glass ?? null;
}
export function nativeActive(): boolean {
  return Boolean((window as unknown as { lumonGlass?: { active?: boolean } }).lumonGlass?.active);
}
/** The most panels one message of the shell's protocol may carry. */
const NATIVE_MAX = 16;
let nativeSent = "";
/** Posts the panels over the video of every layer (base layer first, so that a dialog is in front) when they changed. */
function postNative(): void {
  const handler = nativeHandler();
  if (!handler) return;
  const rects: { x: number; y: number; w: number; h: number; r: number; a: number }[] = [];
  for (const name of ["base", "top"]) for (const r of layers[name]?.videoRects() ?? []) rects.push(r);
  const list = rects.slice(0, NATIVE_MAX);
  const text = JSON.stringify({ v: 1, page: PAGE, source: "video", panels: list });
  if (text === nativeSent) return;
  nativeSent = text;
  try {
    handler.postMessage(text);
  } catch (error) {
    console.warn(String(error));
  }
}
if (typeof window !== "undefined") {
  // the shell answers every message and every change of its state with this event: the layers draw again (or stop drawing the
  // panels over the video)
  window.addEventListener("lumonglass", () => { for (const l of Object.values(layers)) l.redraw(); });
  // the first message asks for the current state
  setTimeout(postNative, 0);
}

const layers: Record<string, Layer> = {};
function layerOf(name: string): Layer {
  return (layers[name] ??= new Layer());
}

/** The canvas of a layer of glass. Put it below the content of the layer: the base layer after the backdrop of the stage, the top
 * layer after the scrim of a dialog. */
export function GlassCanvas({ layer }: { layer: "base" | "top" }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    const l = layerOf(layer);
    l.attach(canvas.current!);
    return () => l.detach();
  }, [layer]);
  return <canvas ref={canvas} className="lg-layer" width={PAGE.w} height={PAGE.h} />;
}

/** Makes its parent element a drop of glass on the given layer: it bends the artwork behind a screen (`src`) or the live frame of
 * the video layer (`video`; translucent while there is no frame). The parent keeps its box, its text and its focus colours; its own
 * background has to be transparent (the class `gl` does that). `tick` is kept for callers that resize the parent. */
export function LiquidGlass({ src, video = false, radius = 48, layer = "base" }: { src: string; video?: boolean; radius?: number; layer?: "base" | "top"; tick?: number }) {
  const anchor = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const el = anchor.current?.parentElement;
    if (!el) return;
    const l = layerOf(layer);
    const panel: Panel = { el, radius, src, video };
    l.add(panel);
    return () => l.remove(panel);
  }, [src, video, radius, layer]);
  // the parent may have changed its size or place with this render
  useLayoutEffect(() => { layerOf(layer).invalidate(); });
  return <span ref={anchor} hidden />;
}

/** Starts loading the artwork behind the glass of the screen that is shown, for the dialogs that open over it. */
export function preloadGlassArt(src: string | null): void {
  if (src) { layerOf("top").preload(src); layerOf("base").preload(src); }
}
