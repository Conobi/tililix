// Fractal worlds: the filesystem drawn as two fractal worlds behind the text.
//
// The colours and the pixelation come from the background of https://www.batrachian.ai/:
// a 120-step rainbow, one sample per 5 x 5 pixel block. Colour glows only near the shape's
// edge and fades into the scheme's background farther out, mixed in OKLCH: it keeps the
// palette's hue; lightness and chroma fade into the background.
// An example Tililix shader; it does not run in Ghostty. Each function has one job:
//
//   bufferA()     remembers the view: where a transition started, what is shown, and the
//                 walk down the Mandelbrot world to the current folder
//   bufferB()     colours one texel per block, only when something moved
//   background()  mixes the blocks into the scheme's background
//
// Your home folder and everything below it is one world, the rest of the filesystem the other:
//
//   ~  the Mandelbrot set, seen whole. Each folder zooms into a spot of its parent's view near
//      the set's edge: the first level into one of 34 hand-picked starting places, deeper
//      levels into a spot its name picks among those with some background and little noise.
//   /  Indra's pearls: a ring of six mirror circles around a seventh, reflected in each other.
//      Each folder dives into one of the circles nested in its parent's.
//
// Things to try: cd into a folder and the camera flies in; cd .. flies back out; cd to a
// sibling flies out of one and into the other. cd between ~ and / fades one world out and the
// other in. Folders more than eight levels deep (nine under /) are siblings of the deepest
// level's spots. Leave it running for an hour: the Mandelbrot set drifts slowly with the time
// of day and the pearls breathe, the ring turning one step a day, the same each day.
// CANVAS_OPACITY and GLOW_BLOCKS below set how strong and how wide the glow is.
//
// Transitions run on the directory's age, counted from the frame the new view is known; the
// drift on the local time of day (iDate.w), so nothing depends on the tab clock wrapping.
// While nothing moves, buffer B copies its last picture and background() reads one texel per
// pixel.

#pragma tililix
#pragma tililix buffer A size 13x1 precision 32
#pragma tililix buffer B size 512x512 precision 16

// How strongly the fractal's colour shows over the background, 0 to 1, right at the edge.
const float CANVAS_OPACITY = 0.2;
// How far the glow reaches from the shape's edge, in blocks; past it only the background shows.
const float GLOW_BLOCKS = 6.0;
// A cd from one world to the other: the old one fades out, the new one in.
const float FADE_SECONDS = 2.0;
const float FADE_ZOOM = 1.1;           // the outgoing view zooms in this much as it fades
// Flights within a world: zoom out, across and back in (van Wijk and Nuij 2003).
const float RHO = 1.41421356;          // how far a flight zooms out; sqrt(2), d3's default
const float SECONDS_PER_UNIT = 1.0;    // flight time per unit of path length (d3's pace)
const float SHORTEST_FLIGHT = 1.5;
const float LONGEST_FLIGHT = 6.0;

const float PI = 3.14159265359;
const float TAU = 6.28318530718;

// Buffer A, one row. A view takes three texels: its head (world, glow, palette, detail), its
// camera (centre, width, turn) and its world's extra (see View and Shot).
const int WALK = 0;        // the Mandelbrot walk to the folder of WALK_HASH: centre, width, turn
const int WALK_HASH = 1;   // xy the directory hash WALK is for (low, high 16 bits), z 1 once set
const int FROM = 2;        // the view the current transition left from
const int SHOWN = 5;       // the view shown this frame
const int DRAWN = 8;       // the same view, as buffer B draws it
const int CLOCK = 11;      // x the directory age the transition started at, y 1 while a new
                           // folder's view is on its way, z 1 once a first view landed
const int PANE = 12;       // xy the pane size (px) last seen, z 1 when buffer B must redraw,
                           // w the drift time (s) the blocks are drawn at

// Buffer B: texel (i, j) is block column i, row j from the top-left, as on the page.
// rgb the block's sRGB colour, a its weight: 1 on the shape's edge, 0 inside a set and
// GLOW_BLOCKS or more away from the edge (the background alone).
const float BUFFER_B_SIDE = 512.0;
const float BLOCK_PX = 5.0;  // block side; grows on panes too large for buffer B

const float PALETTE_SIZE = 120.0;
const float HUE_PERIOD = 36.0;      // palette steps of one trip round the hue circle
const float BACKGROUND_WEIGHT = 0.02;  // a block this faint counts as background

// The worlds.
const int MANDELBROT = 0;  // the home folder and below; also an unknown folder
const int PEARLS = 1;      // the root folder and below, outside home

// Time of day.
const float DAY_SECONDS = 86400.0;
const float DRIFT_STEP_SECONDS = 2.0;  // blocks redraw for the drift this often at most

// ---- The Mandelbrot world ----

const int MAX_ITERATIONS = 160;
const float ESCAPE_RADIUS_2 = 256.0;   // |z|^2: a large radius keeps the smooth count smooth
// Home's own view: the seahorses in the valley between the cardioid and the period-2 bulb,
// at zoom 16.
const vec2 HOME_CENTRE = vec2(-0.7453, 0.1127);
const float HOME_WIDTH = 4.0 / 16.0;
const int MANDELBROT_LEVELS = 8;       // deeper folders move sideways at the last level
const float MIN_WIDTH = 4e-5;          // fp32: below this a block is under ~7 ulp of c
// z0 loops round the origin once a day; the loop's radius follows the view's width.
const float DRIFT_SCALE = 0.1711;
const float DRIFT_POWER = 0.485;

// One level down: a GRID x GRID grid over GRID_SPAN of the parent's view keeps the cells near
// the edge, then up to TRIES of them are judged on a PROXY_SIDE x PROXY_SIDE preview.
const int GRID = 16;
const float GRID_SPAN = 0.8;
const float BAND = 0.15;               // a candidate lies this close to the edge (child widths)
const int TRIES = 6;
const int PROXY_SIDE = 12;
const float PROXY_BLOCKS = 96.0;       // the preview judges blocks of a 96-block-high pane
const float PROXY_BACKGROUND_LOW = 0.48;
const float PROXY_BACKGROUND_HIGH = 0.85;
const float PROXY_NOISE_MAX = 0.14;    // share of glowing neighbours that jump in colour
const float NOISE_JUMP = 6.0;          // palette steps: a pair this far apart jumps
const float TURN_MAX = 0.5;            // radians a level turns, either way
const float ZOOMS[3] = float[3](2.5, 4.0, 7.0);
// What a spot shows, judged on its preview: a bulb or mini-set (some interior), lace (busy,
// a little noise) or a lone filament (calm). A name asks for one, 2 : 2 : 1.
const int BULB = 0;
const int LACE = 1;
const int FILAMENT = 2;
const float BULB_INTERIOR = 0.02;
const float LACE_NOISE = 0.08;

