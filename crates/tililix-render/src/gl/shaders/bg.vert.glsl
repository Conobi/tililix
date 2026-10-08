// Cell background runs: one instance per run of equal colour on a row.
layout(location = 0) in uvec4 a_cell;   // col, row, span, padding
layout(location = 1) in vec4 a_color;   // straight sRGB + alpha
uniform vec2 u_cell;                    // device px
flat out vec4 v_color;

void main() {
    vec2 corner = quad_corner();
    vec2 cell = vec2(a_cell.xy) + corner * vec2(float(a_cell.z), 1.0);
    gl_Position = to_clip(u_grid_origin + cell * u_cell);
    v_color = load_color(a_color);
}
