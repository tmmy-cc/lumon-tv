import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { cssGlassOn } from "./css-glass.ts";
import { FRAGMENT, VERTEX } from "./glass-shaders.ts";
import { containFit, coverFit, dimToDarken, lookFor, SOURCE } from "./liquid-glass.ts";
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

/** The setting "Glass dimming" in percent; the page sets it from the settings while it renders. A change draws the layers again. */
let glassDim = 0;
export function setGlassDim(percent: number): void {
  if (percent === glassDim) return;
  glassDim = percent;
  for (const l of Object.values(layers)) l.redraw();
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
    const look = { ...lookFor(rect.w, rect.h, radius), darken: dimToDarken(glassDim) };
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
/** `page` panels are the dialogs that the shell draws over a snapshot of the screen beneath them. */
type Panel = { el: HTMLElement; radius: number; src: string; video: boolean; page: boolean };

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
  kick(): void {
    this.quiet = 0;
    if (this.running) return;
    this.running = true;
    requestAnimationFrame(() => this.frame());
  },
  /** Whether a finite transition or animation is running anywhere on the page. Asked of the browser instead of counted from the events: an
   * event that never comes (an element removed or hidden in mid-transition) would leave a counter above zero and the ticker drawing every
   * frame for ever. */
  busy(): boolean {
    return document.getAnimations().some((a) => a.playState === "running" && a.effect?.getComputedTiming().iterations !== Infinity);
  },
  frame(): void {
    let changed = false;
    for (const l of Object.values(layers)) changed = l.draw() || changed;
    const busy = this.busy();
    if (!busy && described.running) { described.running = false; described.on = false; postNative(); }
    this.quiet = changed || busy ? 0 : this.quiet + 1;
    if (this.quiet < 3) requestAnimationFrame(() => this.frame());
    else this.running = false;
  },
};
if (typeof document !== "undefined") {
  const kick = () => ticker.kick();
  for (const type of ["transitionrun", "transitionend", "transitioncancel", "animationstart", "animationend", "animationcancel"]) document.addEventListener(type, kick, true);
  // one description of the transitions that start in this frame, posted to the shell, which then animates the glass itself
  let batched = false;
  document.addEventListener("transitionrun", () => {
    if (batched) return;
    batched = true;
    queueMicrotask(() => { batched = false; describeTransitionsAndPost(); });
  }, true);
}

type NativeRect = { x: number; y: number; w: number; h: number; r: number; a: number; anim?: object };
const round2 = (v: number) => Math.round(v * 100) / 100;
const rounded = (x: number, y: number, w: number, h: number) => ({ x: Math.round(x * 10) / 10, y: Math.round(y * 10) / 10, w: Math.round(w * 10) / 10, h: Math.round(h * 10) / 10 });
/** `on`: the shell animates the glass from a description posted at the start of the running transitions; `plain`: all of them could be
 * described. While `on`, the page does not measure and post the panels every frame. */
const described = { on: false, running: false, plain: true };

type Eased = { ms: number; delay: number; ease: string; t: number };
function timingOf(a: Animation): Eased {
  const effect = a.effect as AnimationEffect;
  const computed = effect.getComputedTiming();
  return { ms: Number(computed.duration), delay: Number(computed.delay ?? 0), ease: String(effect.getTiming().easing), t: Number(a.currentTime ?? 0) };
}
function offsetOf(value: unknown): { x: number; y: number; plain: boolean } {
  const text = String(value ?? "none");
  if (text === "none") return { x: 0, y: 0, plain: true };
  const m = new DOMMatrixReadOnly(text);
  return { x: m.m41, y: m.m42, plain: Math.abs(m.a - 1) < 1e-3 && Math.abs(m.d - 1) < 1e-3 && Math.abs(m.b) < 1e-3 && Math.abs(m.c) < 1e-3 };
}
/** What the running transitions of an element and its ancestors do: the offset (page px) its box has at their start against their end,
 * its opacity at the start and the end, and the timing of the move and of the fade. `plain` is false when anything else is animated. */
