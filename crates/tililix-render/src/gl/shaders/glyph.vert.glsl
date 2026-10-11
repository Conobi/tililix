// Atlas glyphs and solid quads, device px relative to the grid origin. With letter moves
// (u_moves = 1) every quad not flagged STATIC moves by its anchor cell's shift, rounded to
// whole device px so letters keep their exact shape; a non-finite shift moves nothing.
const uint STATIC = 4u;
layout(location = 0) in ivec2 a_pos;          // top-left
layout(location = 1) in uvec4 a_size_atlas;   // w, h, atlas x, atlas y
layout(location = 2) in vec4 a_color;         // straight sRGB + alpha
layout(location = 3) in uint a_flags;
layout(location = 4) in vec4 a_bg;            // straight sRGB + alpha under the anchor cell
layout(location = 5) in uvec2 a_cell;         // anchor cell (col, row)
uniform sampler2D u_shift;                    // RG32F, cols x rows, row 0 = top; device px, y up
uniform int u_moves;
flat out vec4 v_color;
flat out vec4 v_bg;
flat out uint v_flags;
out vec2 v_tex;

void main() {
    vec2 corner = quad_corner();
    vec2 size = vec2(a_size_atlas.xy);
    vec2 shift = vec2(0.0);
    if (u_moves == 1 && (a_flags & STATIC) == 0u) {
        ivec2 last = textureSize(u_shift, 0) - ivec2(1);
        vec2 s = texelFetch(u_shift, clamp(ivec2(a_cell), ivec2(0), last), 0).rg;
        if (any(isnan(s)) || any(isinf(s))) {
            s = vec2(0.0);   // a non-finite shift moves nothing, as the cursor track
        }
        shift = floor(s + 0.5) * vec2(1.0, -1.0);   // rounded y up, as the cursor track
    }
    gl_Position = to_clip(u_grid_origin + vec2(a_pos) + shift + corner * size);
    v_tex = vec2(a_size_atlas.zw) + corner * size;
    v_color = load_color(a_color);
    v_bg = load_color(a_bg);
    v_flags = a_flags;
}
