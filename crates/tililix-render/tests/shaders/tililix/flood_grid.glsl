// expect: builds
// Flood test: reads the cell grid at every pixel.
#pragma tililix

vec4 background(vec2 fragCoord, vec4 picture) {
    TililixCell cell = tililixCell(tililixCellAt(fragCoord));
    float lit = cell.codepoint == 0u ? 0.0 : 0.05;
    return vec4(picture.rgb + vec3(lit), picture.a);
}
