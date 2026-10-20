// expect: builds
// Fades cells in over their age and lights the typed ones: every cell-age name in one file.
#pragma tililix
#pragma tililix cell-age 1.5 written typed pasted

vec4 front(vec2 fragCoord, vec4 picture) {
    ivec2 cell = tililixCellAt(fragCoord);
    float age = tililixCellAge(cell);
    uint cause = tililixCellCause(cell);
    float fade = cause == TILILIX_CAUSE_UNKNOWN ? 1.0 : clamp(age / 1.5, 0.0, 1.0);
    float spark = 0.0;
    for (int i = 0; i < tililixTypedCount; i++) {
        if (tililixTypedCell(i) == cell && tililixTypedAge(i) < 0.5) {
            spark = 1.0;
        }
    }
    bool known = cause == TILILIX_CAUSE_WRITTEN || cause == TILILIX_CAUSE_TYPED
        || cause == TILILIX_CAUSE_SCROLLED || cause == TILILIX_CAUSE_SWAP
        || cause == TILILIX_CAUSE_PASTED;
    float clock = float(tililixTypedCells[0].z + tililixNowMs) * 0.0;
    return vec4(picture.rgb * fade + vec3(spark + clock) * float(known), picture.a);
}
