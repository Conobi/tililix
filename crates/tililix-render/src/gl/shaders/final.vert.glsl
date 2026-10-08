// One triangle covering the viewport (Ghostty full_screen.v.glsl).
void main() {
    gl_Position = vec4(gl_VertexID == 2 ? 3.0 : -1.0, gl_VertexID == 0 ? -3.0 : 1.0, 0.0, 1.0);
}
