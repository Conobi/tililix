// Koi and sakura: koi swim in a pond behind the text while sakura petals fall over it.
//
// An example Tililix shader; it does not run in Ghostty. Each function has one job:
//
//   bufferA()     remembers the koi and the petals from frame to frame, the water's
//                 colour, and where the word "error" is on screen
//   background()  paints the pond: the water, the koi and the petals that sank
//   moveLetter()  nudges letters out of a koi's way
//   warp()        ripples the text above each koi
//   cursor()      adds a soft glow around the cursor, like light on the water
//   front()       paints the falling and floating petals, and their shadows, over the text
//
// Things to try: print "error" and the koi of that pane gather around it; ring the bell
// (printf '\a') and they scatter; cd to another folder and the water slowly changes
// colour; split the tab and watch three koi swim from pane to pane.
//
// Height is a convention this shader keeps for itself: the text is the water's surface.
// A falling petal is above it (height > 0), so front() draws it over the letters, its
// shadow farther away the higher it is. A sinking petal is below it (height < 0), so
// background() draws it under the letters, fading as it goes down.
//
// Every motion repeats a whole number of times per Tililix clock period (8192 s), so
// nothing jumps when the clock wraps (see cycle()).

#pragma tililix
#pragma tililix buffer A size 32x32 precision 32

const float TAU = 6.28318530718;

// Buffer A, one texel per item: the column is the item, the row its kind.
const int ROW_KOI = 0;    // xy position (px, y up), z heading (radians), w seed in [0, 1);
                          // columns 0-3 the pane koi, 4-6 the tab koi
const int ROW_PETAL = 1;  // xy position (px), z height (1 high, 0 on the water, -1 sunk),
                          // w seconds spent floating on the water
const int ROW_POND = 2;   // column 0: rgb the water's tint (linear)
const int ROW_WORD = 3;   // column n: x = 1 when "error" was found in grid rows n, n + 32, ...;
                          // yz the word's centre (px)

const int PANE_KOI = 4;   // simulated in buffer A; they stay in their pane
const int TAB_KOI = 3;    // follow fixed paths across the whole tab, placed once per frame
const int KOI = PANE_KOI + TAB_KOI;
const int PETALS = 12;
const int WORD_SCANNERS = 32;

const float FALL_SECONDS = 7.0;
const float FLOAT_SECONDS = 4.0;
const float SINK_SECONDS = 5.0;
const float SCATTER_SECONDS = 2.5;

// How much of the pond shows through the scheme's background, 0 to 1. Kept low: a strong
// pond takes the contrast the text needs.
const float POND_STRENGTH = 0.2;

// ---- Time, randomness, colour ----

// The phase (radians) of a motion repeating about `perSecond` times a second on the tab
// clock, `ahead` seconds from now. The rate is rounded to a whole number of turns per clock
// period, so the motion is seamless when the clock wraps. Dividing by the period, a power of
// two, is exact; the precision limit is tililixTabTime itself, which steps by about 0.5 ms
// near 8192 s.
float cycleAhead(float perSecond, float ahead) {
    float turns = floor(perSecond * TILILIX_CLOCK_PERIOD + 0.5);
    return TAU * fract((tililixTabTime + ahead) * (turns / TILILIX_CLOCK_PERIOD));
}

float cycle(float perSecond) {
    return cycleAhead(perSecond, 0.0);
}

// A well-mixed 32-bit hash; random() maps it to [0, 1).
uint mixBits(uint x) {
    x ^= x >> 16;
    x *= 0x7feb352du;
    x ^= x >> 15;
    x *= 0x846ca68bu;
    x ^= x >> 16;
    return x;
}

float random(uint seed) {
    return float(mixBits(seed) >> 8) / 16777216.0;
}

float corner(uvec2 i) {
    return random(i.x * 1597334677u ^ i.y * 3812015801u);
}

// Smooth value noise in [0, 1]; `p` must stay positive.
float valueNoise(vec2 p) {
    uvec2 i = uvec2(floor(p));
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    float bottom = mix(corner(i), corner(i + uvec2(1u, 0u)), u.x);
    float top = mix(corner(i + uvec2(0u, 1u)), corner(i + uvec2(1u, 1u)), u.x);
    return mix(bottom, top, u.y);
}

