// expect: builds
// Letters bob, each column a little after the one before.
#pragma tililix

vec2 moveLetter(ivec2 cell) {
    float phase = tililixTabTime * 3.0 + float(cell.x) * 0.4;
    return vec2(0.0, 2.0 * sin(phase));
}
