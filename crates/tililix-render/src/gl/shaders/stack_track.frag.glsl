// The moved cursor: Ghostty's cursor vector (y up) plus the whole-px shift of the cursor's
// lead cell, rounded y up as the glyph stage rounds it, into one RGBA32F texel.
uniform sampler2D u_shift;   // RG32F, cols x rows, row 0 = top row; device px, y up
uniform vec4 u_cursor;
uniform vec2 u_cell;         // lead cell (col, row); negative: no cursor in the grid
layout(location = 0) out vec4 o_track;

void main() {
    vec2 shift = vec2(0.0);
    if (u_cell.x >= 0.0) {
        ivec2 last = textureSize(u_shift, 0) - ivec2(1);
        vec2 s = texelFetch(u_shift, clamp(ivec2(u_cell), ivec2(0), last), 0).rg;
        if (!any(isnan(s)) && !any(isinf(s))) {
            shift = floor(s + 0.5);   // a non-finite shift moves nothing, as in the glyph stage
        }
    }
    o_track = u_cursor + vec4(shift, 0.0, 0.0);
}