// sRGB to linear, close enough for colours picked by eye. Pictures are premultiplied linear.
vec3 toLinear(vec3 srgb) {
    return pow(srgb, vec3(2.2));
}

vec3 hsv(float hue, float saturation, float value) {
    vec3 k = clamp(abs(fract(hue + vec3(0.0, 2.0, 1.0) / 3.0) * 6.0 - 3.0) - 1.0, 0.0, 1.0);
    return value * mix(vec3(1.0), k, saturation);
}

// ---- The pane ----

// One cell's height in px: the unit of sizes and speeds, so the pond scales with the font.
float cellHeight() {
    return tililixCellSize.y > 0.0 ? tililixCellSize.y : 16.0;
}

// The tab's size in px; a pane that does not know its tab yet acts as the whole tab.
vec2 tabSize() {
    return tililixTabSize.x > 0.0 ? tililixTabSize : iResolution.xy;
}

// The bottom-left corner of this pane, in px from the tab's bottom-left.
vec2 paneOrigin() {
    return tililixPaneRect.xy * tabSize();
}

// 1 right after a bell in this pane, fading to 0 over SCATTER_SECONDS.
float scatterStrength() {
    if (tililixBellAge < 0.0 || tililixBellAge > SCATTER_SECONDS) {
        return 0.0;
    }
    return 1.0 - tililixBellAge / SCATTER_SECONDS;
}

// The water's colour for the working directory: the hash picks a hue between green and
// blue, so each folder has its own pond. An unknown directory hashes to 0.
vec3 waterFor(uint directoryHash) {
    float hue = 0.38 + 0.3 * float(directoryHash & 0xFFFFu) / 65535.0;
    return toLinear(hsv(hue, 0.55, 0.42));
}

// ---- Koi ----

struct Koi {
    vec2 position;  // px, y up, in this pane (may lie outside it)
    float heading;  // radians, 0 = swimming right
    float seed;     // in [0, 1): varies the pattern and the swimming
    float depth;    // 0 at the surface, 1 on the pond floor
    float size;     // length, px
};

// A tab koi's place in the tab (px, y up), `ahead` seconds from now: a slow loop over the
// whole tab that every pane computes alike, so the fish swims from one pane into the next.
vec2 tabKoiPath(int j, float ahead) {
    float fj = float(j);
    vec2 loop = vec2(sin(cycleAhead(0.011 + 0.002 * fj, ahead) + 1.3 * fj),
                     sin(cycleAhead(0.008 + 0.003 * fj, ahead) + 2.1 * fj));
    return (0.5 + 0.46 * loop) * tabSize();
}

// Tab koi `j` in this pane: position, heading toward where its path goes next,
// seed. Buffer A works this out once per frame; every pixel then reads it.
vec4 placeTabKoi(int j) {
    vec2 here = tabKoiPath(j, 0.0) - paneOrigin();
    vec2 way = tabKoiPath(j, 0.25) - paneOrigin() - here + vec2(1e-4, 0.0);
    return vec4(here, atan(way.y, way.x), 0.3 * float(j + 1));
}

// Koi `i`, as buffer A placed it this frame (pane koi first, then the tab koi).
Koi koiAt(int i) {
    float unit = cellHeight();
    vec4 state = texelFetch(BufferA, ivec2(i, ROW_KOI), 0);
    if (i < PANE_KOI) {
        return Koi(state.xy, state.z, state.w, 0.2 + 0.4 * state.w, unit * (2.8 + 1.2 * state.w));
    }
    // After a bell the tab koi dive for a moment: deeper water hides them a little.
    float depth = 0.45 + 0.4 * scatterStrength();
    return Koi(state.xy, state.z, state.w, depth, unit * 3.6);
}