function describe(el: HTMLElement): { el: HTMLElement; any: boolean; plain: boolean; dx: number; dy: number; a0: number; a: number; anim: object; alpha?: object } {
  const stage = document.getElementById("stage");
  const k = stage ? stage.getBoundingClientRect().width / PAGE.w : 1;
  let dx = 0, dy = 0, fromA = 1, toA = 1, staticA = 1;
  let pos: Eased | undefined, alpha: Eased | undefined;
  let plain = true, any = false;
  for (let e: HTMLElement | null = el; e && e !== stage; e = e.parentElement) {
    let fades = false;
    for (const animation of e.getAnimations()) {
      if (animation.playState !== "running") continue;
      if (!(animation instanceof CSSTransition)) { plain = false; continue; }
      const frames = (animation.effect as KeyframeEffect).getKeyframes();
      if (frames.length < 2) { plain = false; continue; }
      const timing = timingOf(animation);
      if (animation.transitionProperty === "opacity") {
        if (fades || alpha) { plain = false; continue; }
        fades = true;
        fromA = parseFloat(String(frames[0].opacity));
        toA = parseFloat(String(frames[frames.length - 1].opacity));
        alpha = timing;
        any = true;
      } else if (animation.transitionProperty === "transform") {
        const from = offsetOf(frames[0].transform), to = offsetOf(frames[frames.length - 1].transform);
        if (!from.plain || !to.plain) { plain = false; continue; }
        if (pos && (pos.ms !== timing.ms || pos.ease !== timing.ease || pos.delay !== timing.delay)) plain = false;
        pos ??= timing;
        dx += (from.x - to.x) / k;
        dy += (from.y - to.y) / k;
        any = true;
      }
    }
    if (!fades) staticA *= parseFloat(getComputedStyle(e).opacity);
  }
  const a0 = staticA * fromA, a = staticA * toA;
  const anim = { dx: Math.round(dx * 10) / 10, dy: Math.round(dy * 10) / 10, a0: round2(a0), ...(pos ? { pos } : {}), ...(alpha ? { alpha } : {}) };
  return { el, any, plain, dx, dy, a0, a, anim, alpha };
}
/** The box of an element in page px, whatever its opacity (a panel that is about to fade in is still invisible when it is measured). */
function measureBox(el: HTMLElement): { rect: Rect; scale: number } | null {
  const stage = document.getElementById("stage");
  if (!stage) return null;
  const sr = stage.getBoundingClientRect();
  const k = sr.width / PAGE.w;
  const r = el.getBoundingClientRect();
  if (!(r.width > 0 && r.height > 0 && k > 0)) return null;
  return { rect: { x: (r.left - sr.left) / k, y: (r.top - sr.top) / k, w: r.width / k, h: r.height / k }, scale: el.offsetWidth > 0 ? r.width / k / el.offsetWidth : 1 };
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
  private failed = false;
  private images = new Map<string, HTMLImageElement | null>();
  private frame: VideoFrame | null = null;
  private unsubscribe: (() => void) | null = null;

  attach(canvas: HTMLCanvasElement): void {
    this.canvas = canvas;
    // the renderer (a WebGL context and the glass shader, whose compilation takes the better part of a second on the box) is made when the
    // page has something to draw itself; while the shell draws the glass it is never needed
    this.renderer = null;
    this.failed = false;
    canvas.dataset.drawn = "";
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

  /** The panels over the video of this layer, in page px, back to front. With `animate` a panel whose element has transitions of its
   * opacity and its position running is described by its place and opacity at their END and by the transitions (`anim`), measured at
   * their start; `Described.plain` is false when something else moves (a zoom, a keyframe animation), and the caller then posts
   * every frame as before. */
  nativeRects(page: boolean, animate = false): NativeRect[] {
    const out: NativeRect[] = [];
    for (const panel of [...this.panels].sort((a, b) => (a.el.compareDocumentPosition(b.el) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1))) {
      if (!(page ? panel.page : panel.video)) continue;
      const d = animate && !page ? describe(panel.el) : null;
      if (d?.any) {
        const box = measureBox(d.el);
        if (!box) continue;
        out.push({ ...rounded(box.rect.x - d.dx, box.rect.y - d.dy, box.rect.w, box.rect.h), r: panel.radius * box.scale, a: round2(d.a), anim: d.anim });
        if (!d.plain) described.plain = false;
        continue;
      }
      // `a` is the opacity of the element (the fade of the controls); the shell draws the glass at that opacity
      const m = measure(panel.el);
      if (m) out.push({ ...rounded(m.rect.x, m.rect.y, m.rect.w, m.rect.h), r: panel.radius * m.scale, a: round2(m.alpha) });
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
    const { canvas } = this;
    if (!canvas) return false;
    const order = [...this.panels].sort((a, b) => (a.el.compareDocumentPosition(b.el) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1));
    const items: { panel: Panel; rect: Rect; alpha: number; radius: number; backdrop: Backdrop }[] = [];
    const native = nativeActive();
    for (const panel of order) {
      // the shell draws the panels over the video while it is active
      if (native && (panel.video || panel.page)) continue;
      const m = measure(panel.el);
      if (!m) continue;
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
    if (!described.running) postNative();
    updateHoles();
    if (signature === this.signature) return false;
    this.signature = signature;
    try {
      if (!this.renderer && items.length > 0 && !this.failed) this.renderer = new GlassRenderer(canvas);
      const renderer = this.renderer;
      if (renderer) {
        renderer.begin();
        for (const { rect, alpha, radius, backdrop } of items) renderer.draw(rect, radius, backdrop, alpha);
      }
      canvas.dataset.drawn = String(items.length);
    } catch (error) {
      this.renderer = null;
      this.failed = true;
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
function postNative(animate = false): boolean {
  const handler = nativeHandler();
  if (!handler) return false;
  const page = snapshot.mode === "page";
  described.plain = true;
  const rects: NativeRect[] = [];
  for (const name of ["base", "top"]) for (const r of layers[name]?.nativeRects(page, animate) ?? []) rects.push(r);
  const list = rects.slice(0, NATIVE_MAX);
  // the dialogs over a screen are drawn over the snapshot of it (the scrim is the one of the dialog layer); the rest over the video
  const message: Record<string, unknown> = { v: 1, page: PAGE, source: page ? "page" : "video", panels: list, look: { darken: dimToDarken(glassDim) } };
  if (page) message.scrim = { r: 6, g: 7, b: 10, a: 0.78 };
  else { const osd = describeOsd(animate); if (osd) message.osd = osd; }
  const text = JSON.stringify(message);
  if (text === nativeSent) return list.some((r) => r.anim) && described.plain;
  nativeSent = text;
  send(handler, text);
  return list.some((r) => r.anim) && described.plain;
}

/** The transitions that have just started: when every one of them can be described to the shell (only opacity and position of the controls),
 * the page posts the description once and stops measuring and posting until they are over. */
function describeTransitionsAndPost(): void {
  if (!nativeActive()) return;
  described.on = postNative(true);
  described.running = described.on;
}

/** The player controls' two gradients as the shell draws them: their opacity at the end of the transition and how it fades. */
function describeOsd(animate: boolean): { a: number; anim?: object } | null {
  const el = document.querySelector<HTMLElement>(".osd");
  if (!el) return null;
  const d = animate ? describe(el) : null;
  if (d?.any && d.alpha) {
    if (!d.plain) described.plain = false;
    return { a: round2(d.a), anim: { a0: round2(d.a0), alpha: d.alpha } };
  }
  return { a: round2(parseFloat(getComputedStyle(el).opacity)) };
}

function send(handler: NativeHandler, text: string): void {
  try {
    handler.postMessage(text);
  } catch (error) {
    console.warn(String(error));
  }
}

/** The snapshot of the screen beneath a dialog, taken by the shell (docs/wpe-on-coreelec.md, "The glass layer of the shell"). The
 * page renders one frame without the dialog, asks for the snapshot, waits for the answer and only then shows the dialog; the shell
 * draws the glass of the dialog from the snapshot under the page, so the screen beneath the dialog is cut out of the page where the
 * glass is (the hole), and the scrim of the dialog too. `art`: the shell did not answer, the dialog uses the artwork glass. */
const snapshot: { mode: "off" | "page" | "art"; counter: number; requested: boolean } = { mode: "off", counter: 0, requested: false };
const SNAPSHOT_WAIT_MS = 600;

function nextFrames(n: number): Promise<void> {
  return new Promise((resolve) => { const step = (k: number) => (k <= 0 ? resolve() : requestAnimationFrame(() => step(k - 1))); step(n); });
}

function answered(id: number): boolean {
  return (window as unknown as { lumonGlass?: { snapshot?: number } }).lumonGlass?.snapshot === id;
}

function waitForSnapshot(id: number, ms: number): Promise<boolean> {
  return new Promise((resolve) => {
    if (answered(id)) return resolve(true);
    const done = (ok: boolean) => { window.removeEventListener("lumonglass", on); clearTimeout(timer); resolve(ok); };
    const on = () => { if (answered(id)) done(true); };
    const timer = setTimeout(() => done(false), ms);
    window.addEventListener("lumonglass", on);
  });
}

/** The rectangles to cut out of the screen and the scrim: the page panels that the shell draws. Empty without one. */
type Hole = Rect & { r?: number };
let holeKey = "";
/** Cuts holes where the shell draws glass under the page: in the screen beneath a dialog (and its scrim), and in the dark gradients of
 * the player controls (the shell puts the same gradients on the picture it bends, so the glass is not tinted a second time). */
function setHoles(dialog: Hole[], gradients: Hole[]): void {
  const key = (r: Hole[]) => r.map((h) => `${h.x},${h.y},${h.w},${h.h},${h.r}`).join("|");
  const next = `${key(dialog)}#${key(gradients)}`;
  if (next === holeKey) return;
  holeKey = next;
  // the stage has its own dark background: it must not cover what the shell draws in a dialog's hole
  document.getElementById("stage")?.classList.toggle("holed", dialog.length > 0);
  let style = document.getElementById("glass-hole") as HTMLStyleElement | null;
  if (!style) { style = document.createElement("style"); style.id = "glass-hole"; document.head.appendChild(style); }
  let css = "";
  if (dialog.length > 0) css += `.scene, .dialog-scrim { clip-path: path(evenodd, "M0 0H${PAGE.w}V${PAGE.h}H0Z ${dialog.map(roundedPath).join(" ")}"); }\n`;
  if (gradients.length > 0) {
    // the path of an element is in its own coordinates
    for (const sel of [".scrim-top", ".scrim-bottom"]) {
      const el = document.querySelector<HTMLElement>(sel);
      if (!el) continue;
      const own = gradients.map((h) => roundedPath({ ...h, x: h.x - el.offsetLeft, y: h.y - el.offsetTop }));
      css += `${sel} { clip-path: path(evenodd, "M0 0H${el.offsetWidth}V${el.offsetHeight}H0Z ${own.join(" ")}"); }\n`;
    }
  }
  style.textContent = css;
}
/** A rounded rectangle as an SVG path, one pixel inside the glass so that the edge of the glass covers the cut. */
function roundedPath(h: Rect & { r?: number }): string {
  const x = h.x + 1, y = h.y + 1, w = h.w - 2, hh = h.h - 2, r = Math.max(0, Math.min((h.r ?? 0) - 1, w / 2, hh / 2));
  return `M${x + r} ${y}H${x + w - r}A${r} ${r} 0 0 1 ${x + w} ${y + r}V${y + hh - r}A${r} ${r} 0 0 1 ${x + w - r} ${y + hh}H${x + r}A${r} ${r} 0 0 1 ${x} ${y + hh - r}V${y + r}A${r} ${r} 0 0 1 ${x + r} ${y}Z`;
}

/** Whether a dialog may be shown now. Without the shell's glass it always may. With it, a dialog that opens over a screen waits for
 * the snapshot of the screen (about two frames; the first request after a start also sets the glass pass up, which takes about half
 * a second, so the wait ends after 600 ms with the artwork glass instead). */
export function useSnapshotGate(open: boolean): boolean {
  const usable = Boolean(nativeHandler()) && glassSupported();
  const [ready, setReady] = useState(false);
  useEffect(() => {
    const handler = nativeHandler();
    if (!usable || !handler) return;
    if (!open) {
      if (snapshot.requested) send(handler, JSON.stringify({ v: 1, op: "snapshot", id: 0 }));
      snapshot.requested = false;
      snapshot.mode = "off";
      setHoles([], []);
      setReady(false);
      return;
    }
    let cancelled = false;
    setReady(false);
    const id = ++snapshot.counter;
    void (async () => {
      await nextFrames(2);
      if (cancelled) return;
      snapshot.requested = true;
      send(handler, JSON.stringify({ v: 1, op: "snapshot", id }));
      const ok = await waitForSnapshot(id, SNAPSHOT_WAIT_MS);
      if (cancelled) return;
      snapshot.mode = ok ? "page" : "art";
      setReady(true);
    })();
    return () => { cancelled = true; };
  }, [open, usable]);
  return usable ? open && ready : open;
}

if (typeof window !== "undefined" && new URLSearchParams(location.search).get("mockshell")) {
  // development: `?mockshell=1` stands in for the shell, which answers the messages the way it does on the box (without drawing
  // anything), so that the hole in the page and the posted panels can be looked at on a desktop
  type Mock = { active: boolean; snapshot: number; reason: string | null };
  const w = window as unknown as { webkit?: unknown; lumonGlass?: Mock; mockPosts?: string[] };
  w.mockPosts = [];
  w.lumonGlass = { active: true, snapshot: 0, reason: null };
  w.webkit = { messageHandlers: { glass: { postMessage: (text: string) => {
    w.mockPosts!.push(text);
    const m = JSON.parse(text) as { op?: string; id?: number; source?: string };
    setTimeout(() => {
      if (m.op === "snapshot") w.lumonGlass = { ...w.lumonGlass!, snapshot: m.id ?? 0 };
      else if (m.source !== "page") w.lumonGlass = { ...w.lumonGlass!, snapshot: 0 };
      window.dispatchEvent(new CustomEvent("lumonglass", { detail: w.lumonGlass }));
    }, 20);
  } } } };
}
if (typeof window !== "undefined") {
  // the shell answers every message and every change of its state with this event: the layers draw again (or stop drawing the
  // panels over the video)
  window.addEventListener("lumonglass", () => { for (const l of Object.values(layers)) l.redraw(); });
  // the first message asks for the current state
  setTimeout(postNative, 0);
}

/** The screen beneath a dialog is cut out of the page where the shell draws the dialog's glass from its snapshot. */
function updateHoles(): void {
  const stage = document.getElementById("stage");
  const page = snapshot.mode === "page";
  // the shell draws the gradients of the player controls itself while it is active (under its glass, on the clock of the glass), so the page
  // hides its own instead of cutting holes into them; with CSS glass the page keeps its own gradients
  stage?.classList.toggle("shell-osd", !cssGlassOn() && nativeActive() && !page && document.querySelector(".osd") !== null);
  if (!nativeActive() || !page) return setHoles([], []);
  const out: Hole[] = [];
  for (const name of ["base", "top"]) for (const r of layers[name]?.nativeRects(true) ?? []) out.push({ x: r.x, y: r.y, w: r.w, h: r.h, r: r.r });
  // the dialogs over a screen cut the screen out
  setHoles(out, []);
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
    // a dialog over a screen is drawn by the shell over a snapshot when the shell answered the request for one
    const panel: Panel = { el, radius, src, video, page: !video && snapshot.mode === "page" && layer === "top" };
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