// The first level's hand-picked starting places: centre and zoom (the pane's shorter side
// spans 4 / zoom).
const int ANCHOR_COUNT = 34;
const vec3 ANCHORS[ANCHOR_COUNT] = vec3[ANCHOR_COUNT](
    vec3(-0.7453, 0.1127, 25.0), vec3(0.2850, 0.0100, 25.0),
    vec3(-0.7436439, 0.1318259, 40.0), vec3(-0.1600, 1.0405, 25.0),
    vec3(-0.0850, 0.6500, 36.0), vec3(-0.8000, 0.1422857, 35.0),
    vec3(-1.7549, 0.0, 10.0), vec3(-0.235125, 0.827215, 20.0),
    vec3(0.4244, 0.2166, 60.0), vec3(-0.1011, 0.9563, 20.0),
    vec3(-0.7269, 0.1889, 20.0), vec3(-1.25066, 0.02012, 15.0),
    vec3(-1.0, 0.25, 10.0), vec3(0.25, 0.5, 12.0),
    vec3(0.3907857, 0.3289, 28.0), vec3(-0.7746806, 0.1374169, 40.0),
    vec3(-1.1711795, 0.1824714, 15.0), vec3(-0.2115392, 0.7818416, 15.0),
    vec3(0.3609476, 0.6453741, 16.0), vec3(-1.1542547, 0.2171076, 16.0),
    vec3(0.2990324, 0.5714744, 16.0), vec3(-0.5044345, 0.6050407, 17.0),
    vec3(-0.0419731, 0.9853342, 18.0), vec3(0.4030931, 0.2192466, 24.0),
    vec3(-1.2144660, 0.1331676, 25.0), vec3(0.3618325, 0.6433427, 32.0),
    vec3(-1.7590989, 0.0119094, 32.0), vec3(-1.2427885, 0.0871577, 48.0),
    vec3(-0.7398340, 0.1204415, 50.0), vec3(-1.7512805, 0.0104004, 53.0),
    vec3(0.2864110, 0.0141212, 77.0), vec3(0.4432897, 0.3765835, 83.0),
    vec3(-1.2466532, 0.0606431, 100.0), vec3(-1.7648277, 0.0089118, 108.0));

// ---- The pearls world ----

const int RING = 6;                    // mirror circles in the ring; circle RING is the centre one
const float PEARL_SIZE = 0.70;         // 1 = neighbours touch
const float SIZE_BREATH = 0.04;        // how much the circles grow and shrink daily
const float CENTRE_BREATH = 0.15;      // how much the centre circle shrinks daily
const float PEARL_SPAN = 2.3;          // the root view, times the ring's outer radius
const float PEARL_MARGIN = 1.3;        // a folder's view: its circle's diameter times this
const float PEARL_DETAIL = 2.0;        // reflections drawn past the view's own depth; deeper
                                       // ones show as empty discs
const int PEARLS_LEVELS = 9;           // eight names and the rest of the path
const int MAX_REFLECTIONS = 60;
const float MAX_SCALE = 1e30;          // reflections shrink space at most this much (fp32)

// ---- Randomness, colour ----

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

// The exact sRGB decoding curve: the palette is sRGB, pictures are linear.
vec3 toLinear(vec3 srgb) {
    vec3 low = srgb / 12.92;
    vec3 high = pow((srgb + 0.055) / 1.055, vec3(2.4));
    return mix(high, low, vec3(lessThanEqual(srgb, vec3(0.04045))));
}

// Oklab (Björn Ottosson). Matrices are written row by row and applied as `v * M`.
const mat3 LINEAR_TO_LMS = mat3(
    0.4122214708, 0.5363325363, 0.0514459929,
    0.2119034982, 0.6806995451, 0.1073969566,
    0.0883024619, 0.2817188376, 0.6299787005);
const mat3 LMS_TO_OKLAB = mat3(
    0.2104542553, 0.7936177850, -0.0040720468,
    1.9779984951, -2.4285922050, 0.4505937099,
    0.0259040371, 0.7827717662, -0.8086757660);
const mat3 OKLAB_TO_LMS = mat3(
    1.0, 0.3963377774, 0.2158037573,
    1.0, -0.1055613458, -0.0638541728,
    1.0, -0.0894841775, -1.2914855480);
const mat3 LMS_TO_LINEAR = mat3(
    4.0767416621, -3.3077115913, 0.2309699292,
    -1.2684380046, 2.6097574011, -0.3413193965,
    -0.0041960863, -0.7034186147, 1.7076147010);

// Linear sRGB to OKLCH: lightness, chroma, hue (radians).
vec3 toOklch(vec3 linear) {
    vec3 lms = linear * LINEAR_TO_LMS;
    vec3 lab = (sign(lms) * pow(abs(lms), vec3(1.0 / 3.0))) * LMS_TO_OKLAB;
    return vec3(lab.x, length(lab.yz), atan(lab.z, lab.y));
}

vec3 fromOklch(vec3 lch) {
    vec3 lab = vec3(lch.x, lch.y * cos(lch.z), lch.y * sin(lch.z));
    vec3 lms = lab * OKLAB_TO_LMS;
    return clamp((lms * lms * lms) * LMS_TO_LINEAR, 0.0, 1.0);
}

// Palette entry `i` in 0..119, in 0..255 like the page's: hue 10 degrees a step,
// HSL with lightness 0.5 and chroma 0.7.
vec3 paletteEntry(float i) {
    float h = mod(i * 10.0, 360.0) / 60.0;
    float c = 0.7;
    float x = c * (1.0 - abs(mod(h, 2.0) - 1.0));
    vec3 rgb = h < 1.0 ? vec3(c, x, 0.0)
             : h < 2.0 ? vec3(x, c, 0.0)
             : h < 3.0 ? vec3(0.0, c, x)
             : h < 4.0 ? vec3(0.0, x, c)
             : h < 5.0 ? vec3(x, 0.0, c)
             : vec3(c, 0.0, x);
    return floor((rgb + 0.5 - c / 2.0) * 255.0);
}

// The sRGB colour of a smooth count, between two palette entries; the page rounds down at
// each step, so this does too.
vec3 escapeColour(float count, float phase) {
    float at = mod(count + phase, PALETTE_SIZE);
    float first = floor(at);
    vec3 low = paletteEntry(first);
    vec3 high = paletteEntry(mod(first + 1.0, PALETTE_SIZE));
    return floor(low + (high - low) * (at - first)) / 255.0;
}

// How far apart two counts' colours are, in palette steps round the hue circle.
float hueDistance(float a, float b) {
    float d = mod(abs(a - b), HUE_PERIOD);
    return d > 0.5 * HUE_PERIOD ? HUE_PERIOD - d : d;
}

// A block's weight from its distance to the edge, both in the plane.
float glowWeight(float distance, float block) {
    return 1.0 - smoothstep(0.0, GLOW_BLOCKS, distance / block);
}

// ---- The folder ----

// The hash of name `i` below the world's root: names 0 to 7, then the rest of the path.
uint nameHash(int i) {
    return i < 8 ? tililixDirectoryNames[i / 4][i % 4] : tililixDirectoryTail;
}

int folderDepth() {
    return max(tililixDirectoryDepth, 0);
}

bool inPearls() {
    return tililixDirectoryWorld == TILILIX_WORLD_ROOT;
}

