// Typed sparks: every key you type throws a burst of multicoloured sparks behind its
// character, which flashes in a colour of its own.
//
// An example Tililix shader; it does not run in Ghostty. Only typed text sparks: pasted
// text, program output and screen swaps stay calm. The sparks start from the typed list
// (tililixTypedCell), the 16 newest typed cells, so the shader loops over at most 16
// entries instead of searching the screen for them. The sparks fly in the background pass,
// under the text, so they never hide a character. Each spark takes its own hue at an even
// lightness (OKLCH), so no colour outshines the others.
//
// Things to try: type a command quickly; hold a key down.
//
// The rule every cell-age shader follows: each effect reaches its end state within the
// duration its cell-age pragma declares. A pane without the keyboard stops drawing once that
// much time has passed since its last new text, so a longer effect would stop half-way.
// Here the sparks die SPARK_LIFE = 0.7 s and the flash FLASH = 0.3 s after the key, within
// the declared 0.8 s.

#pragma tililix
#pragma tililix cell-age 0.8 typed

const float TAU = 6.28318530718;
const float SPARK_LIFE = 0.7;  // seconds a spark lives
const float FLASH = 0.3;       // seconds a typed character glows
const int SPARKS = 6;          // sparks per typed character
const float SPEED = 3.0;       // fastest spark, cell heights per second
const float GRAVITY = 6.0;     // pull on the sparks, cell heights per second squared
const int TYPED_LIST = 16;     // entries the typed list holds
const float LIGHTNESS = 0.75;  // OKLCH lightness of every spark
const float CHROMA = 0.17;     // OKLCH chroma: how vivid the sparks are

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

// The sparks thrown from typed entry `i` at this pixel: colour times light, and light.
vec4 sparksFrom(int i, vec2 fragCoord) {
    float age = tililixTypedAge(i);
    if (age < 0.0 || age >= SPARK_LIFE) {
        return vec4(0.0);
    }
    ivec2 cell = tililixTypedCell(i);
    vec4 rect = tililixCellRect(cell);
    vec2 centre = rect.xy + 0.5 * rect.zw;
    float unit = tililixCellSize.y;
    // Farther than any spark flies: skip the loop.
    if (distance(fragCoord, centre) > (SPEED * SPARK_LIFE + 1.0) * unit) {
        return vec4(0.0);
    }
    // A seed per keystroke: the cell and the instant it was typed.
    vec3 seed = vec3(vec2(cell), float(tililixTypedCells[i].z % 4096u));
    float fade = 1.0 - age / SPARK_LIFE;
    float radius = unit * (0.02 + 0.12 * fade);
    vec4 sum = vec4(0.0);
    for (int j = 0; j < SPARKS; ++j) {
        float angle = TAU * hash(seed + vec3(0.0, 0.0, float(j) * 17.0));
        float speed = SPEED * unit * (0.4 + 0.6 * hash(seed + vec3(float(j), 5.0, 0.0)));
        vec2 at = centre + vec2(cos(angle), sin(angle)) * speed * age
            - vec2(0.0, 0.5 * GRAVITY * unit * age * age);
        vec2 d = (fragCoord - at) / radius;
        float light = fade * exp(-dot(d, d));
        vec3 colour = oklch(LIGHTNESS, CHROMA, hash(seed + vec3(float(j), 0.0, 29.0)));
        sum += vec4(colour * light, light);
    }
    return sum;
}

// The flash: a typed character's text glows in a hue of its own, then fades.
vec4 front(vec2 fragCoord, vec4 picture) {
    ivec2 cell = tililixCellAt(fragCoord);
    float age = tililixCellAge(cell);
    if (tililixCellCause(cell) != TILILIX_CAUSE_TYPED || age < 0.0 || age >= FLASH) {
        return picture;
    }
    float ink = texelFetch(tililixText, ivec2(fragCoord), 0).a;
    float flash = 0.6 * ink * (1.0 - age / FLASH);
    vec3 colour = oklch(LIGHTNESS, CHROMA, hash(vec3(vec2(cell), 41.0)));
    return vec4(mix(picture.rgb, colour * picture.a, flash), picture.a);
}

// The sparks, drawn in the background pass, under the text: glyphs always stay on top.
vec4 background(vec2 fragCoord, vec4 picture) {
    vec4 sum = vec4(0.0);
    for (int i = 0; i < TYPED_LIST; ++i) {
        if (i >= tililixTypedCount) {
            break;
        }
        sum += sparksFrom(i, fragCoord);
    }
    float a = clamp(sum.a, 0.0, 1.0);
    if (a <= 0.0) {
        return picture;
    }
    vec3 colour = sum.rgb / sum.a;  // the light-weighted mix of the sparks' hues
    return vec4(colour * a, a) + picture * (1.0 - a);
}
