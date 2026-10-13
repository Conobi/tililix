// expect: builds
// A 2×1 rgba8 image read at texel centres: cells 0 and 1 show texels 0 and 1, cell 2 shows
// texel 1's alpha in red and texel 0's in green; the rest is black.
#pragma tililix
#pragma tililix image moss size 2x1 format rgba8
#pragma tililix image moss data 0080ffff
#pragma tililix image moss data BC402080

vec4 background(vec2 fragCoord, vec4 picture) {
    int col = tililixCellAt(fragCoord).x;
    vec4 first = texture(moss, vec2(0.25, 0.5));
    vec4 second = texture(moss, vec2(0.75, 0.5));
    if (col == 0) return vec4(first.rgb, 1.0);
    if (col == 1) return vec4(second.rgb, 1.0);
    if (col == 2) return vec4(second.a, first.a, 0.0, 1.0);
    return vec4(0.0, 0.0, 0.0, 1.0);
}