// The hash that picks level `level`'s child, in a world `levels` deep at most. Past that depth
// the deeper names fold into the last level's hash, so deeper folders are its siblings.
uint levelHash(int level, int levels) {
    uint h = nameHash(level);
    if (level == levels - 1 && folderDepth() > levels && levels <= 8) {
        uint beyond = tililixDirectoryTail;
        for (int i = 7; i >= levels; --i) {
            beyond = mixBits(beyond ^ nameHash(i));
        }
        h = mixBits(h ^ mixBits(beyond ^ 0x9e3779b9u));
    }
    return h;
}

// One hash for the whole route: the palette and drift phases.
uint routeHash() {
    uint h = 0x51ed270bu ^ (inPearls() ? 1u : 0u);
    for (int i = 0; i < 8; ++i) {
        h = mixBits(h ^ nameHash(i));
    }
    return mixBits(h ^ tililixDirectoryTail);
}

// ---- Cameras and flights ----

struct Camera {
    vec2 centre;
    float width;   // of the pane's shorter side
    float turn;    // radians
};

float easeInOutCubic(float t) {
    return t < 0.5 ? 4.0 * t * t * t : 1.0 - pow(2.0 - 2.0 * t, 3.0) / 2.0;
}

// `from` toward `to` by `t` the short way round a circle of `period`.
float mixAround(float from, float to, float t, float period) {
    float step = mod(to - from + 0.5 * period, period) - 0.5 * period;
    return mod(from + step * t, period);
}

float asinhSymmetric(float x) {
    // asinh written so a large negative x keeps its precision.
    return sign(x) * log(abs(x) + sqrt(x * x + 1.0));
}

// The zoom-and-pan path from one camera's centre and width to another's (van Wijk and Nuij
// 2003, the form d3.interpolateZoom uses). `length` is S: signed for a pure zoom.
struct Path {
    vec2 start;
    vec2 travel;     // from start to the end centre
    float startWidth;
    float r0;
    float length;
    bool zoomOnly;   // the centres coincide: zoom in place
};

Path pathBetween(Camera a, Camera b) {
    vec2 travel = b.centre - a.centre;
    float d = length(travel);
    Path p = Path(a.centre, travel, a.width, 0.0, 0.0, false);
    if (d < 1e-4 * min(a.width, b.width)) {
        p.zoomOnly = true;
        p.length = log(b.width / a.width) / RHO;
        return p;
    }
    float rho2 = RHO * RHO;
    float a2 = a.width * a.width;
    float b2 = b.width * b.width;
    float spread = rho2 * rho2 * d * d;
    // ln(sqrt(k^2 + 1) - k) = -asinh(k), without the cancellation of the first form.
    p.r0 = -asinhSymmetric((b2 - a2 + spread) / (2.0 * a.width * rho2 * d));
    float r1 = -asinhSymmetric((b2 - a2 - spread) / (2.0 * b.width * rho2 * d));
    p.length = (r1 - p.r0) / RHO;
    return p;
}

// The centre (xy) and width (z) at fraction `t` of the path.
vec3 pathPoint(Path p, float t) {
    float s = t * p.length;
    if (p.zoomOnly) {
        return vec3(p.start + t * p.travel, p.startWidth * exp(RHO * s));
    }
    float d = length(p.travel);
    float u = p.startWidth / (RHO * RHO * d) * (cosh(p.r0) * tanh(RHO * s + p.r0) - sinh(p.r0));
    return vec3(p.start + u * p.travel, p.startWidth * cosh(p.r0) / cosh(RHO * s + p.r0));
}

// A camera `t` of the way from `a` to `b`, the turn the short way round.
Camera cameraBetween(Camera a, Camera b, Path p, float t) {
    vec3 c = pathPoint(p, t);
    return Camera(c.xy, c.z, mixAround(a.turn, b.turn, t, TAU));
}

float flightSeconds(float pathLength) {
    return clamp(pathLength * SECONDS_PER_UNIT, SHORTEST_FLIGHT, LONGEST_FLIGHT);
}

// ---- The Mandelbrot set ----

// Past this |dz|^2 the derivative stops being tracked (fp32 overflows near 3e38): the point
// is then taken to lie right on the edge.
const float HUGE_DERIVATIVE = 1e36;

struct Orbit {
    float count;     // smooth count for the palette; -1 inside the set (no colour)
    float distance;  // to the edge, in the plane: a distance estimate
    vec2 z;          // the last z and dz/dc, for the walk's step onto the edge
    vec2 dz;
};

// Escape of z under z^2 + c, with dz/dc tracked for the exterior distance |z| ln|z| / |dz|.
Orbit mandelbrot(vec2 z, vec2 c) {
    vec2 dz = vec2(0.0);
    bool hugeDerivative = false;
    for (int n = 1; n <= MAX_ITERATIONS; ++n) {
        if (!hugeDerivative) {
            dz = 2.0 * vec2(z.x * dz.x - z.y * dz.y, z.x * dz.y + z.y * dz.x) + vec2(1.0, 0.0);
            hugeDerivative = dot(dz, dz) > HUGE_DERIVATIVE;
        }
        z = vec2(z.x * z.x - z.y * z.y, 2.0 * z.x * z.y) + c;
        float r2 = dot(z, z);
        if (r2 > ESCAPE_RADIUS_2) {
            float modulus = sqrt(r2);
            float distance = hugeDerivative ? 0.0 : modulus * log(modulus) / length(dz);
            distance = distance < 1e30 ? distance : 0.0;  // NaN or infinite: on the edge
            // log2(log2|z|), with log2|z| = log2(r2) / 2.
            return Orbit(float(n) + 1.0 - log2(0.5 * log2(r2)), distance, z, dz);
        }
    }
    return Orbit(-1.0, 0.0, z, dz);
}

// How far z0 has drifted at `t`: a lopsided loop of `radius`, closed daily.
vec2 drift(float radius, float phase, float t) {
    float a = TAU * t / DAY_SECONDS + phase;
    return radius * vec2(cos(a) + 0.35 * cos(2.0 * a), sin(a) - 0.35 * sin(3.0 * a));
}

float driftRadius(float width) {
    return DRIFT_SCALE * pow(width, DRIFT_POWER);
}

// ---- The Mandelbrot walk ----

// A coarse preview of a square view of side `side`: its share of background blocks, of
// glowing neighbour pairs that jump in colour (noise), and of interior.
struct Preview {
    float background;
    float noise;
    float interior;
};

