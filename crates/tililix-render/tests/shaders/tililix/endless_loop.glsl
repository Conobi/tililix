// expect: builds
// Never finishes a frame: for the one-off GPU-hang check only; tests compile it, never draw it.
#pragma tililix

vec4 background(vec2 fragCoord, vec4 picture) {
    float x = 0.0;
    while (tililixTabTime >= 0.0) {
        x += fragCoord.x;
    }
    return vec4(x);
}
