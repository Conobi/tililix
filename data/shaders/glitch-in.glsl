// Glitch-in: new text decodes out of scrambled ASCII, like a hacker-film terminal.
//
// An example Tililix shader; it does not run in Ghostty. Two kinds of text arrive glitched:
// text a program writes, and history you scroll into view. Each new character first shows
// other characters borrowed from the screen, flickering in a cyan tint, with now and then a
// sideways tear, then locks onto its real glyph; the line settles left to right within
// 0.3 s. The scrambled glyphs are real glyphs in your font: the shader copies them from
// other ASCII cells of the text picture, so no font is built into it. Text you type or
// paste and screen swaps show at once. Text that only moves keeps its age.
//
// Things to try: run `ls -l`; scroll up through the history with the mouse wheel.
//
// The rule every cell-age shader follows: each effect reaches its end state within the
// duration its cell-age pragma declares. A pane without the keyboard stops drawing once that
// much time has passed since its last new text, so a longer effect would stop half-way.
// Here the last cell locks SETTLE = 0.3 s after its birth, within the declared 0.35 s.

#pragma tililix
#pragma tililix cell-age 0.35 written scrolled

const float SETTLE = 0.3;           // seconds until the last cell of a line locks
const float FLICKER = 30.0;         // new scrambled glyphs per second
const float SPLIT = 0.12;           // red-blue split while scrambled, in cell widths
const vec3 TINT = vec3(0.2, 0.95, 1.0);  // scrambled glyphs' tint, sRGB
const int TRIES = 4;                // screen cells tried for a glyph to borrow

float hash(vec3 p) {
    return fract(sin(dot(p, vec3(12.9898, 78.233, 37.719))) * 43758.5453);
}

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

// The text picture at `p`, clamped to the pane.
vec4 textAt(vec2 p) {
    return texelFetch(tililixText, clamp(ivec2(p), ivec2(0), ivec2(tililixPassSize) - 1), 0);
}

// True for a printable ASCII character other than space.
bool printable(uint codepoint) {
    return codepoint > 32u && codepoint < 127u;
}

// Seconds after its birth at which `cell` locks onto its real glyph: mostly left to right,
// with some scatter so the line does not sweep like a wipe.
float lockAt(ivec2 cell) {
    float across = float(cell.x) / float(max(tililixGridSize.x, 1));
    float scatter = hash(vec3(vec2(cell), 1.0));
    return SETTLE * (0.3 + 0.7 * mix(across, scatter, 0.45));
}

// A screen cell holding a printable ASCII glyph to borrow at this tick, or (-1, -1).
ivec2 donor(ivec2 cell, float tick) {
    for (int i = 0; i < TRIES; ++i) {
        vec3 seed = vec3(vec2(cell), tick * 7.0 + float(i) * 13.0);
        ivec2 pick = ivec2(
            int(hash(seed) * float(tililixGridSize.x)),
            int(hash(seed + 3.1) * float(tililixGridSize.y))
        );
        if (printable(tililixCell(pick).codepoint)) {
            return pick;
        }
    }
    return ivec2(-1);
}

vec4 front(vec2 fragCoord, vec4 picture) {
    ivec2 cell = tililixCellAt(fragCoord);
    TililixCell c = tililixCell(cell);
    if (!printable(c.codepoint)) {
        return picture;  // blanks, wide and non-ASCII text arrive as they are
    }
    float age = tililixCellAge(cell);
    uint cause = tililixCellCause(cell);
    if (age < 0.0 || (cause != TILILIX_CAUSE_WRITTEN && cause != TILILIX_CAUSE_SCROLLED)) {
        return picture;
    }
    float lock = lockAt(cell);
    if (age >= lock) {
        return picture;
    }
    float g = 1.0 - age / lock;  // scramble left, 1 at birth
    float tick = floor(age * FLICKER);
    ivec2 from = donor(cell, tick);
    vec4 text = texelFetch(tililixText, ivec2(fragCoord), 0);
    vec4 under = underText(picture, text, c);
    if (from.x < 0) {
        return under;
    }
    // Now and then the row tears: the borrowed glyph slides part of a cell sideways.
    float torn = step(hash(vec3(float(cell.y), tick, 5.0)), 0.25 * g);
    float tear = torn * (hash(vec3(float(cell.y), tick, 9.0)) - 0.5) * tililixCellSize.x;
    vec2 p = fragCoord - tililixCellRect(cell).xy + tililixCellRect(from).xy + vec2(tear, 0.0);
    float split = SPLIT * tililixCellSize.x * g;
    float a = textAt(p).a;
    float ar = textAt(p + vec2(split, 0.0)).a;
    float ab = textAt(p - vec2(split, 0.0)).a;
    // The borrowed glyph's shape, in the cell's own colour pulled toward the tint.
    vec3 tint = mix(toLinear(c.fg), toLinear(TINT), 0.6 * g + 0.2);
    vec4 glyph = vec4(tint * vec3(ar, a, ab), max(max(ar, a), ab));
    return glyph + under * (1.0 - glyph.a);
}