Preview preview(vec2 centre, float side) {
    float block = side / PROXY_BLOCKS;
    int plain = 0;
    int interior = 0;
    int pairs = 0;
    int jumps = 0;
    for (int j = 0; j < PROXY_SIDE; ++j) {
        for (int i = 0; i < PROXY_SIDE; ++i) {
            vec2 p = vec2(centre.x + ((float(i) + 0.5) / float(PROXY_SIDE) - 0.5) * side,
                     centre.y + ((float(j) + 0.5) / float(PROXY_SIDE) - 0.5) * side);
            Orbit e = mandelbrot(vec2(0.0), p);
            if (e.count < 0.0) {
                ++interior;
                ++plain;
                continue;
            }
            if (glowWeight(e.distance, block) < BACKGROUND_WEIGHT) {
                ++plain;
                continue;
            }
            // The noise test on a pair: this block and the next one along x.
            Orbit next = mandelbrot(vec2(0.0), vec2(p.x + block, p.y));
            if (next.count >= 0.0 && glowWeight(next.distance, block) >= BACKGROUND_WEIGHT) {
                ++pairs;
                jumps += hueDistance(e.count, next.count) > NOISE_JUMP ? 1 : 0;
            }
        }
    }
    float samples = float(PROXY_SIDE * PROXY_SIDE);
    return Preview(float(plain) / samples, pairs > 0 ? float(jumps) / float(pairs) : 1.0,
                   float(interior) / samples);
}

bool looksGood(Preview q) {
    return q.background >= PROXY_BACKGROUND_LOW && q.background <= PROXY_BACKGROUND_HIGH
        && q.noise <= PROXY_NOISE_MAX;
}

// How close a preview comes to looking good: the fallback when none does.
float previewScore(Preview q) {
    return -abs(q.background - 0.5 * (PROXY_BACKGROUND_LOW + PROXY_BACKGROUND_HIGH)) - q.noise;
}

int structureOf(Preview q) {
    return q.interior >= BULB_INTERIOR ? BULB : q.noise >= LACE_NOISE ? LACE : FILAMENT;
}

// The centre of cell `cell` (row-major) of the candidate grid over the turned parent view.
vec2 gridPoint(Camera v, int cell, float c, float s) {
    float ox = ((float(cell % GRID) + 0.5) / float(GRID) - 0.5) * GRID_SPAN * v.width;
    float oy = ((float(cell / GRID) + 0.5) / float(GRID) - 0.5) * GRID_SPAN * v.width;
    return vec2(v.centre.x + c * ox - s * oy, v.centre.y + s * ox + c * oy);
}

int setBits(uint x) {
    x = x - ((x >> 1) & 0x55555555u);
    x = (x & 0x33333333u) + ((x >> 2) & 0x33333333u);
    x = (x + (x >> 4)) & 0x0F0F0F0Fu;
    return int((x * 0x01010101u) >> 24);
}

// The cell of candidate `index` (from 0, in grid order) among the cells set in `mask`.
int candidateCell(uint mask[GRID * GRID / 32], int index) {
    for (int w = 0; w < GRID * GRID / 32; ++w) {
        int here = setBits(mask[w]);
        if (index < here) {
            for (int b = 0; b < 32; ++b) {
                if ((mask[w] & (1u << uint(b))) != 0u) {
                    if (index == 0) {
                        return 32 * w + b;
                    }
                    --index;
                }
            }
        }
        index -= here;
    }
    return 0;
}

// One step down the distance gradient onto the edge, at most half a child view.
vec2 ontoEdge(vec2 p, float side) {
    Orbit e = mandelbrot(vec2(0.0), p);
    if (e.count < 0.0) {
        return p;
    }
    vec2 gradient = vec2(e.dz.x * e.z.x + e.dz.y * e.z.y, -(e.dz.y * e.z.x - e.dz.x * e.z.y));
    float size = length(gradient);
    float stride = min(e.distance, 0.5 * side);
    return size > 0.0 ? p - stride * gradient / size : p;
}

// The child of view `v` for name hash `h`. The hash picks a zoom and a wanted structure;
// candidates near the edge are tried in hash order and the first whose preview looks good
// with the wanted structure wins, else the first that looks good, else the same at the next
// zoom, else the best-scored.
Camera mandelbrotChild(Camera v, uint h) {
    float c = cos(v.turn);
    float s = sin(v.turn);
    uint mask[GRID * GRID / 32];
    for (int w = 0; w < GRID * GRID / 32; ++w) {
        mask[w] = 0u;
    }
    int count = 0;
    for (int cell = 0; cell < GRID * GRID; ++cell) {
        Orbit e = mandelbrot(vec2(0.0), gridPoint(v, cell, c, s));
        // Near the edge at the child's scale, judged at the middle zoom; interior cells are not.
        if (e.count >= 0.0 && e.distance < BAND * (v.width / ZOOMS[1])) {
            mask[cell / 32] |= 1u << uint(cell % 32);
            ++count;
        }
    }
    int zoom = int(mixBits(h ^ 0x9e3779b9u) % 3u);
    uint asked = mixBits(h ^ 0x7f4a7c15u) % 5u;
    int wanted = asked < 2u ? BULB : asked < 4u ? LACE : FILAMENT;
    float bestScore = -1e9;
    vec2 best = v.centre;
    float bestSide = v.width / ZOOMS[zoom];
    bool found = false;
    for (int attempt = 0; attempt < 2 && !found; ++attempt) {
        float side = v.width / ZOOMS[(zoom + attempt) % 3];
        bool passed = false;
        vec2 firstGood = vec2(0.0);
        if (count > 0) {
            uint start = mixBits(h) % uint(count);
            int tries = min(TRIES, count);
            for (int k = 0; k < tries; ++k) {
                int index = int((start + uint(k * count / tries)) % uint(count));
                vec2 p = ontoEdge(gridPoint(v, candidateCell(mask, index), c, s), side);
                Preview q = preview(p, side);
                float score = previewScore(q);
                bool good = looksGood(q);
                if (good && structureOf(q) == wanted) {
                    best = p;
                    bestSide = side;
                    found = true;
                    break;
                }
                if (good && !passed) {
                    passed = true;
                    firstGood = p;
                }
                if (score > bestScore) {
                    bestScore = score;
                    best = p;
                    bestSide = side;
                }
            }
        }
        if (!found && passed) {
            best = firstGood;
            bestSide = side;
            found = true;
        }
    }
    float turn = v.turn + TURN_MAX * (2.0 * random(h ^ 0x27d4eb2fu) - 1.0);
    return Camera(best, max(bestSide, MIN_WIDTH), turn);
}

// The camera of the current folder: home's view, then one spot per level. Costly (up to
// about 1.5 million iterations), so it runs in one texel on the frame the folder changes.
Camera mandelbrotWalk() {
    Camera v = Camera(HOME_CENTRE, HOME_WIDTH, 0.0);
    int levels = min(folderDepth(), MANDELBROT_LEVELS);
    for (int level = 0; level < levels; ++level) {
        uint h = levelHash(level, MANDELBROT_LEVELS);
        if (level == 0) {
            vec3 anchor = ANCHORS[int(mixBits(h ^ 0x2545f491u) % uint(ANCHOR_COUNT))];
            v = Camera(anchor.xy, 4.0 / anchor.z, 0.0);
        } else {
            v = mandelbrotChild(v, h);
        }
    }
    return v;
}

// ---- The pearls ----

// The circles at `t`: they breathe a little and the ring turns one symmetry step a day.
struct Shape {
    float size;      // 1 = neighbours touch
    float rotation;  // radians
    float centre;    // the centre circle, 1 = tangent to the ring
};

