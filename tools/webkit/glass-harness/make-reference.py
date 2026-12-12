#!/usr/bin/env python3
"""Writes reference.html: the WebGL glass of the page (ui/src/shaders/glass.frag) over the same backdrop picture and panel that the
Skia harness uses, for the comparison of the two renders. The page scrims of the artwork source are left out, the SkSL has none.
Usage: make-reference.py <backdrop.png> <out.html>"""
import json, re, sys
from pathlib import Path

root = Path(__file__).resolve().parents[3]
frag = (root / "ui/src/shaders/glass.frag").read_text()
vert = (root / "ui/src/shaders/glass.vert").read_text()
frag = re.sub(r"return scrimmed\(c, page\);", "return c;", frag)
backdrop, out = sys.argv[1], sys.argv[2]
px, py, pw, ph, radius = 560, 300, 800, 420, 48
bezel = 0.25 * min(pw, ph)
ratio = bezel / 120
look = [min(radius, min(pw, ph) / 2), bezel, 170 * ratio, 0.12]
look2 = [2, max(2, 12 * ratio), 0.24, 0.03]
Path(out).write_text(f"""<!doctype html><meta charset=utf-8>
<style>html{{zoom:0.5}} html,body{{margin:0;background:#000}} img,canvas{{position:absolute;left:0;top:0}} canvas{{left:{px}px;top:{py}px}}</style>
<img id=bg src="file://{backdrop}"><canvas id=c width={pw} height={ph}></canvas>
<script>
const vs = {json.dumps(vert)}, fs = {json.dumps(frag)};
const img = document.getElementById('bg');
function run() {{
  const gl = document.getElementById('c').getContext('webgl', {{premultipliedAlpha: true, alpha: true}});
  const sh = (t, s) => {{ const o = gl.createShader(t); gl.shaderSource(o, s); gl.compileShader(o); if (!gl.getShaderParameter(o, gl.COMPILE_STATUS)) throw gl.getShaderInfoLog(o); return o; }};
  const p = gl.createProgram(); gl.attachShader(p, sh(gl.VERTEX_SHADER, vs)); gl.attachShader(p, sh(gl.FRAGMENT_SHADER, fs)); gl.linkProgram(p); gl.useProgram(p);
  const b = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, b); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1,-1,1,-1,-1,1,1,1]), gl.STATIC_DRAW);
  const a = gl.getAttribLocation(p, 'a_pos'); gl.enableVertexAttribArray(a); gl.vertexAttribPointer(a, 2, gl.FLOAT, false, 0, 0);
  const t = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, t);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, img);
  for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
  const u = n => gl.getUniformLocation(p, n);
  gl.uniform1i(u('u_tex'), 0); gl.uniform2f(u('u_size'), {pw}, {ph}); gl.uniform2f(u('u_origin'), {px}, {py});
  gl.uniform4f(u('u_cover'), 1, 0, 0, 1); gl.uniform2f(u('u_image'), 1920, 1080);
  gl.uniform4f(u('u_look'), {look[0]}, {look[1]}, {look[2]}, {look[3]}); gl.uniform4f(u('u_look2'), {look2[0]}, {look2[1]}, {look2[2]}, {look2[3]});
  gl.uniform2f(u('u_mode'), 1, 0); gl.uniform1f(u('u_hide'), 0);
  gl.viewport(0, 0, {pw}, {ph}); gl.clearColor(0,0,0,0); gl.clear(gl.COLOR_BUFFER_BIT); gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
}}
if (img.complete) run(); else img.onload = run;
</script>""")
