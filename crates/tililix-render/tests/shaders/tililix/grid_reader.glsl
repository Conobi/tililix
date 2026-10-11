// expect: builds
// Lights up cells that hold a digit.
#pragma tililix

vec4 background(vec2 fragCoord, vec4 picture) {
    TililixCell cell = tililixCell(tililixCellAt(fragCoord));
    bool digit = cell.codepoint >= 48u && cell.codepoint <= 57u;
    if (digit && !tililixCellIs(cell, TILILIX_CELL_SELECTED)) {
        return vec4(0.1, 0.25, 0.1, 1.0);
    }
    return picture;
}