Shape pearlShape(float t) {
    float a = TAU * t / DAY_SECONDS;
    return Shape(PEARL_SIZE + SIZE_BREATH * sin(a), TAU / float(RING) * t / DAY_SECONDS,
                 1.0 - CENTRE_BREATH * (0.5 - 0.5 * cos(2.0 * a)));
}

// Mirror circle `k` (RING: the centre one): centre xy, radius z.
vec3 mirror(Shape s, int k) {
    float radius = s.size * sin(PI / float(RING));
    if (k == RING) {
        return vec3(0.0, 0.0, s.centre * (1.0 - radius));
    }
    float a = s.rotation + TAU * float(k) / float(RING);
    return vec3(cos(a), sin(a), radius);
}

vec2 invertPoint(vec2 p, vec3 m) {
    vec2 d = p - m.xy;
    return m.xy + m.z * m.z / dot(d, d) * d;
}

vec3 invertCircle(vec3 c, vec3 m) {
    vec2 d = c.xy - m.xy;
    float s = m.z * m.z / (dot(d, d) - c.z * c.z);
    return vec3(m.xy + s * d, abs(s) * c.z);
}

// How the inversion in `m` carries a tangent vector `e` at point `p`: it mirrors it and
// scales it by R^2 / |p - m|^2. Either way, as the inversion is its own inverse.
vec2 carryTangent(vec2 e, vec2 p, vec3 m) {
    vec2 u = p - m.xy;
    float u2 = dot(u, u);
    vec2 square = vec2(u.x * u.x - u.y * u.y, 2.0 * u.x * u.y);
    return -(m.z * m.z / (u2 * u2)) * vec2(e.x * square.x + e.y * square.y,
                                          e.x * square.y - e.y * square.x);
}

// A folder's circle, as the word of mirrors leading to it: letter i (0 to RING) in bits
// 3i..3i+2. The word w shows the circle R_w0(R_w1(...C_wn)), C_k the mirror circles and R_k
// the inversion in C_k.
struct Word {
    uint letters;
    int length;
};

int letterAt(Word w, int i) {
    return int((w.letters >> uint(3 * i)) & 7u);
}

Word append(Word w, int letter) {
    return Word(w.letters | (uint(letter) << uint(3 * w.length)), w.length + 1);
}

Word truncated(Word w, int length) {
    return Word(w.letters & ((1u << uint(3 * length)) - 1u), length);
}

bool startsWith(Word w, Word prefix) {
    return prefix.length <= w.length && truncated(w, prefix.length).letters == prefix.letters;
}

int sharedLength(Word a, Word b) {
    int n = 0;
    while (n < min(a.length, b.length) && letterAt(a, n) == letterAt(b, n)) {
        ++n;
    }
    return n;
}

// The current folder's word. The root's children are the RING + 1 mirror circles; those of a
// circle M(C_j) are the M(R_j(C_k)) for every k other than j, in order.
Word pearlsWord() {
    Word w = Word(0u, 0);
    int levels = min(folderDepth(), PEARLS_LEVELS);
    for (int level = 0; level < levels; ++level) {
        uint h = mixBits(levelHash(level, PEARLS_LEVELS));
        if (w.length == 0) {
            w = append(w, int(h % uint(RING + 1)));
        } else {
            int last = letterAt(w, w.length - 1);
            int pick = int(h % uint(RING));
            w = append(w, pick < last ? pick : pick + 1);
        }
    }
    return w;
}

float pearlsRootWidth() {
    return PEARL_SPAN * (1.0 + (PEARL_SIZE + SIZE_BREATH) * sin(PI / float(RING)));
}

// The circle of a word of one letter or more: centre xy, radius z.
vec3 wordCircle(Word w, Shape s) {
    vec3 c = mirror(s, letterAt(w, w.length - 1));
    for (int i = w.length - 2; i >= 0; --i) {
        c = invertCircle(c, mirror(s, letterAt(w, i)));
    }
    return c;
}

// Deep circles are far below fp32's resolution in the plane, so a view of one is drawn by
// pulling its pixels back through the word. Chain point k is the circle's centre pulled back
// through the word's first k letters; the last one, x0, sits at an ordinary scale next to the
// word's last mirror. Each is computed as the image of the next (images shrink, so they are
// well conditioned) from x0 = R_j(M^-1(infinity)), with M the word without its last letter j.
// No array of the points: on iris each runtime-indexed access becomes an if-else tree, copied
// at every inlined call site, so a point is recomputed instead.
vec2 wordPoint(Word w, Shape s, int k) {
    vec2 z = mirror(s, letterAt(w, 0)).xy;
    for (int i = 1; i < w.length; ++i) {
        z = invertPoint(z, mirror(s, letterAt(w, i)));
    }
    for (int i = w.length - 2; i >= k; --i) {
        z = invertPoint(z, mirror(s, letterAt(w, i)));
    }
    return z;
}

// The settled camera of word `w`'s folder, pulled back through its first `frame` letters
// (frame < length; the root's camera for the empty word).
Camera wordCamera(Word w, int frame, Shape s) {
    if (w.length == 0) {
        return Camera(vec2(0.0), pearlsRootWidth(), s.rotation);
    }
    float width = 2.0 * wordCircle(w, s).z * PEARL_MARGIN;
    vec2 e = width * vec2(cos(s.rotation), sin(s.rotation));
    vec2 at;
    for (int k = 0; k <= frame; ++k) {
        at = wordPoint(w, s, k);
        e = k < frame ? carryTangent(e, at, mirror(s, letterAt(w, k))) : e;
    }
    return Camera(at, length(e), atan(e.y, e.x));
}

// A camera moves between a circle and its child pulled back through the parent's word
// without its last letter: both ends then lie at an ordinary scale, one or two levels down.
int frameLength(Word deeper) {
    return max(deeper.length - 2, 0);
}

struct Reflected {
    float count;      // for the palette; -1: deeper than the detail drawn, an empty disc
    float distance;   // to the nearest circle, in the plane
    int reflections;
};

// A point reflected in the mirrors until it lies in none, after `done` reflections that
// shrank space `scale` times. The count follows reflections and how much space shrank; the
// distance is to the nearest circle, scaled back. A point still bouncing at the cap counts as
// on the edge.
Reflected reflectOut(vec2 p, int done, float scale, Shape s, int most) {
    float radius = s.size * sin(PI / float(RING));
    float centre = s.centre * (1.0 - radius);
    vec2 ring[RING];
    for (int k = 0; k < RING; ++k) {
        float a = s.rotation + TAU * float(k) / float(RING);
        ring[k] = vec2(cos(a), sin(a));
    }
    for (int n = done; n < MAX_REFLECTIONS; ++n) {
        if (n >= most) {
            return Reflected(-1.0, 0.0, n);
        }
        bool reflected = false;
        for (int k = 0; k < RING && !reflected; ++k) {
            vec2 d = p - ring[k];
            float d2 = dot(d, d);
            if (d2 < radius * radius) {
                if (d2 < 1e-30) {
                    return Reflected(8.0 * float(n), 0.0, n);
                }
                float f = radius * radius / d2;
                p = ring[k] + d * f;
                scale = min(scale * f, MAX_SCALE);
                reflected = true;
            }
        }
        float p2 = dot(p, p);
        if (!reflected && p2 < centre * centre) {
            if (p2 < 1e-30) {
                return Reflected(8.0 * float(n), 0.0, n);
            }
            float f = centre * centre / p2;
            p *= f;
            scale = min(scale * f, MAX_SCALE);
            reflected = true;
        }
        if (!reflected) {
            float nearest = centre > 0.0 ? sqrt(p2) - centre : 1e9;
            for (int k = 0; k < RING; ++k) {
                nearest = min(nearest, length(p - ring[k]) - radius);
            }
            return Reflected(8.0 * float(n) + 6.0 * log(scale), nearest / scale, n);
        }
    }
    return Reflected(4.0 * float(MAX_REFLECTIONS), 0.0, MAX_REFLECTIONS);
}

