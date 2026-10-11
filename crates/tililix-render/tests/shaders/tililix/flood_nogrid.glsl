// expect: builds
// Flood test baseline: the grid read replaced by a constant cell.
#pragma tililix

vec4 background(vec2 fragCoord, vec4 picture) {
    TililixCell cell = TililixCell(0u, vec3(0.0), vec3(0.0), 0u, 0u);
    float lit = cell.codepoint == 0u ? 0.0 : 0.05;
    return vec4(picture.rgb + vec3(lit), picture.a);
}
