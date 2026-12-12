// Liquid glass, vertex stage: one quad over the panel; v_pos runs 0..1 over it.
attribute vec2 a_pos;
varying vec2 v_pos;
void main() {
  v_pos = a_pos * 0.5 + 0.5;
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