// ---- Views ----

// A view as it is remembered. Mandelbrot: the camera is in the plane. Pearls: `word` is the
// deeper end of the stage the camera is on (a settled folder's own word, or [0] for the root)
// and the camera is pulled back through frameLength(word) of its letters.
struct View {
    int world;
    float glow;     // 0 to 1: multiplies every block's weight; fades across worlds
    float palette;  // palette steps added to every count, in [0, PALETTE_SIZE)
    float detail;   // pearls: reflections drawn; a fraction fades the deepest ones in
    Camera camera;
    vec2 drift;     // Mandelbrot: radius and phase of z0's daily loop
    Word word;
};

// A view as buffer B draws it. Pearls: `frame` is the word the pixels are pulled back
// through; `centre` lies in its plane, `width` and `turn` in the true plane.
struct Shot {
    int world;
    float glow;
    float palette;
    float detail;
    vec2 centre;
    float width;
    float turn;
    vec2 drift;
    Word frame;
};

const View BLANK = View(MANDELBROT, 0.0, 0.0, 0.0, Camera(HOME_CENTRE, HOME_WIDTH, 0.0),
                        vec2(0.0), Word(0u, 0));

// The settled pearls view of `w`.
View pearlsView(Word w, Shape s, float palette) {
    Word deeper = w.length > 0 ? w : Word(0u, 1);
    return View(PEARLS, 1.0, palette, float(w.length) + PEARL_DETAIL,
                wordCamera(w, frameLength(deeper), s), vec2(0.0), deeper);
}

// The settled pearls shot of `w`, drawn through the whole word but its last letter.
Shot pearlsShot(Word w, Shape s, float glow, float palette) {
    float detail = float(w.length) + PEARL_DETAIL;
    if (w.length == 0) {
        return Shot(PEARLS, glow, palette, detail, vec2(0.0), pearlsRootWidth(), s.rotation,
                    vec2(0.0), w);
    }
    float width = 2.0 * wordCircle(w, s).z * PEARL_MARGIN;
    return Shot(PEARLS, glow, palette, detail, wordPoint(w, s, w.length - 1), width, s.rotation, vec2(0.0),
                truncated(w, w.length - 1));
}

// How buffer B draws a view in flight: a pearls camera is carried out of its frame's plane by
// the derivative of the frame's mirrors at its centre.
Shot shotOf(View v, Shape s) {
    Camera c = v.camera;
    if (v.world == MANDELBROT) {
        return Shot(MANDELBROT, v.glow, v.palette, v.detail, c.centre, c.width, c.turn, v.drift,
                    v.word);
    }
    Word frame = truncated(v.word, frameLength(v.word));
    vec2 chain[PEARLS_LEVELS];
    chain[frame.length] = c.centre;
    vec2 e = c.width * vec2(cos(c.turn), sin(c.turn));
    for (int k = frame.length - 1; k >= 0; --k) {
        vec3 m = mirror(s, letterAt(frame, k));
        chain[k] = invertPoint(chain[k + 1], m);
        e = carryTangent(e, chain[k + 1], m);
    }
    return Shot(PEARLS, v.glow, v.palette, v.detail, c.centre, length(e), atan(e.y, e.x),
                vec2(0.0), frame);
}

// The current folder's view, once known (`target`: its pearls word): buffer A's walk for the
// Mandelbrot world.
View targetView(Word target, Shape s) {
    uint h = routeHash();
    float palette = PALETTE_SIZE * random(h ^ 0x165667b1u);
    if (inPearls()) {
        return pearlsView(target, s, palette);
    }
    vec4 walked = texelFetch(BufferA, ivec2(WALK, 0), 0);
    vec2 drifting = vec2(driftRadius(walked.z), TAU * random(h ^ 0x5bd1e995u));
    return View(MANDELBROT, 1.0, palette, 0.0, Camera(walked.xy, walked.z, walked.w), drifting,
                Word(0u, 0));
}

// ---- Transitions ----

View mandelbrotFlight(View from, View to, Path path, float t) {
    Camera c = cameraBetween(from.camera, to.camera, path, t);
    vec2 drifting = vec2(mix(from.drift.x, to.drift.x, t), mixAround(from.drift.y, to.drift.y, t, TAU));
    return View(MANDELBROT, mix(from.glow, to.glow, t), mixAround(from.palette, to.palette, t, PALETTE_SIZE),
                0.0, c, drifting, to.word);
}

// One stage of a pearls flight: the camera moves from `from` to `to` in the plane of the
// frame of `deeper`, the detail drawn with it.
struct Stage {
    Word deeper;
    Camera from;
    Camera to;
    float fromDetail;
    float toDetail;
};

// The words a pearls flight from `v` to `target` passes after its first stage: it starts at
// the deeper end of v's stage if that leads to target, else at its parent, climbs to the
// deepest word both share, then dives to target.
Word firstStop(View v, Word target) {
    return startsWith(target, v.word) ? v.word : truncated(v.word, v.word.length - 1);
}

int stageCount(View v, Word target) {
    Word first = firstStop(v, target);
    int overlap = sharedLength(first, target);
    return 1 + (first.length - overlap) + (target.length - overlap);
}

Stage stageAt(View v, Word target, int i, Shape s) {
    Word first = firstStop(v, target);
    int overlap = sharedLength(first, target);
    int climb = first.length - overlap;
    bool climbing = i <= climb;
    Word a = climbing ? truncated(first, first.length - i + 1) : truncated(target, overlap + i - climb - 1);
    Word b = climbing ? truncated(first, first.length - i) : truncated(target, overlap + i - climb);
    Word deeper = i == 0 ? v.word : climbing ? a : b;
    Camera from = v.camera, to;  // stage 0 leaves v's own camera; its b is `first` itself
    for (int end = i == 0 ? 1 : 0; end < 2; ++end) {  // one inlined wordCamera(), not three
        to = wordCamera(end == 0 ? a : b, frameLength(deeper), s);
        from = end == 0 ? to : from;
    }
    return Stage(deeper, from, to, i == 0 ? v.detail : float(a.length) + PEARL_DETAIL,
                 float(b.length) + PEARL_DETAIL);
}

