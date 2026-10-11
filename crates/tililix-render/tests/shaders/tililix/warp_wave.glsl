// expect: builds
// A gentle horizontal ripple.
#pragma tililix

vec2 warp(vec2 fragCoord) {
    return fragCoord + vec2(3.0 * sin(fragCoord.y / 18.0 + tililixTabTime * 2.0), 0.0);
}
