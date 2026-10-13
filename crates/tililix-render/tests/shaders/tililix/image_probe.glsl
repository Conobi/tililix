// expect: builds
// A 4×4 embedded image read at texel centres: each cell shows one texel in red, the texel row
// being the cell row and columns 4–7 wrapping back to texels 0–3.
#pragma tililix
#pragma tililix image probe size 4x4 format r8
#pragma tililix image probe data 08182838
#pragma tililix image probe data 48586878
#pragma tililix image probe data 8898A8B8
#pragma tililix image probe data c8d8e8f8

vec4 background(vec2 fragCoord, vec4 picture) {
    ivec2 cell = tililixCellAt(fragCoord);
    vec2 uv = (vec2(float(cell.x % 8), float(cell.y)) + 0.5) / 4.0;
    return vec4(texture(probe, uv).r, 0.0, 0.0, 1.0);
}