// The pearls flight `age` seconds in, and its length `flight`. One loop walks the stages twice,
// so stageAt() is inlined once: the first pass adds up their path lengths, the second stops a
// fraction t of the way along, at an even pace through them.
View pearlsFlight(View from, View to, Word target, float age, Shape s, out float flight) {
    int stages = stageCount(from, target);
    Stage st;
    Path path;
    float t = 0.0, along = 0.0, u = 1.0;
    flight = 0.0;
    for (int i = 0; i < 2 * stages; ++i) {
        if (i == stages) {
            t = easeInOutCubic(max(age, 0.0) / flightSeconds(flight));
            along = t * flight;
        }
        st = stageAt(from, target, i < stages ? i : i - stages, s);
        path = pathBetween(st.from, st.to);
        float stage = abs(path.length);
        if (i < stages) {
            flight += stage;
        } else if (along <= stage || i == 2 * stages - 1) {
            u = stage > 0.0 ? clamp(along / stage, 0.0, 1.0) : 1.0;
            break;
        } else {
            along -= stage;
        }
    }
    Camera c = cameraBetween(st.from, st.to, path, u);
    return View(PEARLS, mix(from.glow, to.glow, t), mixAround(from.palette, to.palette, t, PALETTE_SIZE),
                mix(st.fromDetail, st.toDetail, u), c, vec2(0.0), st.deeper);
}

// One world fading out over the first half, the other in over the second; the outgoing view
// zooms in a little as it goes.
View fadeOut(View from, float t) {
    View v = from;
    v.glow = from.glow * (1.0 - 2.0 * t);
    v.camera.width = from.camera.width / mix(1.0, FADE_ZOOM, 2.0 * t);
    return v;
}

// The view `age` seconds into the transition from `from` to `to` (the folder `target`'s).
// `settled`: it is `to` itself, glow aside, so it is drawn as a settled view.
View transition(View from, View to, Word target, float age, Shape s, out bool settled) {
    settled = true;
    if (from == to) {
        return to;
    }
    bool fly = from.world == to.world;
    Path path = pathBetween(from.camera, to.camera);  // the Mandelbrot flight's
    float flight = abs(path.length);
    View flown = fly && to.world == PEARLS ? pearlsFlight(from, to, target, age, s, flight) : to;
    float seconds = fly ? flightSeconds(flight) : FADE_SECONDS;
    if (age >= seconds) {
        return to;
    }
    float t = easeInOutCubic(max(age, 0.0) / seconds);
    if (!fly && t >= 0.5) {
        View v = to;
        v.glow = to.glow * (2.0 * t - 1.0);
        return v;
    }
    settled = false;
    if (!fly) {
        return fadeOut(from, t);
    }
    return to.world == PEARLS ? flown : mandelbrotFlight(from, to, path, t);
}

// ---- Buffer A: the view's memory ----

vec4 wordTexel(Word w) {
    return vec4(float(w.letters & 0xFFFFu), float(w.letters >> 16), float(w.length), 0.0);
}

Word texelWord(vec4 t) {
    return Word(uint(t.x) | (uint(t.y) << 16), int(t.z + 0.5));
}

View readView(int at) {
    vec4 head = texelFetch(BufferA, ivec2(at, 0), 0);
    vec4 camera = texelFetch(BufferA, ivec2(at + 1, 0), 0);
    vec4 extra = texelFetch(BufferA, ivec2(at + 2, 0), 0);
    int world = int(head.x + 0.5);
    bool pearls = world == PEARLS;
    return View(world, head.y, head.z, head.w, Camera(camera.xy, camera.z, camera.w),
                pearls ? vec2(0.0) : extra.xy, pearls ? texelWord(extra) : Word(0u, 0));
}

// Texel `part` (0 to 2) of a view.
vec4 viewTexel(View v, int part) {
    if (part == 0) {
        return vec4(float(v.world), v.glow, v.palette, v.detail);
    }
    if (part == 1) {
        return vec4(v.camera.centre, v.camera.width, v.camera.turn);
    }
    return v.world == PEARLS ? wordTexel(v.word) : vec4(v.drift, 0.0, 0.0);
}

Shot readShot() {
    vec4 head = texelFetch(BufferA, ivec2(DRAWN, 0), 0);
    vec4 camera = texelFetch(BufferA, ivec2(DRAWN + 1, 0), 0);
    vec4 extra = texelFetch(BufferA, ivec2(DRAWN + 2, 0), 0);
    int world = int(head.x + 0.5);
    bool pearls = world == PEARLS;
    return Shot(world, head.y, head.z, head.w, camera.xy, camera.z, camera.w,
                pearls ? vec2(0.0) : extra.xy, pearls ? texelWord(extra) : Word(0u, 0));
}

vec4 shotTexel(Shot v, int part) {
    if (part == 0) {
        return vec4(float(v.world), v.glow, v.palette, v.detail);
    }
    if (part == 1) {
        return vec4(v.centre, v.width, v.turn);
    }
    return v.world == PEARLS ? wordTexel(v.frame) : vec4(v.drift, 0.0, 0.0);
}

bool sameShot(Shot a, int at) {
    for (int part = 0; part < 3; ++part) {
        if (shotTexel(a, part) != texelFetch(BufferA, ivec2(at + part, 0), 0)) {
            return false;
        }
    }
    return true;
}

// The time of day the shapes drift to, held for DRIFT_STEP_SECONDS so the blocks redraw
// rarely. A step is a whole number of seconds after midnight, so the wrap to 0 is one more
// step and the drift, closed daily, does not jump.
float driftTime() {
    return DRIFT_STEP_SECONDS * floor(iDate.w / DRIFT_STEP_SECONDS);
}

// True until WALK holds the current folder's walk: from the frame the folder changes (the
// walk runs then) to the next one, when every texel can read it.
bool walkPending() {
    vec4 walked = texelFetch(BufferA, ivec2(WALK_HASH, 0), 0);
    uint hash = uint(walked.x) | (uint(walked.y) << 16);
    return tililixBufferFrame.x == 0 || walked.z < 0.5 || hash != tililixDirectoryHash;
}

vec4 walkTexel() {
    if (!walkPending()) {
        return texelFetch(BufferA, ivec2(WALK, 0), 0);
    }
    if (inPearls()) {
        return vec4(0.0);
    }
    Camera c = mandelbrotWalk();
    return vec4(c.centre, c.width, c.turn);
}

struct Memory {
    View from;
    View shown;
    Shot drawn;
    vec4 clock;
    float driftTime;
    bool redraw;   // buffer B must colour its blocks again this frame
};

