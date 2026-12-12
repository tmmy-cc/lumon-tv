import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { FRAGMENT, VERTEX } from "./glass-shaders.ts";
import { containFit, coverFit, lookFor, SOURCE, type GlassLook } from "./liquid-glass.ts";
import { subscribeFrames, type VideoFrame } from "./video-frame.ts";

/** Whether the page can run the shader: a WebGL context is there (the CPU renderer of the Ultralight shell has none). */
let glSupport: boolean | null = null;
export function glassSupported(): boolean {
  if (glSupport === null) {
    try {
      glSupport = new URLSearchParams(location.search).get("noglass") ? false : Boolean(document.createElement("canvas").getContext("webgl"));
    } catch {
      glSupport = false;
    }
  }
  return glSupport;
}

function compile(gl: WebGLRenderingContext, kind: number, source: string): WebGLShader {
  const shader = gl.createShader(kind)!;
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(`shader: ${gl.getShaderInfoLog(shader)}`);
  return shader;
}

/** What the glass bends: the artwork of a screen, a frame of the video layer, or nothing (translucent). */
export type Backdrop = { kind: "none" } | { kind: "art"; image: HTMLImageElement } | { kind: "video"; frame: VideoFrame };

/** A glass panel on a canvas: the program and the texture live as long as the panel, so a new frame is one upload and a draw. */
export class GlassRenderer {
  private gl: WebGLRenderingContext;
  private program: WebGLProgram;
  private texture: WebGLTexture;
  private chroma: WebGLTexture;
  private buffer: WebGLBuffer;
  private uniforms: Record<string, WebGLUniformLocation | null> = {};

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
    const unit = (n: number): WebGLTexture => {
      const t = gl.createTexture()!;
      gl.activeTexture(gl.TEXTURE0 + n);
      gl.bindTexture(gl.TEXTURE_2D, t);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      return t;
    };
    this.texture = unit(0);
    this.chroma = unit(1);
    for (const name of ["u_tex", "u_uv", "u_size", "u_origin", "u_cover", "u_image", "u_look", "u_look2", "u_mode", "u_yuv"]) this.uniforms[name] = gl.getUniformLocation(program, name);
    gl.uniform1i(this.uniforms.u_tex, 0);
    gl.uniform1i(this.uniforms.u_uv, 1);
  }

  /** Draws the panel at `origin` on a page of 1920x1080 over `backdrop`. */
  draw(backdrop: Backdrop, origin: { x: number; y: number }, look: GlassLook): void {
    const { gl, uniforms: u } = this;
    let source: number = SOURCE.none;
    let fit = { scale: 1, x: 0, y: 0 };
    let image = { w: 1, h: 1 };
    let pq = 0;
    let yuv: [number, number, number] = [0, 0, 1];
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    if (backdrop.kind === "art") {
      source = SOURCE.art;
      image = { w: backdrop.image.naturalWidth, h: backdrop.image.naturalHeight };
      fit = coverFit(image, { w: 1920, h: 1080 });
      gl.activeTexture(gl.TEXTURE0);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, backdrop.image);
    } else if (backdrop.kind === "video") {
      const f = backdrop.frame;
      source = SOURCE.video;
      image = { w: f.videoW, h: f.videoH };
      fit = containFit(image, { w: 1920, h: 1080 });
      pq = f.pq ? 1 : 0;
      yuv = [f.nv21 ? 1 : 0, f.fullRange ? 1 : 0, f.matrix];
      // the planes go to the GPU as they are; the conversion to RGB happens in the shader
      gl.activeTexture(gl.TEXTURE0);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.LUMINANCE, f.w, f.h, 0, gl.LUMINANCE, gl.UNSIGNED_BYTE, f.y);
      gl.activeTexture(gl.TEXTURE1);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.LUMINANCE_ALPHA, f.w / 2, f.h / 2, 0, gl.LUMINANCE_ALPHA, gl.UNSIGNED_BYTE, f.uv);
    }
    gl.uniform2f(u.u_size, this.canvas.width, this.canvas.height);
    gl.uniform2f(u.u_origin, origin.x, origin.y);
    gl.uniform4f(u.u_cover, fit.scale, fit.x, fit.y, 1);
    gl.uniform2f(u.u_image, image.w, image.h);
    gl.uniform4f(u.u_look, look.radius, look.bezel, look.strength, look.dispersion);
    gl.uniform4f(u.u_look2, look.frost, look.frostEdge, look.darken, look.lift);
    gl.uniform2f(u.u_mode, source, pq);
    gl.uniform3f(u.u_yuv, yuv[0], yuv[1], yuv[2]);
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  dispose(): void {
    const { gl } = this;
    gl.deleteTexture(this.texture);
    gl.deleteTexture(this.chroma);
    gl.deleteBuffer(this.buffer);
    gl.deleteProgram(this.program);
  }
}

/** The glass behind the content of a dialog or menu: the first child of the panel, filling it. With `src` it bends the artwork
 * behind a screen; with `video` it bends the live frame of the video layer, and is translucent while there is no frame.
 * `tick` makes it measure the panel again (the height of a menu changes with its rows). */
export function LiquidGlass({ src, video = false, radius = 48, tick = 0 }: { src: string; video?: boolean; radius?: number; tick?: number }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [size, setSize] = useState<{ w: number; h: number; x: number; y: number } | null>(null);
  // the panel's own box on the page: the layers of the stage are not scaled, so offsets are page pixels
  useLayoutEffect(() => {
    const parent = canvas.current?.parentElement;
    if (parent) setSize({ w: parent.offsetWidth, h: parent.offsetHeight, x: parent.offsetLeft, y: parent.offsetTop });
  }, [tick]);
  useEffect(() => {
    const el = canvas.current;
    if (!el || !size) return;
    let renderer: GlassRenderer;
    try {
      renderer = new GlassRenderer(el);
    } catch (error) {
      el.dataset.drawn = "0";
      console.warn(String(error));
      return;
    }
    const look = lookFor(size.w, size.h, radius);
    const origin = { x: size.x, y: size.y };
    const draw = (backdrop: Backdrop) => {
      try {
        renderer.draw(backdrop, origin, look);
        el.dataset.drawn = backdrop.kind;
      } catch (error) {
        el.dataset.drawn = "0";
        console.warn(String(error));
      }
    };
    let cancelled = false;
    let stop = () => {};
    if (video) {
      draw({ kind: "none" });
      stop = subscribeFrames((frame) => { if (!cancelled) draw(frame ? { kind: "video", frame } : { kind: "none" }); });
    } else if (src) {
      const image = new Image();
      image.onload = () => { if (!cancelled) draw({ kind: "art", image }); };
      image.src = src;
    } else {
      draw({ kind: "none" });
    }
    return () => { cancelled = true; stop(); renderer.dispose(); };
  }, [src, video, size, radius]);
  return <canvas ref={canvas} className="lg" width={size?.w ?? 1} height={size?.h ?? 1} />;
}