// One koi's colour (rgb, linear) and coverage (a) at pixel `p`, seen from above.
vec4 drawKoi(Koi k, vec2 p) {
    vec2 d = p - k.position;
    if (dot(d, d) > k.size * k.size) {
        return vec4(0.0);
    }
    float c = cos(k.heading);
    float s = sin(k.heading);
    vec2 local = vec2(c * d.x + s * d.y, c * d.y - s * d.x) / k.size;  // x toward the head
    // The body bends in a wave that grows toward the tail.
    float swing = sin(local.x * 6.0 - cycle(1.5 + k.seed) - TAU * k.seed);
    local.y -= 0.06 * swing * (1.0 - smoothstep(-0.5, 0.1, local.x));
    // Body: an ellipse half a koi long, narrowing toward the tail.
    float halfWidth = 0.13 * mix(1.0, 0.45, 1.0 - smoothstep(-0.45, 0.05, local.x));
    float body = length(vec2(local.x / 0.5, local.y / halfWidth));
    float bodyCover = clamp((1.0 - body) * halfWidth * k.size, 0.0, 1.0);
    // Tail fin: a fan behind the body.
    float finHalf = 0.7 * (-0.4 - local.x);
    float finCover = clamp((finHalf - abs(local.y)) * k.size, 0.0, 1.0)
                   * clamp((local.x + 0.72) * k.size, 0.0, 1.0);
    // Kohaku pattern: red-orange patches on white; paler, see-through fins.
    float patches = valueNoise(local * vec2(5.0, 9.0) + 40.0 + 13.0 * k.seed);
    vec3 white = toLinear(vec3(0.96, 0.94, 0.90));
    vec3 orange = toLinear(vec3(0.98, 0.42, 0.10));
    vec3 colour = mix(white, orange, smoothstep(0.48, 0.56, patches));
    colour = mix(colour, white, finCover * (1.0 - bodyCover));
    return vec4(colour, max(bodyCover, 0.7 * finCover));
}

// ---- Petals ----

// Petal `i`'s colour (rgb, linear) and coverage (a) at pixel `p`: an oval with a notch at
// its tip, turning slowly. At `scale` 1 it is about half a cell high.
vec4 drawPetal(int i, vec2 centre, float scale, vec2 p) {
    float size = 0.45 * cellHeight() * scale;
    vec2 d = p - centre;
    if (dot(d, d) > 4.0 * size * size) {
        return vec4(0.0);
    }
    float angle = 2.4 * float(i) + cycle(0.1 + 0.01 * float(i));
    float c = cos(angle);
    float s = sin(angle);
    vec2 local = vec2(c * d.x + s * d.y, c * d.y - s * d.x) / size;
    float oval = clamp((1.0 - length(local / vec2(1.0, 0.6))) * 0.6 * size, 0.0, 1.0);
    float notch = clamp((length(local - vec2(1.05, 0.0)) - 0.3) * size, 0.0, 1.0);
    vec3 pale = toLinear(vec3(1.0, 0.82, 0.88));
    vec3 deep = toLinear(vec3(0.92, 0.52, 0.64));
    return vec4(mix(deep, pale, smoothstep(-1.0, 0.4, local.x)), oval * notch);
}

// ---- Buffer A: the pond's memory ----

vec4 spawnKoi(int i) {
    uint s = uint(i) * 7919u + 17u;
    vec2 at = vec2(random(s), random(s + 1u)) * iResolution.xy;
    return vec4(at, TAU * random(s + 2u), random(s + 3u));
}

// The "error" nearest to `from` among those found last frame: xy its centre (px), z 1 when
// there is one.
vec3 nearestWord(vec2 from) {
    vec3 best = vec3(0.0);
    float bestDistance = 1e9;
    for (int x = 0; x < WORD_SCANNERS; ++x) {
        vec4 hit = texelFetch(BufferA, ivec2(x, ROW_WORD), 0);
        float away = distance(hit.yz, from);
        if (hit.x > 0.5 && away < bestDistance) {
            best = vec3(hit.yz, 1.0);
            bestDistance = away;
        }
    }
    return best;
}

