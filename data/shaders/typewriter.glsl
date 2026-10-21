// Typewriter: new text fades in from left to right, as if typed out across the line.
//
// An example Tililix shader; it does not run in Ghostty. Text a program writes, text you
// paste, and the whole screen after a swap fade in within 0.15 s, starting
// already a third visible so it reads at once, each column starting
// a little after the one on its left. A swap is a full-screen program starting or quitting,
// a resize or a font zoom. Text you type shows at once. Text that only moves keeps its age,
// so nothing replays: output scrolling up, vim scrolling its window.
//
// Things to try: run `ls -l` or `git log --oneline -20`; open and quit vim; paste a few
// lines.
//
// The rule every cell-age shader follows: each effect reaches its end state within the
// duration its cell-age pragma declares. A pane without the keyboard stops drawing once that
// much time has passed since its last new text, so a longer effect would stop half-way.
// Here the last column starts STAGGER seconds after the first and takes FADE seconds:
// 0.06 + 0.08 = 0.14 s, within the declared 0.15 s. The stagger is a fraction of the pane's
// width, never a fixed delay per column, so the sum holds at any width.

#pragma tililix
#pragma tililix cell-age 0.15 written pasted swap

const float FADE = 0.08;    // seconds one cell takes to appear
const float STAGGER = 0.06; // seconds from the first column starting to the last
const float FLOOR = 0.35;   // how visible new text is at its birth

// sRGB (0-1) to linear light, the space the pictures are in.
vec3 toLinear(vec3 c) {
    return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(vec3(0.04045), c));
}

// What lies under this pixel's text. `picture` is the text laid over it, premultiplied.
// Where the text is not solid, the layer below comes back exactly. Under a solid glyph
// pixel, the cell's own background stands in.
vec4 underText(vec4 picture, vec4 text, TililixCell c) {
    if (text.a < 0.98) {
        return (picture - text) / (1.0 - text.a);
    }
    return vec4(toLinear(c.bg) * picture.a, picture.a);
}

// How much of the cell's text shows, 0 to 1.
float shown(ivec2 cell) {
    if (tililixCellIs(tililixCell(cell), TILILIX_CELL_WIDE_SECOND_HALF)) {
        cell.x -= 1;  // the right half of a wide character appears with its left half
    }
    float age = tililixCellAge(cell);
    uint cause = tililixCellCause(cell);
    bool animated = cause == TILILIX_CAUSE_WRITTEN || cause == TILILIX_CAUSE_PASTED
        || cause == TILILIX_CAUSE_SWAP;
    if (age < 0.0 || !animated) {
        return 1.0;
    }
    float start = STAGGER * float(cell.x) / float(max(tililixGridSize.x, 1));
    float t = clamp((age - start) / FADE, 0.0, 1.0);
    return mix(FLOOR, 1.0, t * t * (3.0 - 2.0 * t));
}

vec4 front(vec2 fragCoord, vec4 picture) {
    ivec2 cell = tililixCellAt(fragCoord);
    float s = shown(cell);
    if (s >= 1.0) {
        return picture;
    }
    vec4 text = texelFetch(tililixText, ivec2(fragCoord), 0);
    vec4 faded = text * s;
    return faded + underText(picture, text, tililixCell(cell)) * (1.0 - faded.a);
}
