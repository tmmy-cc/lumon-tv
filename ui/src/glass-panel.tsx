import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { coverFit, defaultLook, FRAGMENT, VERTEX, type GlassLook } from "./liquid-glass.ts";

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

/** Draws the glass once into the canvas: the panel at `origin` on a page of 1920x1080 over the artwork `image`. */
export function drawGlass(canvas: HTMLCanvasElement, image: HTMLImageElement | null, origin: { x: number; y: number }, look: GlassLook): void {
  const gl = canvas.getContext("webgl", { premultipliedAlpha: true, alpha: true, antialias: false, preserveDrawingBuffer: true });
  if (!gl) throw new Error("no WebGL");
  const program = gl.createProgram()!;
  gl.attachShader(program, compile(gl, gl.VERTEX_SHADER, VERTEX));
  gl.attachShader(program, compile(gl, gl.FRAGMENT_SHADER, FRAGMENT));
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(`link: ${gl.getProgramInfoLog(program)}`);
  gl.useProgram(program);

  const buffer = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  const pos = gl.getAttribLocation(program, "a_pos");
  gl.enableVertexAttribArray(pos);
  gl.vertexAttribPointer(pos, 2, gl.FLOAT, false, 0, 0);

  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, texture);
  if (image) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);

  const fit = coverFit({ w: image?.naturalWidth ?? 1, h: image?.naturalHeight ?? 1 }, { w: 1920, h: 1080 });
  const u = (name: string) => gl.getUniformLocation(program, name);
  gl.uniform1i(u("u_tex"), 0);
  gl.uniform2f(u("u_size"), canvas.width, canvas.height);
  gl.uniform2f(u("u_origin"), origin.x, origin.y);
  gl.uniform4f(u("u_cover"), fit.scale, fit.x, fit.y, image ? 1 : 0);
  gl.uniform2f(u("u_image"), image?.naturalWidth ?? 1, image?.naturalHeight ?? 1);
  gl.uniform4f(u("u_look"), look.radius, look.bezel, look.strength, look.dispersion);
  gl.uniform4f(u("u_look2"), look.frost, look.darken, look.lift, 0);
  gl.viewport(0, 0, canvas.width, canvas.height);
  gl.clearColor(0, 0, 0, 0);
  gl.clear(gl.COLOR_BUFFER_BIT);
  gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  gl.finish();
  // the resources are not needed after the one draw; the canvas keeps its picture
  gl.deleteTexture(texture);
  gl.deleteBuffer(buffer);
  gl.deleteProgram(program);
}

/** The glass behind the content of a dialog: the first child of the dialog, filling it. `src` is the artwork behind it; an empty
 * `src` draws the translucent variant for a page over the video. */
export function LiquidGlass({ src, radius = 48, tick = 0 }: { src: string; radius?: number; tick?: number }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [size, setSize] = useState<{ w: number; h: number; x: number; y: number } | null>(null);
  // the dialog's own box on the page: the layers of the stage are not scaled, so offsets are page pixels
  useLayoutEffect(() => {
    const parent = canvas.current?.parentElement;
    if (parent) setSize({ w: parent.offsetWidth, h: parent.offsetHeight, x: parent.offsetLeft, y: parent.offsetTop });
  }, [tick]);
  useEffect(() => {
    const el = canvas.current;
    if (!el || !size) return;
    let cancelled = false;
    const draw = (image: HTMLImageElement | null) => {
      if (cancelled) return;
      try {
        drawGlass(el, image, { x: size.x, y: size.y }, { ...defaultLook, radius });
        el.dataset.drawn = "1";
      } catch (error) {
        el.dataset.drawn = "0";
        console.warn(String(error));
      }
    };
    if (!src) { draw(null); return () => { cancelled = true; }; }
    const image = new Image();
    image.onload = () => draw(image);
    image.src = src;
    return () => { cancelled = true; };
  }, [src, size, radius]);
  return <canvas ref={canvas} className="lg" width={size?.w ?? 1} height={size?.h ?? 1} />;
}