vec4 swimKoi(int i) {
    vec4 state = texelFetch(BufferA, ivec2(i, ROW_KOI), 0);
    vec2 position = state.xy;
    float heading = state.z;
    float seed = state.w;
    float dt = tililixTimeDelta;  // capped at 0.1 s: a pane that sat still does not jump
    float unit = cellHeight();
    float speed = 1.6 * unit;

    // Wander: the koi's wish drifts slowly around its heading.
    float drift = heading + 1.2 * sin(cycle(0.05 + 0.05 * seed) + TAU * seed);
    vec2 wish = vec2(cos(drift), sin(drift));

    // Gather: circle the nearest "error", each koi at its own place around it.
    vec3 word = nearestWord(position);
    if (word.z > 0.0) {
        float around = TAU * seed + cycle(0.12);
        vec2 spot = word.xy + 2.5 * unit * vec2(cos(around), sin(around));
        wish = 2.0 * normalize(spot - position + 1e-3) + 0.3 * wish;
    }

    // Scatter: dart away from the cursor right after a bell.
    float scatter = scatterStrength();
    if (scatter > 0.0) {
        vec2 cursorCentre = tililixCursorMoved.xy + vec2(0.5, -0.5) * tililixCursorMoved.zw;
        wish += 4.0 * scatter * normalize(position - cursorCentre + 1e-3);
        speed *= 1.0 + 3.0 * scatter;
    }

    // Stay in the pane: turn back near its edges.
    vec2 margin = vec2(2.0 * unit);
    wish += 2.0 * (step(position, margin) - step(iResolution.xy - margin, position));

    // Turn toward the wish, at most 2.5 radians a second, then swim on.
    // A wish that cancels out (atan(0, 0) is undefined) keeps the heading.
    float turn = 0.0;
    if (dot(wish, wish) > 1e-8) {
        turn = mod(atan(wish.y, wish.x) - heading + 0.5 * TAU, TAU) - 0.5 * TAU;
    }
    heading += clamp(turn, -2.5 * dt, 2.5 * dt);
    position += speed * dt * vec2(cos(heading), sin(heading));
    position = clamp(position, vec2(0.0), iResolution.xy);
    return vec4(position, mod(heading, TAU), seed);
}

// A new petal, high above the water near the top of the pane. On the very first frame
// petals start anywhere and at any stage, so the pond does not begin empty.
vec4 spawnPetal(int i, bool firstFrame) {
    uint s = uint(i) * 104729u + uint(tililixBufferFrame.x) * 31u + 5u;
    if (!firstFrame) {
        vec2 at = vec2(random(s), 0.55 + 0.45 * random(s + 1u)) * iResolution.xy;
        return vec4(at, 1.0, 0.0);
    }
    vec2 at = vec2(random(s + 2u), random(s + 3u)) * iResolution.xy;
    float height = 1.0 - 2.0 * random(s + 4u);
    float floated = 0.0;
    if (height <= 0.0) {
        floated = 1.5 * FLOAT_SECONDS * random(s + 5u);
        if (floated < FLOAT_SECONDS) {
            height = 0.0;
        }
    }
    return vec4(at, height, floated);
}

// A petal falls with the wind (height 1 to 0), floats on the water (height 0), then sinks
// (height 0 to -1) and starts again from the top.
vec4 driftPetal(int i) {
    vec4 petal = texelFetch(BufferA, ivec2(i, ROW_PETAL), 0);
    float dt = tililixTimeDelta;
    float unit = cellHeight();
    float sway = sin(cycle(0.3) + 1.7 * float(i));
    if (petal.z > 0.0) {
        petal.xy += 0.9 * unit * dt * vec2(0.6 + 0.8 * sway, -1.0);
        petal.z = max(petal.z - dt / FALL_SECONDS, 0.0);
    } else if (petal.w < FLOAT_SECONDS) {
        petal.x += 0.25 * unit * dt;
        petal.z = 0.0;
        petal.w += dt;
    } else {
        petal.x += 0.1 * unit * dt;
        petal.z -= dt / SINK_SECONDS;
    }
    bool gone = petal.z <= -1.0 || petal.x > iResolution.x + unit || petal.y < -unit;
    return gone ? spawnPetal(i, false) : petal;
}

// The water's tint eases toward the colour of the current directory, so a cd fades in.
vec4 pondTint(bool firstFrame) {
    vec3 target = waterFor(tililixDirectoryHash);
    if (firstFrame) {
        return vec4(target, 1.0);
    }
    vec3 now = texelFetch(BufferA, ivec2(0, ROW_POND), 0).rgb;
    return vec4(mix(now, target, 1.0 - exp(-1.5 * tililixTimeDelta)), 1.0);
}

