// Typed flowers: every key you type lets a few small blossoms bloom over its character,
// drift down swaying and wilt away.
//
// An example Tililix shader; it does not run in Ghostty. Only typed text blooms: pasted
// text, program output and screen swaps stay calm. The blossoms start from the typed list
// (tililixTypedCell), the 16 newest typed cells, so the shader loops over at most 16
// entries instead of searching the screen for them. They bloom in the front pass, over the
// text, cursor and selection: a blossom covers what is under it while it opens. Petals take
// soft pinks, lilacs and peach at an even lightness (OKLCH); each blossom has a warm heart.
//
// Things to try: type a command quickly; hold a key down.
//
// The rule every cell-age shader follows: each effect reaches its end state within the
// duration its cell-age pragma declares. A pane without the keyboard stops drawing once that
// much time has passed since its last new text, so a longer effect would stop half-way.
// Here the blossoms are gone LIFE = 0.6 s after the key, within the declared 0.7 s.

#pragma tililix
#pragma tililix cell-age 0.7 typed

const float TAU = 6.28318530718;
const float LIFE = 0.6;        // seconds a blossom lives
const int BLOSSOMS = 3;        // blossoms per typed character
const float SIZE = 0.45;       // widest blossom radius, in cell heights
const float SPEED = 0.8;       // fastest outward drift, cell heights per second
const float FALL = 1.6;        // steady fall, cell heights per second
const float SWAY = 0.25;       // side-to-side sway, in cell heights
const float SPIN = 2.5;        // fastest spin, turns per second
const int PETALS = 5;          // petals per blossom
const int TYPED_LIST = 16;     // entries the typed list holds
const float LIGHTNESS = 0.86;  // OKLCH lightness of the petals
const float CHROMA = 0.09;     // OKLCH chroma of the petals: pastel

float hash(vec3 p) {
    return fract(sin(dot(p, vec3(12.9898, 78.233, 37.719))) * 43758.5453);
}

// OKLCH (hue in turns) to linear sRGB, clamped to the displayable range.
vec3 oklch(float l, float c, float hue) {
    float a = c * cos(TAU * hue);
    float b = c * sin(TAU * hue);
    float l_ = l + 0.3963377774 * a + 0.2158037573 * b;
    float m_ = l - 0.1055613458 * a - 0.0638541728 * b;
    float s_ = l - 0.0894841775 * a - 1.2914855480 * b;
    vec3 lms = vec3(l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    return clamp(vec3(
        4.0767416621 * lms.x - 3.3077115913 * lms.y + 0.2309699292 * lms.z,
        -1.2684380046 * lms.x + 2.6097574011 * lms.y - 0.3413193965 * lms.z,
        -0.0041960863 * lms.x - 0.7034186147 * lms.y + 1.7076147010 * lms.z
    ), 0.0, 1.0);
}

// One blossom of radius `r` centred at the origin, turned by `turn`, at offset `p`:
// premultiplied colour, petals around a warm heart, with a soft one-pixel edge.
vec4 blossom(vec2 p, float r, float turn, float hue) {
    float d = length(p);
    if (d > r + 1.0) {
        return vec4(0.0);
    }
    float theta = atan(p.y, p.x) + TAU * turn;
    // Lobes of a rose curve: |cos(k θ / 2)| has PETALS lobes around the circle.
    float edge = r * (0.45 + 0.55 * abs(cos(0.5 * float(PETALS) * theta)));
    float alpha = clamp(edge - d + 0.5, 0.0, 1.0);
    // Petals darken a little toward their tips; the heart is a warm gold.
    vec3 petal = oklch(LIGHTNESS - 0.08 * d / r, CHROMA, hue);
    vec3 heart = oklch(0.85, 0.13, 0.24);
    float inHeart = clamp(0.28 * r - d + 0.5, 0.0, 1.0);
    return vec4(mix(petal, heart, inHeart) * alpha, alpha);
}

// The blossoms of typed entry `i` at this pixel, premultiplied.
vec4 blossomsFrom(int i, vec2 fragCoord) {
    float age = tililixTypedAge(i);
    if (age < 0.0 || age >= LIFE) {
        return vec4(0.0);
    }
    ivec2 cell = tililixTypedCell(i);
    vec4 rect = tililixCellRect(cell);
    vec2 centre = rect.xy + 0.5 * rect.zw;
    float unit = tililixCellSize.y;
    // Farther than any blossom drifts: skip the loop.
    float reach = (SPEED + FALL) * LIFE + SWAY + SIZE + 0.5;
    if (distance(fragCoord, centre) > reach * unit) {
        return vec4(0.0);
    }
    // A seed per keystroke: the cell and the instant it was typed.
    vec3 seed = vec3(vec2(cell), float(tililixTypedCells[i].z % 4096u));
    float t = age / LIFE;
    // Bloom open fast, hold, then wilt: grow over the first 15 %, shrink over the last 40 %.
    float open = smoothstep(0.0, 0.15, t) * (1.0 - smoothstep(0.6, 1.0, t));
    vec4 sum = vec4(0.0);
    for (int j = 0; j < BLOSSOMS; ++j) {
        vec3 s = seed + vec3(float(j) * 11.0, 3.0, 0.0);
        // Outward drift that slows down, a steady fall, and a sway.
        float angle = TAU * 0.5 * hash(s);  // somewhere in the upper half-circle
        float speed = SPEED * unit * (0.4 + 0.6 * hash(s + 1.0));
        float drift = (1.0 - exp(-3.0 * age)) / 3.0;
        float phase = TAU * hash(s + 2.0);
        vec2 at = centre + vec2(cos(angle), sin(angle)) * speed * drift
            - vec2(0.0, FALL * unit * age)
            + vec2(SWAY * unit * sin(phase + 5.0 * age), 0.0);
        float r = SIZE * unit * (0.6 + 0.4 * hash(s + 4.0)) * open;
        float turn = (hash(s + 5.0) - 0.5) * 2.0 * SPIN * age;
        // Soft pinks through lilac to peach: hues around 0.85-1.1 turns.
        float hue = 0.85 + 0.25 * hash(s + 6.0);
        vec4 b = blossom(fragCoord - at, r, turn, hue);
        sum = b + sum * (1.0 - b.a);
    }
    return sum;
}

// Drawn in the front pass, over the finished picture (text, cursor, selection and cell
// backgrounds): the blossoms are premultiplied, so they composite with one multiply-add.
vec4 front(vec2 fragCoord, vec4 picture) {
    vec4 flowers = vec4(0.0);
    for (int i = 0; i < TYPED_LIST; ++i) {
        if (i >= tililixTypedCount) {
            break;
        }
        vec4 b = blossomsFrom(i, fragCoord);
        flowers = b + flowers * (1.0 - b.a);
    }
    return flowers + picture * (1.0 - flowers.a);
}
