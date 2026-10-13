// expect: builds
// A 4×4 indexed image, 5 colours (3-bit indices 0 1 2 3 4 4 3 2 1 0 2 4 1 3 0 4), read at
// texel centres: cell (0, n) shows texel n of the image read row by row.
#pragma tililix
#pragma tililix image tiles size 4x4 format indexed
#pragma tililix image tiles palette 0080ff bc4020 33cc66
#pragma tililix image tiles palette f0e010 101820
#pragma tililix image tiles data BTk
#pragma tililix image tiles data aIULE

vec4 background(vec2 fragCoord, vec4 picture) {
    int n = tililixCellAt(fragCoord).x % 16;
    vec2 uv = (vec2(float(n % 4), float(n / 4)) + 0.5) / 4.0;
    return vec4(texture(tiles, uv).rgb, 1.0);
}