// This frame's views. While a new folder's view is on its way, everything holds exactly as
// last frame (a pane's first frame stays blank). The frame it lands, a transition starts from
// what was on screen, mid-transition or not, so cd-ing again never jumps; its clock is the
// directory's age from that frame on. A pane's first view lands at once.
Memory remember() {
    vec4 pane = texelFetch(BufferA, ivec2(PANE, 0), 0);
    if (walkPending()) {
        if (tililixBufferFrame.x == 0) {
            Shot none = shotOf(BLANK, pearlShape(0.0));
            return Memory(BLANK, BLANK, none, vec4(0.0, 1.0, 0.0, 0.0), driftTime(), true);
        }
        vec4 clock = texelFetch(BufferA, ivec2(CLOCK, 0), 0);
        clock.y = 1.0;
        return Memory(readView(FROM), readView(SHOWN), readShot(), clock, pane.w,
                      pane.xy != iResolution.xy);
    }
    float t = driftTime();
    Shape s = pearlShape(t);
    Word target = pearlsWord();
    View to = targetView(target, s);
    View from = readView(FROM);
    vec4 clock = texelFetch(BufferA, ivec2(CLOCK, 0), 0);
    float age = tililixDirectoryAge;
    if (clock.z < 0.5) {
        from = to;
        clock = vec4(-1e9, 0.0, 1.0, 0.0);
    } else if (clock.y > 0.5) {
        from = readView(SHOWN);
        clock = vec4(age, 0.0, 1.0, 0.0);
    }
    bool settled;
    View shown = transition(from, to, target, age - clock.x, s, settled);
    Shot drawn = settled && shown.world == PEARLS ? pearlsShot(target, s, shown.glow, shown.palette)
                                                  : shotOf(shown, s);
    bool redraw = !sameShot(drawn, DRAWN) || pane.xy != iResolution.xy || pane.w != t;
    return Memory(from, shown, drawn, clock, t, redraw);
}

// Runs for each of buffer A's 13 texels; reading BufferA here gives last frame's values.
vec4 bufferA(vec2 fragCoord) {
    int at = int(fragCoord.x);
    if (at == WALK) {
        return walkTexel();
    }
    if (at == WALK_HASH) {
        uint hash = tililixDirectoryHash;
        return vec4(float(hash & 0xFFFFu), float(hash >> 16), 1.0, 0.0);
    }
    Memory m = remember();
    if (at < SHOWN) {
        return viewTexel(m.from, at - FROM);
    }
    if (at < DRAWN) {
        return viewTexel(m.shown, at - SHOWN);
    }
    if (at < CLOCK) {
        return shotTexel(m.drawn, at - DRAWN);
    }
    if (at == CLOCK) {
        return m.clock;
    }
    return vec4(iResolution.xy, m.redraw ? 1.0 : 0.0, m.driftTime);
}

// ---- Buffer B: the blocks ----

// The block side (px): BLOCK_PX, or more when the pane has over 512 blocks a side.
float blockSide() {
    float largest = max(iResolution.x, iResolution.y);
    return max(BLOCK_PX, ceil(largest / BUFFER_B_SIDE));
}

// Whole blocks across and down; the page leaves the last partial ones uncoloured.
vec2 blockGrid() {
    return floor(iResolution.xy / blockSide());
}

struct Block {
    float count;   // -1: no colour
    float weight;
};

Block mandelbrotBlock(Shot v, vec2 offset, float t, float block) {
    Orbit e = mandelbrot(drift(v.drift.x, v.drift.y, t), v.centre + offset);
    return Block(e.count, glowWeight(e.distance, block));
}

// The pixel, `offset` from the view's centre in the true plane, is pulled back through the
// frame's mirrors one at a time. Each inversion maps the centre's chain point to the next and
// the offset by the exact difference R^2 (d|u|^2 - u(2u.d + |d|^2)) / (|u + d|^2 |u|^2),
// u = chain point - mirror centre, so offsets far below fp32's resolution of the plane survive.
Block pearlsBlock(Shot v, vec2 offset, Shape s, float block) {
    int frame = v.frame.length;
    int full = int(v.detail);
    int most = full + 1;
    vec2 d = offset;
    float scale = 1.0;
    int k = 0;
    vec2 at;  // chain point k, recomputed (see wordPoint())
    for (; k <= frame; ++k) {
        at = v.centre;
        for (int i = frame - 1; i >= k; --i) {
            at = invertPoint(at, mirror(s, letterAt(v.frame, i)));
        }
        vec3 m = mirror(s, letterAt(v.frame, k));
        vec2 u = at - m.xy;
        vec2 w = u + d;
        float w2 = dot(w, w);
        if (k == frame || w2 >= m.z * m.z) {
            break;  // past the frame, or not in the expected mirror: carry on from the plain point
        }
        float u2 = dot(u, u);
        float r2 = m.z * m.z;
        float ud = 2.0 * dot(u, d) + dot(d, d);
        d = r2 / (w2 * u2) * (d * u2 - u * ud);
        scale = min(scale * r2 / w2, MAX_SCALE);
    }
    Reflected r = reflectOut(at + d, k, scale, s, most);
    float fading = r.reflections == full ? fract(v.detail) : 1.0;
    return Block(r.count, fading * glowWeight(r.distance, block));
}

vec4 bufferB(vec2 fragCoord) {
    ivec2 block = ivec2(fragCoord);
    vec2 grid = blockGrid();
    if (any(greaterThanEqual(vec2(block), grid))) {
        return vec4(0.0);
    }
    vec4 pane = texelFetch(BufferA, ivec2(PANE, 0), 0);
    if (tililixBufferFrame.y != 0 && pane.z < 0.5) {
        return texelFetch(BufferB, block, 0);  // last frame's colour: nothing moved
    }
    Shot v = readShot();
    if (v.glow <= 0.0) {
        return vec4(0.0);
    }
    // The point block (i, j) samples, as the page does: row j grows downward.
    float side = v.width / min(grid.x, grid.y);  // one block's side, in the plane
    vec2 offset = (vec2(block) - 0.5 * grid) * side;
    float c = cos(v.turn);
    float s = sin(v.turn);
    offset = vec2(c * offset.x - s * offset.y, s * offset.x + c * offset.y);
    Block b = v.world == PEARLS ? pearlsBlock(v, offset, pearlShape(pane.w), side)
                                : mandelbrotBlock(v, offset, pane.w, side);
    if (b.count < 0.0) {
        return vec4(0.0);
    }
    return vec4(escapeColour(b.count, v.palette), v.glow * b.weight);
}

// ---- Layers ----

// The blocks mixed into the scheme's background in OKLCH, by CANVAS_OPACITY times each
// block's weight: the colour keeps the palette's hue; its lightness and chroma fade into
// the background's. So it glows near the edge and fades out farther away, and blocks
// inside a set leave the background alone.
vec4 background(vec2 fragCoord, vec4 picture) {
    float side = blockSide();
    ivec2 block = ivec2(floor(vec2(fragCoord.x, iResolution.y - fragCoord.y) / side));
    if (any(greaterThanEqual(vec2(block), blockGrid())) || picture.a <= 0.0) {
        return picture;
    }
    vec4 fractal = texelFetch(BufferB, block, 0);
    float strength = CANVAS_OPACITY * fractal.a;
    if (strength <= 0.0) {
        return picture;
    }
    // `picture` is premultiplied linear: blend its colour, keep its alpha.
    vec3 base = toOklch(picture.rgb / picture.a);
    vec3 glow = toOklch(toLinear(fractal.rgb));
    vec3 shown = fromOklch(vec3(mix(base.xy, glow.xy, strength), glow.z));
    return vec4(shown * picture.a, picture.a);
}