uint lowerAscii(uint c) {
    return (c >= 65u && c <= 90u) ? c + 32u : c;
}

// Scanner `scanner` looks for "error", in any case, in grid rows scanner, scanner + 32, ...
// and keeps the first match. Split over 32 texels, each scan stays short.
vec4 findWord(int scanner) {
    const uint WORD[5] = uint[5](101u, 114u, 114u, 111u, 114u);  // e r r o r
    for (int row = scanner; row < tililixGridSize.y; row += WORD_SCANNERS) {
        for (int col = 0; col + 5 <= tililixGridSize.x; ++col) {
            bool match = true;
            for (int k = 0; k < 5 && match; ++k) {
                match = lowerAscii(tililixCell(ivec2(col + k, row)).codepoint) == WORD[k];
            }
            if (match) {
                vec4 first = tililixCellRect(ivec2(col, row));
                return vec4(1.0, first.xy + vec2(2.5 * first.z, 0.5 * first.w), 0.0);
            }
        }
    }
    return vec4(0.0);
}

// Runs for each of buffer A's 32 x 32 texels; reading BufferA here gives last frame's values.
vec4 bufferA(vec2 fragCoord) {
    ivec2 texel = ivec2(fragCoord);
    bool firstFrame = tililixBufferFrame.x == 0;
    if (texel.y == ROW_KOI && texel.x < PANE_KOI) {
        return firstFrame ? spawnKoi(texel.x) : swimKoi(texel.x);
    }
    if (texel.y == ROW_KOI && texel.x < KOI) {
        return placeTabKoi(texel.x - PANE_KOI);
    }
    if (texel.y == ROW_PETAL && texel.x < PETALS) {
        return firstFrame ? spawnPetal(texel.x, true) : driftPetal(texel.x);
    }
    if (texel.y == ROW_POND && texel.x == 0) {
        return pondTint(firstFrame);
    }
    if (texel.y == ROW_WORD && texel.x < WORD_SCANNERS) {
        return findWord(texel.x);
    }
    return vec4(0.0);
}

// ---- Moving the text ----

// Letters near a koi are pushed away from it, less when the koi swims deep.
vec2 moveLetter(ivec2 cell) {
    vec4 rect = tililixCellRect(cell);
    vec2 centre = rect.xy + 0.5 * rect.zw;
    vec2 shift = vec2(0.0);
    for (int i = 0; i < KOI; ++i) {
        Koi k = koiAt(i);
        vec2 away = centre - k.position;
        float reach = 0.6 * k.size;
        float apart = length(away);
        if (apart < reach && apart > 0.5) {
            float push = (reach - apart) / reach;
            shift += away / apart * push * push * 0.5 * rect.w * (1.0 - k.depth);
        }
    }
    return shift;
}

// Rings spread from each koi; the ink is taken from slightly off, so the text ripples.
vec2 warp(vec2 fragCoord) {
    float unit = cellHeight();
    vec2 offset = vec2(0.0);
    for (int i = 0; i < KOI; ++i) {
        Koi k = koiAt(i);
        vec2 away = fragCoord - k.position;
        float reach = 1.2 * k.size;
        float apart = length(away);
        if (apart < reach && apart > 0.5) {
            float fade = 1.0 - apart / reach;
            float wave = sin(apart / (0.35 * unit) - cycle(1.5) - TAU * k.seed);
            offset += away / apart * wave * fade * fade * 0.12 * unit * (1.0 - k.depth);
        }
    }
    return fragCoord + offset;
}

// ---- Layers ----

// Light on the pond floor: two drifting layers of noise, bright where they meet. Drawn in
// tab coordinates, so the pattern runs on unbroken from one pane into the next.
float caustics(vec2 tabPixel) {
    vec2 q = tabPixel / (4.0 * cellHeight()) + 8.0;
    vec2 flowA = 3.0 * vec2(cos(cycle(0.02)), sin(cycle(0.02)));
    vec2 flowB = 3.0 * vec2(sin(cycle(0.017)), cos(cycle(0.017)));
    float a = valueNoise(q + flowA + 4.0);
    float b = valueNoise(1.7 * q - flowB + 8.0);
    return pow(clamp(1.0 - 4.0 * abs(a - b), 0.0, 1.0), 6.0);
}

