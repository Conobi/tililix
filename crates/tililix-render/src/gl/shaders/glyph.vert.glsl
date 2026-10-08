// Atlas glyphs and solid quads, device px relative to the grid origin.
layout(location = 0) in ivec2 a_pos;          // top-left
layout(location = 1) in uvec4 a_size_atlas;   // w, h, atlas x, atlas y
layout(location = 2) in vec4 a_color;         // straight sRGB + alpha
layout(location = 3) in uint a_flags;
layout(location = 4) in vec4 a_bg;            // straight sRGB + alpha under the anchor cell
flat out vec4 v_color;
flat out vec4 v_bg;
flat out uint v_flags;
out vec2 v_tex;

void main() {
    vec2 corner = quad_corner();
    vec2 size = vec2(a_size_atlas.xy);
    gl_Position = to_clip(u_grid_origin + vec2(a_pos) + corner * size);
    v_tex = vec2(a_size_atlas.zw) + corner * size;
    v_color = load_color(a_color);
    v_bg = load_color(a_bg);
    v_flags = a_flags;
}
