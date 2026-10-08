// Vertex stages: device px to clip space and the unit-quad corner. Device y grows downwards from
// the pane top; clip y = +1 is the pane top, so the scene target holds the pane bottom-up (GL
// convention) and the final pass flips it.

uniform vec2 u_viewport;
uniform vec2 u_grid_origin;

vec4 to_clip(vec2 px) {
    return vec4(px.x / u_viewport.x * 2.0 - 1.0, 1.0 - px.y / u_viewport.y * 2.0, 0.0, 1.0);
}

// Corner of a 4-vertex triangle strip: 0 top-left, 1 top-right, 2 bottom-left, 3 bottom-right.
vec2 quad_corner() {
    return vec2(float(gl_VertexID == 1 || gl_VertexID == 3), float(gl_VertexID == 2 || gl_VertexID == 3));
}