// The pond covers the whole pane, the header strip of a split tab included, so it runs on
// from one pane into the next; only POND_STRENGTH of it shows over the scheme's background.
vec4 background(vec2 fragCoord, vec4 picture) {
    // `picture` is the scheme's background, premultiplied: work on its colour, keep its alpha.
    float alpha = picture.a;
    vec3 base = alpha > 0.0 ? picture.rgb / alpha : vec3(0.0);
    vec3 tint = texelFetch(BufferA, ivec2(0, ROW_POND), 0).rgb;
    vec3 water = mix(base, tint, 0.55) + 0.6 * tint * caustics(paneOrigin() + fragCoord);

    // Petals that sank: under the text, fading into the water as they go down.
    for (int i = 0; i < PETALS; ++i) {
        vec4 petal = texelFetch(BufferA, ivec2(i, ROW_PETAL), 0);
        if (petal.z >= 0.0) {
            continue;
        }
        float sunk = -petal.z;
        vec4 leaf = drawPetal(i, petal.xy, 1.0 - 0.3 * sunk, fragCoord);
        water = mix(water, mix(leaf.rgb, water, 0.8 * sunk), leaf.a * (1.0 - sunk));
    }

    // Koi: their shadow on the pond floor first, then the fish, dimmed by the water above.
    for (int i = 0; i < KOI; ++i) {
        Koi k = koiAt(i);
        Koi shade = k;
        shade.position += vec2(0.25, -0.35) * k.size * (1.0 - k.depth);
        water *= 1.0 - 0.35 * drawKoi(shade, fragCoord).a;
        vec4 fish = drawKoi(k, fragCoord);
        water = mix(water, mix(fish.rgb, water, 0.6 * k.depth), fish.a);
    }
    return vec4(mix(base, water, POND_STRENGTH) * alpha, alpha);
}

vec4 cursor(vec2 fragCoord, vec4 picture) {
    if (tililixCursorCell.x < 0) {
        return picture;
    }
    vec4 box = tililixCursorMoved;  // left, top (y up), width, height
    vec2 centre = box.xy + vec2(0.5, -0.5) * box.zw;
    vec2 d = (fragCoord - centre) / max(tililixCellSize, vec2(1.0));
    float shimmer = 0.85 + 0.15 * sin(cycle(0.8));
    float strength = tililixCursorDrawn != 0 ? 0.3 : 0.18;  // dimmer while the cursor blinks off
    float glow = strength * shimmer * exp(-0.8 * dot(d, d));
    vec3 light = toLinear(iCurrentCursorColor.rgb);
    // Under the cursor picture: the glow shows around the cursor, not over it.
    return picture + vec4(light * glow, glow) * (1.0 - picture.a);
}

vec4 front(vec2 fragCoord, vec4 picture) {
    vec4 result = picture;
    float unit = cellHeight();
    for (int i = 0; i < PETALS; ++i) {
        vec4 petal = texelFetch(BufferA, ivec2(i, ROW_PETAL), 0);
        float height = petal.z;
        if (height < 0.0) {
            continue;  // sunk: background() draws it
        }
        float scale = 1.0 + 0.35 * height;
        // Its shadow on the text: the higher the petal, the farther the shadow.
        vec2 shadowAt = petal.xy + height * unit * vec2(0.6, -0.9);
        result.rgb *= 1.0 - 0.3 * drawPetal(i, shadowAt, scale, fragCoord).a;
        // It fades in at the top of its fall, and is slightly see-through on the water.
        float shown = (1.0 - smoothstep(0.85, 1.0, height)) * (height > 0.0 ? 1.0 : 0.85);
        vec4 leaf = drawPetal(i, petal.xy, scale, fragCoord);
        float a = leaf.a * shown;
        result = vec4(leaf.rgb * a, a) + result * (1.0 - a);
    }
    return result;
}
