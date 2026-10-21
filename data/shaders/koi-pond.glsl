// Koi pond: a few koi swim in quiet water behind the text, under shifting light, and lily
// pads float along its edges.
//
// An example Tililix shader; it does not run in Ghostty. Each function has one job:
//
//   bufferA()     keeps each lily pad's fade under the text from frame to frame, and the
//                 recent clicks; the koi swim loops worked out from the clock alone
//   bufferC()     works out the pond in blocks, pixel art (see PIXEL_BLOCK): its painted
//                 stone floor under moving light, the koi and their shadows, the water, and
//                 the lily pads on it
//   background()  paints each pixel its block's colour, snapped to a few levels and dithered
//
// Things to try: split the tab and watch a koi swim on from one pane into the next; resize
// the window and the koi and the lily pads keep their place on the pond; watch a koi rise to
// the surface and set off rings; click the water and watch it ring and the koi nearby drift
// over; run a command whose output reaches a lily pad and watch the pad slowly fade away, and
// come back once you clear the screen.
//
// The pond follows a layered design made in an image editor, blended as the editor blends
// (W3C modes on sRGB values): a painted stone floor seen through blue-teal water, the shadows
// the caustic network and the koi cast on it, the koi each at a depth of its own in the water,
// the caustic light of the surface over it all, fish included, and the lily pads lying on the
// surface over that (see Lily pads). The theme's background then lays one of two stacks over
// that scene, one for light backgrounds and one for dark, so the pond sits close to the
// background and the text keeps its contrast; the koi keep their own colours, the lily pads
// most of theirs. A soft box shadow in the theme's background sets the text runs off
// the pond. A context tint (root, ssh) leaves all that be and colours the water instead (see
// The stack).
//
// Every motion repeats a whole number of times per Tililix clock period (8192 s), so
// nothing jumps when the clock wraps (see cycle()).

#pragma tililix
#pragma tililix buffer A size 32x32 precision 32
#pragma tililix buffer B size 64x81 precision 32
#pragma tililix buffer C size 512x512 precision 16

const float TAU = 6.28318530718;

// Test switches, each a `#define` line the tests put right after the `#pragma tililix`
// marker: KOI_LAYERS_OFF draws the floor and the water alone (no caustics, koi, rings, pokes
// or lily pads); KOI_NO_DITHER leaves the output undithered; KOI_NO_PALETTE leaves the
// blocks' colours unsnapped (see PIXEL_PALETTE_ON); KOI_COUNT_COST paints each pixel's count
// of costly calls instead of its colour (see costPixel()). COST(n) adds n to that count; it
// is empty otherwise.
#ifdef KOI_LAYERS_OFF
const bool LAYERS_ON = false;
#else
const bool LAYERS_ON = true;
#endif
// The scene without the theme's layers. For judging the pond's own look; off for use.
const bool RAW_SCENE = false;
#ifdef KOI_NO_DITHER
const bool DITHER_ON = false;
#else
const bool DITHER_ON = true;
#endif
#ifdef KOI_COUNT_COST
int costCount = 0;
#define COST(n) costCount += (n)
#else
#define COST(n)
#endif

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
    COST(1);
    uvec2 i = uvec2(floor(p));
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    float bottom = mix(corner(i), corner(i + uvec2(1u, 0u)), u.x);
    float top = mix(corner(i + uvec2(0u, 1u)), corner(i + uvec2(1u, 1u)), u.x);
    return mix(bottom, top, u.y);
}

// sRGB to linear, the exact curve, clamped to [0, 1]: the pond blends in sRGB, pictures are
// premultiplied linear.
vec3 toLinear(vec3 srgb) {
    vec3 c = clamp(srgb, 0.0, 1.0);
    return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(0.04045, c));
}

// Linear to sRGB, the exact curve, clamped to [0, 1].
vec3 toSrgb(vec3 linear) {
    vec3 c = clamp(linear, 0.0, 1.0);
    return mix(12.92 * c, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, c));
}

// Relative luminance of linear sRGB (Rec. 709 weights).
float luminance(vec3 linear) {
    return dot(linear, vec3(0.2126, 0.7152, 0.0722));
}

// Björn Ottosson's OKLab from linear sRGB: its L says whether a background reads light.
vec3 oklabFromLinear(vec3 c) {
    COST(1);
    vec3 lms = mat3(0.4122214708, 0.2119034982, 0.0883024619,
                    0.5363325363, 0.6806995451, 0.2817188376,
                    0.0514459929, 0.1073969566, 0.6299787005) * c;
    lms = sign(lms) * pow(abs(lms), vec3(1.0 / 3.0));
    return mat3(0.2104542553, 1.9779984951, 0.0259040371,
                0.7936177850, -2.4285922050, 0.7827717662,
                -0.0040720468, 0.4505937099, -0.8086757660) * lms;
}

// Linear sRGB from OKLab, oklabFromLinear()'s inverse; not clamped, so a channel outside
// [0, 1] tells the colour is out of the sRGB gamut.
vec3 linearFromOklab(vec3 lab) {
    vec3 lms = mat3(1.0, 1.0, 1.0,
                    0.3963377774, -0.1055613458, -0.0894841775,
                    0.2158037573, -0.0638541728, -1.2914855480) * lab;
    return mat3(4.0767416621, -1.2684380046, -0.0041960863,
                -3.3077115913, 2.6097574011, -0.7034186147,
                0.2309699292, -0.3413193965, 1.7076147010) * (lms * lms * lms);
}

// ---- The pane ----

// One cell's height in px: the unit of what keeps to the text (its calm, the margins the
// lily pads and the rings keep from it).
float cellHeight() {
    return tililixCellSize.y > 0.0 ? tililixCellSize.y : 16.0;
}

// The tab's size in px; a pane that does not know its tab yet acts as the whole tab.
vec2 tabSize() {
    return tililixTabSize.x > 0.0 ? tililixTabSize : iResolution.xy;
}

// The pond's unit of sizes and speeds, in px: the "cell height" of every pond length below. A
// tab POND_ROWS cell heights tall takes the cell height; a taller one a unit grown by the
// square root of how much taller it is (POND_GROWTH), so a big screen shows a bigger pond
// with somewhat bigger koi, neither the same pond zoomed in nor a sea of small ones. The tab
// is never taken as shorter than the pane: one measured before it took its size would shrink
// the unit, and the pond's work grows as its square shrinks.
const float POND_ROWS = 30.0;
const float POND_GROWTH = 0.5;

float pondUnit() {
    float rows = max(tabSize().y, iResolution.y) / cellHeight();
    return cellHeight() * pow(max(rows / POND_ROWS, 1.0), POND_GROWTH);
}

// The bottom-left corner of this pane, in px from the tab's bottom-left.
vec2 paneOrigin() {
    return tililixPaneRect.xy * tabSize();
}

// ---- The camera ----

// The pond is seen through a tilted camera, not from straight above: the view pitches
// TILT_DEGREES from the vertical, the tab's top edge looks farther across the pond, and its
// vertical field of view is TILT_FIELD_DEGREES. One camera serves the whole tab, so the pond
// runs on across panes; everything lying on it (floor, caustics and their shadow, the map of
// where they show, the koi and theirs) is drawn at the pond point pondPoint() gives. The
// illumination, the text's calm and the dither stay on the screen.
//
// A pinhole camera at height h over the pond, focal length f px, pitched by t: the ray through
// screen offset (x, y) px from the tab's centre is (x/f, sin t + (y/f) cos t, (y/f) sin t -
// cos t) in pond axes (right, ahead, up), and meets the pond at ray * h / (cos t - (y/f)
// sin t). Taking h = f cos t, so a pond length across the centre row is a screen length, and
// measuring from where the centre ray lands, that point is
//   (x, y / cos t) / (1 - k y),  k = tan t / f
// a projective map of the tab rectangle onto a trapezoid of pond: lengths shrink by 1 - k y
// toward the top, and along the view by a further cos t (1 - k y), as on any tilted plane. The
// tab's half height H / 2 subtends half the field of view, f = H / (2 tan(field / 2)), so the
// top edge is drawn at (1 - a) / (1 + a) of the bottom's scale, a = tan(field / 2) tan t: 0.65
// at 30 and 40 degrees. Off, the pond point is the tab pixel itself. The floor and the koi
// are seen at the surface's pond point, without depth parallax: under a camera that never
// moves, it would only scale the floor a little about the camera's foot.
const bool TILT_ON = true;
const float TILT_DEGREES = 30.0;
const float TILT_FIELD_DEGREES = 40.0;

// The camera's constants for this tab: x is 1 / cos t, y is k (per px).
vec2 tiltCamera() {
    float t = radians(TILT_DEGREES);
    return vec2(1.0 / cos(t), 2.0 * tan(0.5 * radians(TILT_FIELD_DEGREES)) * tan(t) / tabSize().y);
}

// The pond point seen at tab pixel `tabPixel`, in pond px, y up: the tab's centre lands on
// itself, and across the centre row a pond px is a screen px, so lengths in text cell heights
// keep their size there.
vec2 pondPoint(vec2 tabPixel) {
    if (!TILT_ON) {
        return tabPixel;
    }
    vec2 camera = tiltCamera();
    vec2 centre = 0.5 * tabSize();
    vec2 d = tabPixel - centre;
    return centre + vec2(d.x, camera.x * d.y) / (1.0 - camera.y * d.y);
}

// pondPoint()'s derivative at tab pixel `tabPixel`: its columns are the pond moves of one
// screen pixel right and one up.
mat2 pondJacobian(vec2 tabPixel) {
    if (!TILT_ON) {
        return mat2(1.0);
    }
    vec2 camera = tiltCamera();
    vec2 d = tabPixel - 0.5 * tabSize();
    float s = 1.0 / (1.0 - camera.y * d.y);
    return mat2(s, 0.0, camera.y * d.x * s * s, camera.x * s * s);
}

// The tab pixel where pond point `pond` is seen, pondPoint()'s inverse.
vec2 tabPixelOf(vec2 pond) {
    if (!TILT_ON) {
        return pond;
    }
    vec2 camera = tiltCamera();
    vec2 centre = 0.5 * tabSize();
    vec2 e = pond - centre;
    float dy = e.y / (camera.x + camera.y * e.y);
    return centre + vec2(e.x * (1.0 - camera.y * dy), dy);
}

// How far one screen pixel at tab pixel `tabPixel` reaches on the pond, in pond px: the longer
// side of its footprint, so an edge ramped over it never aliases (exactly 1 with the tilt off).
// Every antialiasing ramp of a pond layer takes it instead of a pixel.
float pondPixel(vec2 tabPixel) {
    mat2 j = pondJacobian(tabPixel);
    return max(length(j[0]), length(j[1]));
}

// ---- Koi ----

// The koi wander, each round a home of its own, for good: it swims a slow, curvy loop about
// it (a circle bent into three soft lobes, turning slowly, its centre drifting), its heading
// along its path, now and then giving a few tail strokes and gliding on, and rising toward the
// surface or sinking toward the floor. Every motion is worked out from the clock alone (see
// koiAt()), so the koi need no memory and run on across panes unbroken.
//
// Where the koi live: a lattice of candidate homes KOI_SPACING text cell heights apart on the
// pond plane (see pondPoint()), each jittered a quarter of the spacing, with a loop of its own
// KOI_ROAM text cell heights round and its centre drifting up to KOI_DRIFT about the home. A
// candidate swims only where its whole loop and fish fit inside the tab (KOI_FIT text cell
// heights to spare), so the koi stay in view and a small tab gets small-loop koi, and only if
// its rank is under the tab's threshold (see koiThreshold()). The ranks nest: a quarter of the
// lattice points in each direction (one in 16) rank first, then every other point (3 in 16),
// then the rest, each level shuffled, and the ranks are spread so a threshold of x lets about
// x of all candidates swim, evenly spread at any density. The homes and the ranks lie on the
// pond as the floor does, and the threshold depends only on the tab's size in text cells, so a
// koi keeps its place on the floor and a resize only turns koi on or off. (With the tilt on,
// the floor and the koi both shift and scale on the screen when the tab's height or centre
// changes, together.) A koi never strays more than four spacings past its own lattice cell,
// so each pixel only looks at the 9 x 9 candidates round it, and pays for the koi only of
// those that swim.
const float KOI_SPACING = 6.0;
const vec2 KOI_ROAM = vec2(2.5, 8.0);
const float KOI_DRIFT = 1.0;
const float KOI_FIT = 0.3;
// The share of candidates that swim on a tab of ordinary size (about 6 koi on 1920 x 1080 at
// 20 px cells), raised on small tabs until about KOI_MIN_COUNT koi are expected to fit.
const float KOI_DENSITY = 0.035;
const float KOI_MIN_COUNT = 3.0;
// Neighbouring homes nearer than this share of their loops' sum do not both swim.
const float KOI_SEPARATION = 0.8;
// The lobes of a koi's loop turn once in about 1 / KOI_TURN seconds.
const float KOI_TURN = 1.0 / 60.0;
// A koi's length, tail fin included, at random per koi in this range (text cell heights);
// in its own frame it measures 2.5 scales from nose to tail tip.
const vec2 KOI_LENGTH = vec2(4.5, 7.5);
// Its cruising speed along its loop, at random per koi in this range, in its own lengths a
// second: a zen pace.
const vec2 KOI_PACE = vec2(0.5, 0.8);
// The swimming wave, a carp's: it starts small about mid-body and grows toward the tail,
// swaying the stalk KOI_SWIM scales either side while the head yaws a little the other way.
// The tail beats once every KOI_BEAT_LENGTH of the fish's lengths travelled, so a faster fish
// beats faster with the same sweep. The tail fin swings KOI_TAIL_SWING radians either side,
// its tip lagging the stalk by up to KOI_TAIL_LAG radians of the beat, so it bends like a
// flexible paddle.
const float KOI_SWIM = 0.12;
const float KOI_BEAT_LENGTH = 0.7;
const float KOI_TAIL_SWING = 0.3;
const float KOI_TAIL_LAG = 1.2;
// Burst and glide: every KOI_BURST_EVERY seconds (a random span per koi) the koi gives a few
// tail strokes, speeding up over the first BURST_RISE of the span, then glides on, its tail
// trailing with KOI_GLIDE_FLUTTER of its sweep, slowly losing speed. Its speed swings
// KOI_BURST of its pace about the cruise (see koiBurst()).
const vec2 KOI_BURST_EVERY = vec2(6.0, 15.0);
const float KOI_BURST = 0.8;
const float KOI_GLIDE_FLUTTER = 0.12;
// Into a turn the body curves into a gentle C, KOI_TURN_BEND of the path's own curve, and the
// tail fin swings KOI_TURN_TAIL radians to the outside per unit of turn (lengths over radius).
const float KOI_TURN_BEND = 0.6;
const float KOI_TURN_TAIL = 0.12;
// The fins: translucent membranes (KOI_FIN_ALPHA, their pale rim more) that follow the body
// like cloth in water, late and slowly. The pectoral (side) fins lie swept back along the
// flanks, KOI_FIN_TUCK radians off them, broad where they join the body; they spread by up to
// KOI_FIN_SPREAD radians when the fish has been slowing (the speed of the last two seconds),
// and drag behind its turns: the fin's root takes KOI_FIN_DRAG of the heading the body has
// turned through over the last half second, its trailing edge that of the last 1.5 seconds,
// so the inside fin billows out and the outside one lies flat. A slow ripple runs down them
// from root to edge, KOI_FIN_RIPPLE scales at the edge. The pelvic fins under the belly do the
// same, smaller. The dorsal fin is a pale line along the back, KOI_DORSAL its strength, raised
// when the fish slows or turns.
const float KOI_FIN_ALPHA = 0.55;
const float KOI_FIN_TUCK = 0.35;
const float KOI_FIN_SPREAD = 0.4;
const float KOI_FIN_DRAG = 0.5;
const float KOI_FIN_RIPPLE = 0.035;
const float KOI_DORSAL = 0.6;
// A koi's shadow lies KOI_SHADOW_REACH times as far off and as soft as the shadow model gives
// for its height (see SHADOW_OFFSET), so it peeks out from under the fish.
const float KOI_SHADOW_REACH = 1.5;

// Each koi rises and sinks slowly between these depths (in floor depths: 0 the surface, 1 the
// floor), lingering near the top and the bottom, over a minute or two (see koiAt()); the
// deeper, the more water over it (WATER_CLARITY), the softer its outline (KOI_DEPTH_SOFT text
// cell heights per floor depth), the nearer and sharper its shadow, and the smaller it looks,
// KOI_DEPTH_SCALE of its size from top to bottom. Overlapping koi are drawn deepest first.
const float KOI_DEPTH_MIN = 0.02;
const float KOI_DEPTH_MAX = 0.95;
const float KOI_DEPTH_SOFT = 0.25;
const float KOI_DEPTH_SCALE = 0.1;
// A koi touching the surface sets off rings at its mouth: two at a time, half a life apart,
// each left on the water where the mouth was when it set off, and never moving after. A ring
// is born at the snout's tip, KOI_RING_BIRTH text cell heights round, with a bright splash
// dot there for its first KOI_RING_SPLASH seconds, and spreads, ever slower, to
// KOI_RING_REACH text cell heights over KOI_RING_LIFE seconds. It is drawn as the caustics'
// light: a thin crisp crest (half KOI_RING_WIDTH text cell heights wide, from birth to the end
// of its life), thinner and KOI_RING_BIRTH_LIGHT as bright at birth, at its peak
// (KOI_RING_LIGHT) KOI_RING_PEAK seconds on, while the snout still touches it, then fading as
// it spreads and the koi swims away; a soft trough just inside darkens the water by up to KOI_RING_TROUGH; a
// second, fainter ripple follows inside at KOI_RING_INNER of the radius; and the crest bends
// the floor seen under it by up to KOI_RING_BEND text cell heights. Buffer A keeps
// KOI_RING_SLOTS rings, two each for the first surfacing koi of the tab (see koiRingSlot()).
// The text over a ring ripples with it: a crest KOI_RING_TEXT_BAND text cell heights wide
// pushes the glyphs outward and back by up to KOI_RING_TEXT_WARP screen px, in step with the
// ring (see warp()); 0 leaves the text still.
const bool KOI_SURFACE_RINGS = true;
const float KOI_RING_REACH = 2.5;
const float KOI_RING_LIFE = 1.8;
const float KOI_RING_BIRTH = 0.15;
const float KOI_RING_SPLASH = 0.15;
const float KOI_RING_BIRTH_LIGHT = 0.35;
const float KOI_RING_LIGHT = 1.0;
const vec2 KOI_RING_WIDTH = vec2(0.03, 0.09);
const float KOI_RING_TROUGH = 0.25;
const float KOI_RING_INNER = 0.6;
const float KOI_RING_PEAK = 0.08;
const float KOI_RING_BEND = 0.12;
const int KOI_RING_SLOTS = 16;
const float KOI_RING_TEXT_WARP = 3.0;
const float KOI_RING_TEXT_BAND = 0.6;
// The refraction a koi is seen through: KOI_REFRACTION of its depth's share of the network's
// bend, and KOI_REFRACTION_WAVES of the moving waves' (see surfaceWaves()). The full share
// sways a body like jelly; the floor keeps its full bend.
const float KOI_REFRACTION = 0.3;
const float KOI_REFRACTION_WAVES = 0.0;
// How much the caustics' map (see CAUSTIC_MAP_ON) fades the koi and their shadows with the
// light: 1 fades them as it does the caustics, 0 leaves them whole. A koi crosses a stretch of
// the map in about a second, so above 0 it pales and comes back as it swims.
const float KOI_PRESENCE = 0.0;
// The most koi composited at one pixel, deepest first; a fourth overlapping is left out.
const int KOI_LAYERS = 3;
// Off: no koi, nor their rings.
const bool KOI_ON = true;

// ---- Pokes ----

// A click on the cells pokes the water as a koi's mouth does: a ring spreads from it (see
// KOI_RING_BIRTH), CLICK_RING_LIGHT as strong, with the same splash, crest, trough, inner
// ripple and bend, and the same ripple through the text (see warp()); and the koi within a
// few body lengths drift toward it for a while. Tililix shows a pane only its own last press
// (any of the three buttons on the cells, not the header strip; one that starts a selection or
// that a program takes counts too, each press of a double click as well), so buffer A keeps
// the recent ones: a press is new when its moment changes (see clickSlot()). Its row 30 keeps
// the last CLICK_SLOTS presses for the rings, newest first; its row 29 the last POKE_SLOTS
// that pull the koi, where a press only takes a slot once the oldest has let go whole (and a
// ring's life more, for the koi's rings worked out in the past), so no pull ever stops short;
// one coming sooner sets off its ring but pulls nothing.
//
// The pull: a koi whose path lies d from a poke moves POKE_PULL of the way toward it, times
// exp(-(d / POKE_REACH)^2) (POKE_REACH in text cell heights, about three body lengths), so a
// koi right under the poke barely moves, one a couple of body lengths off moves most (up to
// 0.43 POKE_PULL POKE_REACH) and a far one not at all. The pull eases in over POKE_RISE
// seconds, holds for POKE_HOLD, then eases out over POKE_FALL; a newer poke makes the older
// ones let go at once, over POKE_FALL too, so a koi turns from one poke to the next without a
// jump. The koi's heading follows its path with the drift, the drift's speed counting at most
// POKE_TURN of the koi's own, so the heading never flips.
const bool POKE_ON = true;
const int CLICK_SLOTS = 8;
const float CLICK_RING_LIGHT = 1.0;
const int POKE_SLOTS = 6;
const float POKE_PULL = 0.6;
const float POKE_REACH = 15.0;
const float POKE_RISE = 1.5;
const float POKE_HOLD = 1.0;
const float POKE_FALL = 3.5;
const float POKE_TURN = 0.7;

// Buffer A's pull slots this frame (see loadPokes()): xy the poke (pond px), z its tab time,
// w 1 for a poke, 0 for none.
vec4 pokes[POKE_SLOTS];

// Seconds from tab time `at` to `ahead` seconds from now, wrapped into [-4096, 4096) so a
// moment kept from before the clock wrapped reads right; negative before it.
float sinceTab(float at, float ahead) {
    float halfPeriod = 0.5 * TILILIX_CLOCK_PERIOD;
    return mod(tililixTabTime + ahead - at + halfPeriod, TILILIX_CLOCK_PERIOD) - halfPeriod;
}

// The press Tililix shows this pane now, as a buffer A slot (see pokes); all 0 before any.
vec4 clickNow() {
    if (tililixClickAge < 0.0) {
        return vec4(0.0);
    }
    vec2 pond = pondPoint(paneOrigin() + tililixClickPosition);
    return vec4(pond, mod(tililixTabTime - tililixClickAge, TILILIX_CLOCK_PERIOD), 1.0);
}

// Reads buffer A's pull slots into pokes; none on the buffer's first frame.
void loadPokes() {
    for (int i = 0; i < POKE_SLOTS; ++i) {
        pokes[i] = POKE_ON && LAYERS_ON && tililixBufferFrame.x > 0 ? texelFetch(BufferA, ivec2(i, 29), 0)
                                                                    : vec4(0.0);
    }
}

// smoothstep(`from`, `to`, `x`) and its derivative against x.
vec2 easing(float from, float to, float x) {
    float u = clamp((x - from) / (to - from), 0.0, 1.0);
    return vec2(u * u * (3.0 - 2.0 * u), 6.0 * u * (1.0 - u) / (to - from));
}

// The drift the pokes give a koi whose own path has it at `position` moving at `velocity`
// (pond px, pond px a second), `ahead` seconds from now: xy the offset (pond px), zw its rate
// (pond px a second), both continuous in time.
vec4 pokeDrift(vec2 position, vec2 velocity, float ahead) {
    vec4 drift = vec4(0.0);
    float reach = POKE_REACH * pondUnit();
    for (int i = 0; i < POKE_SLOTS; ++i) {
        vec4 poke = pokes[i];
        float age = sinceTab(poke.z, ahead);
        if (poke.w <= 0.0 || age <= 0.0 || age >= POKE_RISE + POKE_HOLD + POKE_FALL) {
            continue;
        }
        vec2 rise = easing(0.0, POKE_RISE, age);
        vec2 fall = easing(POKE_RISE + POKE_HOLD, POKE_RISE + POKE_HOLD + POKE_FALL, age);
        vec2 hold = vec2(rise.x * (1.0 - fall.x), rise.y * (1.0 - fall.x) - rise.x * fall.y);
        if (i > 0) {
            vec2 go = easing(0.0, POKE_FALL, sinceTab(pokes[i - 1].z, ahead));
            hold = vec2(hold.x * (1.0 - go.x), hold.y * (1.0 - go.x) - hold.x * go.y);
        }
        vec2 d = poke.xy - position;
        float near = exp(-dot(d, d) / (reach * reach));
        float pull = POKE_PULL * hold.x * near;
        float pullRate = POKE_PULL * near * (hold.y + hold.x * 2.0 * dot(d, velocity) / (reach * reach));
        drift += vec4(pull * d, pullRate * d - pull * velocity);
    }
    return drift;
}

// A koi this frame.
struct Koi {
    vec2 position;  // pond px
    vec2 ahead;     // the unit pond direction its head points to
    float scale;    // pond px: its length over 2.5 (see KOI_LENGTH)
    float depth;    // in floor depths (1 the floor), KOI_DEPTH_MIN to KOI_DEPTH_MAX
    float shown;    // 1 swimming, 0 not (see KOI_SPACING)
    float pattern;  // its pattern's phase (radians)
    float beat;     // its swimming wave's phase now (radians)
    float swim;     // the wave's strength now: 1 beating, KOI_GLIDE_FLUTTER gliding
    float turn;     // its turn now, lengths over radius, positive to its left
    vec4 pectoral;  // its right (x, y) and left (z, w) pectoral fins' angle off the flank at
                    // the root and at the trailing edge, radians, outward positive
    float spread;   // how far it has been slowing, 0 to 1: the pelvic fins' opening
    float dorsal;   // how far its dorsal fin is raised, 0 to 1
    float ripple;   // the fins' ripple's phase now (radians)
    float speed;    // pond px a second
    float surface;  // how near it is to touching the surface, 0 to 1
    vec3 ground;    // its colours (sRGB): the body's ground and its patches
    vec3 patches;
};

// The design's five varieties, with the share of koi each gets: kohaku (red on white),
// hi utsuri (orange on black), shiro utsuri (black on white), yamabuki ogon (plain gold) and
// asagi (red on blue-grey). They are the koi's own colours, sRGB; the theme's layers leave
// them out (see The stack).
void koiVariety(float pick, out vec3 ground, out vec3 patches) {
    if (pick < 0.25) {
        ground = vec3(0.95);
        patches = vec3(0.85, 0.2, 0.05);
    } else if (pick < 0.45) {
        ground = vec3(0.05);
        patches = vec3(0.9, 0.4, 0.05);
    } else if (pick < 0.65) {
        ground = vec3(0.95);
        patches = vec3(0.05);
    } else if (pick < 0.85) {
        ground = vec3(0.9, 0.75, 0.2);
        patches = ground;
    } else {
        ground = vec3(0.6, 0.7, 0.85);
        patches = vec3(0.8, 0.2, 0.1);
    }
}

// A koi's loop, fixed per koi (see koiAt()).
struct KoiLoop {
    float roam;    // its radius, pond px
    float w;       // its cruising progress, radians a second
    float burst;   // its bursts a second
    float offset;  // where its burst cycle starts, a share of the cycle
    float c2;      // its two harmonics' sizes and phases
    float c3;
    float a;
    float b;
    float way;     // 1 counterclockwise, -1 clockwise
    float start;   // its phase at progress 0, radians
    float spin;    // its lobes' turning, turns a second
    float tilt;    // their angle at time 0, radians
};

// The shape of a burst over its cycle, theta in [0, 1): x the speed's swing (a share of
// KOI_BURST, mean 0 over the cycle), y its integral over theta (0 at both ends), z the stroke
// (1 while the koi beats its tail, easing in and out). A rise over BURST_RISE of the cycle
// times a decay over BURST_DECAY, so it peaks early and glides long; the speed jumps by a few
// hundredths where the cycle restarts, which nobody sees.
const float BURST_RISE = 0.08;
const float BURST_DECAY = 0.35;
vec3 koiBurst(float theta) {
    float both = 1.0 / (1.0 / BURST_DECAY + 1.0 / BURST_RISE);
    float peakAt = BURST_DECAY * both / (BURST_DECAY - both) * log(BURST_DECAY / both);
    float peak = exp(-peakAt / BURST_DECAY) - exp(-peakAt / both);
    float total = (BURST_DECAY * (1.0 - exp(-1.0 / BURST_DECAY)) - both * (1.0 - exp(-1.0 / both))) / peak;
    float swing = (exp(-theta / BURST_DECAY) - exp(-theta / both)) / peak - total;
    float sum = (BURST_DECAY * (1.0 - exp(-theta / BURST_DECAY)) - both * (1.0 - exp(-theta / both))) / peak
              - total * theta;
    float stroke = smoothstep(0.0, 0.03, theta) * smoothstep(peakAt + 0.06, peakAt - 0.02, theta);
    return vec3(swing, sum, stroke);
}

// Where loop `l` has the koi `ahead` seconds from now (negative: in the past): x its phase phi
// (radians), y its progress (radians, steady plus the bursts' surge), z the burst cycle's
// theta, w the surge (its speed over the cruise's). All from cycleAhead(), so seamless.
vec4 koiProgress(KoiLoop l, float ahead) {
    float theta = fract(cycleAhead(l.burst, ahead) / TAU + l.offset);
    vec3 burst = koiBurst(theta);
    float u = cycleAhead(l.w / TAU, ahead) + KOI_BURST * l.w / l.burst * burst.y;
    return vec4(l.way * u + l.start, u, theta, 1.0 + KOI_BURST * burst.x);
}

// The loop's direction (unscaled: its length is the speed's share from the loop's shape) and
// its second derivative at phase `phi`, both against phi; and its lobes' rotation `ahead`
// seconds from now.
mat2 koiSpin(KoiLoop l, float ahead) {
    float psi = cycleAhead(l.spin, ahead) + l.tilt;
    return mat2(cos(psi), sin(psi), -sin(psi), cos(psi));
}
vec2 koiAlong(KoiLoop l, float phi) {
    return vec2(-sin(phi), cos(phi)) + 2.0 * l.c2 * vec2(sin(l.a - 2.0 * phi), -cos(l.a - 2.0 * phi))
         + 3.0 * l.c3 * vec2(-sin(l.b + 3.0 * phi), cos(l.b + 3.0 * phi));
}

// The koi's heading on the pond `ahead` seconds from now, a unit vector.
vec2 koiHeading(KoiLoop l, float ahead) {
    return normalize(l.way * (koiSpin(l, ahead) * koiAlong(l, koiProgress(l, ahead).x)));
}

// The angle (radians, counterclockwise) from heading `from` to heading `to`.
float koiTurned(vec2 from, vec2 to) {
    return atan(from.x * to.y - from.y * to.x, dot(from, to));
}

// The rank of candidate home `cell` (see KOI_SPACING), in [0, 1): its level's share of the
// lattice, shuffled within it.
float koiRank(ivec2 cell, uint id) {
    bool quarter = ((cell.x | cell.y) & 3) == 0;
    bool even = ((cell.x | cell.y) & 1) == 0;
    vec2 level = quarter ? vec2(0.0, 1.0 / 16.0)
               : even ? vec2(1.0 / 16.0, 3.0 / 16.0) : vec2(4.0 / 16.0, 12.0 / 16.0);
    return level.x + level.y * random(id + 1u);
}

uint koiId(ivec2 cell) {
    return mixBits(uint(cell.x) * 1597334677u ^ uint(cell.y) * 3812015801u ^ 0x2c1b3c6du);
}

// How far a koi of length `size` on a loop `roam` round (both pond px), its harmonics `bulge`
// together, reaches from its home, with KOI_FIT to spare.
float koiExtent(float roam, float bulge, float size) {
    return roam * (1.0 + bulge) + (KOI_DRIFT + KOI_FIT) * pondUnit() + 0.53 * size;
}

// The rank under which candidates swim on this tab, from its size alone: KOI_DENSITY, raised
// so that about KOI_MIN_COUNT koi are expected to fit. The expected count is the lattice's
// share of the pond the tab shows, shrunk by a typical koi's extent at four loop sizes.
float koiThreshold() {
    float unit = pondUnit();
    vec2 size = vec2(tabSize().x, pondPoint(tabSize()).y - pondPoint(vec2(0.0)).y) / unit;
    float fit = 0.0;
    for (int n = 0; n < 4; ++n) {
        float roam = unit * mix(KOI_ROAM.x, KOI_ROAM.y, (float(n) + 0.5) / 4.0);
        float extent = koiExtent(roam, 0.045, unit * 0.5 * (KOI_LENGTH.x + KOI_LENGTH.y)) / unit;
        vec2 room = max(size - 2.0 * extent, 0.0);
        fit += 0.25 * room.x * room.y / (KOI_SPACING * KOI_SPACING);
    }
    return max(KOI_DENSITY, KOI_MIN_COUNT / max(fit, 1e-3));
}

// Whether candidate home `cell` (see KOI_SPACING), hash `id`, has room on this tab: its loop
// and fish fit inside it, the extent's four axis points inside the tab. Gives its home and loop
// size (pond px) too.
bool koiFits(ivec2 cell, uint id, out vec2 home, out float roam) {
    float unit = pondUnit();
    home = (vec2(cell) + 0.5 + 0.5 * (vec2(random(id + 6u), random(id + 7u)) - 0.5))
         * KOI_SPACING * unit;
    uint s = mixBits(id ^ 7u);
    roam = unit * mix(KOI_ROAM.x, KOI_ROAM.y, random(s + 5u));
    float extent = koiExtent(roam, 0.06 * random(s + 6u) + 0.03 * random(s + 7u),
                             unit * mix(KOI_LENGTH.x, KOI_LENGTH.y, random(s + 1u)));
    vec2 a = tabPixelOf(home - vec2(extent, 0.0));
    vec2 b = tabPixelOf(home + vec2(extent, 0.0));
    vec2 c = tabPixelOf(home - vec2(0.0, extent));
    vec2 d = tabPixelOf(home + vec2(0.0, extent));
    vec2 tab = tabSize();
    return min(a.x, c.x) >= 0.0 && max(b.x, d.x) <= tab.x && c.y >= 0.0 && d.y <= tab.y;
}

// Whether candidate `cell` swims on this tab by rank (`threshold`) and room alone, its home and
// loop size in `home` and `roam`.
bool koiRoomy(ivec2 cell, float threshold, out vec2 home, out float roam) {
    uint id = koiId(cell);
    return koiRank(cell, id) < threshold && koiFits(cell, id, home, roam);
}

// Whether a neighbour at home `other` (loop `otherRoam`) swims too near home `home` (loop
// `roam`): nearer than KOI_SEPARATION of the loops' sum.
bool koiTooNear(vec2 home, float roam, vec2 other, float otherRoam) {
    return distance(home, other) < KOI_SEPARATION * (roam + otherRoam);
}

// koiCrowded() for a point with one odd index, whose even neighbours lie along the odd index
// (GLSL allows no recursion).
bool koiCrowded1(ivec2 cell, float threshold, vec2 home, float roam) {
    ivec2 step = cell & 1;
    vec2 other;
    float otherRoam;
    return (koiRoomy(cell + step, threshold, other, otherRoam) && koiTooNear(home, roam, other, otherRoam))
        || (koiRoomy(cell - step, threshold, other, otherRoam) && koiTooNear(home, roam, other, otherRoam));
}

// Whether candidate `cell` (home `home`, loop `roam`), which has the rank and the room to swim,
// gives way to a neighbour on the lattice. On a roomy tab the ranks' levels keep swimming homes
// apart already; on a small one, where nearly every candidate that fits swims, this keeps them
// from swimming over one another. The lattice points give way in a fixed order, so the answer
// never chains far: points with both indices even never give way; points with one odd index
// give way to an even neighbour that swims too near; points with both odd give way to an
// odd-even neighbour that swims (having not given way itself) too near. At most 12 room checks.
bool koiCrowded(ivec2 cell, float threshold, vec2 home, float roam) {
    ivec2 odd = cell & 1;
    if (odd.x + odd.y == 0) {
        return false;
    }
    vec2 other;
    float otherRoam;
    if (odd.x + odd.y == 1) {
        return koiCrowded1(cell, threshold, home, roam);
    }
    for (int n = 0; n < 4; ++n) {
        ivec2 next = cell + (n == 0 ? ivec2(1, 0) : n == 1 ? ivec2(-1, 0) : n == 2 ? ivec2(0, 1) : ivec2(0, -1));
        if (koiRoomy(next, threshold, other, otherRoam) && koiTooNear(home, roam, other, otherRoam)
            && !koiCrowded1(next, threshold, other, otherRoam)) {
            return true;
        }
    }
    return false;
}

// The depth of koi `id` `ahead` seconds from now (see KOI_DEPTH_MIN): two slow waves, pushed
// toward the ends so the koi lingers near the top and the bottom. Cheap, so the rings can
// tell a surfacing koi before working the whole fish out (see koiRingSlot()).
float koiDepth(uint id, float ahead) {
    uint s = mixBits(id ^ 7u);
    float sway = 0.65 * sin(cycleAhead(0.022 * (0.8 + 0.4 * random(s + 22u)), ahead) + TAU * random(s + 23u))
               + 0.35 * sin(cycleAhead(0.0137 * (0.8 + 0.4 * random(s + 24u)), ahead) + TAU * random(s + 25u));
    return mix(KOI_DEPTH_MIN, KOI_DEPTH_MAX, smoothstep(0.0, 1.0, clamp(0.5 + 0.62 * sway, 0.0, 1.0)));
}

// The koi of candidate home `cell` (see KOI_SPACING), hash `id`, with home `home` and loop
// `roam` (from koiFits()), this frame, there for good: its size, pace, loop, depth and
// variety are the candidate's. The loop bends a circle by two harmonics small enough
// (2 c2 + 3 c3 < 1) that it never cusps: the koi slows into its tightest turns but never stops
// or flips. Every phase comes from cycleAhead(), so all runs on seamlessly when the clock
// wraps; `ahead` seconds from now (negative: in the past), so a ring can be left where the
// koi's mouth was (see koiRingSlot()).
Koi koiAt(uint id, vec2 home, float roam, float ahead) {
    float unit = pondUnit();
    uint s = mixBits(id ^ 7u);
    float size = unit * mix(KOI_LENGTH.x, KOI_LENGTH.y, random(s + 1u));
    KoiLoop l;
    l.roam = roam;
    l.c2 = 0.06 * random(s + 6u);
    l.c3 = 0.03 * random(s + 7u);
    Koi k;
    k.shown = 1.0;
    float pace = size * mix(KOI_PACE.x, KOI_PACE.y, random(s + 2u));
    l.w = pace / l.roam;
    l.burst = 1.0 / mix(KOI_BURST_EVERY.x, KOI_BURST_EVERY.y, random(s + 20u));
    l.offset = random(s + 21u);
    l.a = TAU * random(s + 8u);
    l.b = TAU * random(s + 9u);
    l.way = random(s + 10u) < 0.5 ? -1.0 : 1.0;
    l.start = TAU * random(s + 11u);
    l.spin = KOI_TURN * (0.7 + 0.6 * random(s + 12u));
    l.tilt = TAU * random(s + 13u);

    vec4 now = koiProgress(l, ahead);
    float phi = now.x;
    vec2 p1 = vec2(cos(phi), sin(phi));
    vec2 p2 = vec2(cos(l.a - 2.0 * phi), sin(l.a - 2.0 * phi));
    vec2 p3 = vec2(cos(l.b + 3.0 * phi), sin(l.b + 3.0 * phi));
    vec2 loop = p1 + l.c2 * p2 + l.c3 * p3;
    vec2 along = koiAlong(l, phi);
    vec2 bend = -p1 - 4.0 * l.c2 * p2 - 9.0 * l.c3 * p3;
    mat2 spin = koiSpin(l, ahead);
    vec2 drift = vec2(sin(cycleAhead(0.019 * (0.8 + 0.4 * random(s + 14u)), ahead) + TAU * random(s + 15u)),
                      sin(cycleAhead(0.024 * (0.8 + 0.4 * random(s + 16u)), ahead) + TAU * random(s + 17u)));
    k.position = home + l.roam * (spin * loop) + KOI_DRIFT * unit * drift;
    k.ahead = normalize(l.way * (spin * along));
    float stride = length(along);
    k.speed = l.roam * stride * l.w * now.w;
    // Drawn toward the pokes (see POKE_PULL), heading along the drifted path.
    vec4 poked = pokeDrift(k.position, k.speed * k.ahead, ahead);
    k.position += poked.xy;
    k.ahead = normalize(k.speed * k.ahead
                        + poked.zw * min(1.0, POKE_TURN * k.speed / max(length(poked.zw), 1e-4)));
    k.turn = clamp(l.way * (along.x * bend.y - along.y * bend.x) / (stride * stride * stride) * size / l.roam,
                   -1.5, 1.5);

    // It looks a little larger near the surface, nearer the camera.
    k.depth = koiDepth(id, ahead);
    k.surface = smoothstep(0.07, 0.025, k.depth);
    k.scale = size / 2.5 * (1.0 + KOI_DEPTH_SCALE * (0.5 - k.depth));
    k.pattern = TAU * random(s + 3u);

    // The tail beats in bursts and trails in glides. Its phase follows the distance swum: the
    // loop's arc length to first order in c2 and c3 (its length per radian is about sqrt(K0)
    // plus waves in 2, 3 and 5 phi), times the whole number of beats per loop, so it runs on
    // seamlessly as the loop and the clock wrap.
    k.swim = mix(KOI_GLIDE_FLUTTER, 1.0, koiBurst(now.z).z);
    float k0 = 1.0 + 4.0 * l.c2 * l.c2 + 9.0 * l.c3 * l.c3;
    float waves = -2.0 * l.c2 * sin(3.0 * phi - l.a) / 3.0 + 1.5 * l.c3 * sin(2.0 * phi + l.b)
                - 1.2 * l.c2 * l.c3 * sin(5.0 * phi - l.a + l.b);
    float beats = max(1.0, floor(TAU * l.roam * sqrt(k0) / (KOI_BEAT_LENGTH * size) + 0.5));
    k.beat = beats * (now.y + l.way * waves / k0) + TAU * random(s + 18u);

    // The fins follow the past: how much the koi has been slowing (its surge then against
    // now, over two seconds), and the heading it has turned through over the last 0.5 and 1.5
    // seconds, which drag the fins' roots and trailing edges.
    float before = 0.5 * (koiProgress(l, ahead - 1.0).w + koiProgress(l, ahead - 2.0).w);
    float slowing = smoothstep(0.0, 0.35, before - now.w);
    k.spread = slowing;
    vec2 root = KOI_FIN_DRAG * clamp(koiTurned(koiHeading(l, ahead - 0.5), k.ahead), -1.0, 1.0) * vec2(-1.0, 1.0);
    vec2 edge = KOI_FIN_DRAG * clamp(koiTurned(koiHeading(l, ahead - 1.5), k.ahead), -1.0, 1.0) * vec2(-1.0, 1.0);
    float open = KOI_FIN_TUCK + KOI_FIN_SPREAD * slowing;
    k.pectoral = clamp(vec4(open + root.x, open + edge.x, open + root.y, open + edge.y), 0.05, 1.2);
    k.dorsal = clamp(max(slowing, smoothstep(0.3, 1.0, abs(edge.y) / KOI_FIN_DRAG)), 0.0, 1.0);
    k.ripple = cycleAhead(0.35, ahead) + TAU * random(s + 19u);
    koiVariety(random(s + 4u), k.ground, k.patches);
    return k;
}

// Inigo Quilez's uneven capsule: the hull of a circle of radius `r1` at the origin and one of
// radius `r2` at (0, h), h > |r1 - r2|; the exact distance from `p`.
float unevenCapsule(vec2 p, float r1, float r2, float h) {
    p.x = abs(p.x);
    float b = (r1 - r2) / h;
    float a = sqrt(1.0 - b * b);
    float k = dot(p, vec2(-b, a));
    if (k < 0.0) {
        return length(p) - r1;
    }
    if (k > a * h) {
        return length(p - vec2(0.0, h)) - r2;
    }
    return dot(p, vec2(a, b)) - r1;
}

// A fin at point `p` (koi frame, scales): a membrane joined to the body at `root`, swept back
// `angle` radians off the flank toward +x at the root and `trail` at its trailing edge, `size`
// long, broad at the root and rounded at the edge, a slow ripple of phase `ripple` running
// down it. x its distance (scales), y how far out from the root (scales), z its direction
// from the root against the fin's own (radians, small), for the rays.
vec3 koiFin(vec2 p, vec2 root, float angle, float trail, float size, float ripple) {
    vec2 d = p - root;
    vec2 back = vec2(sin(angle), -cos(angle));
    vec2 f = vec2(dot(d, vec2(-back.y, back.x)), dot(d, back));
    float outward = clamp(f.y / size, 0.0, 1.0);
    // Bent toward the edge's angle, more the farther out, and rippling.
    f.x -= f.y * (trail - angle) * outward + KOI_FIN_RIPPLE * outward * sin(5.0 * outward - ripple);
    return vec3(unevenCapsule(f, 0.2 * size, 0.14 * size, 0.55 * size), f.y,
                atan(f.x, max(f.y, 1e-3)));
}

// Where a part of distance `d` (scales) covers, ramped over `edge` pond px.
float koiCover(float d, float scale, float edge) {
    return clamp(0.5 - d * scale / edge, 0.0, 1.0);
}

// Koi `k` at pond point `p`, seen from above, its outline ramped over about `edge` pond px (a
// screen pixel's reach for the fish's own antialiasing, more for its soft shadow): its cover,
// faded with `k.shown`, and with `coloured` its colour (sRGB) in `colour`. The body is a
// torpedo, a fifth as wide as the fish is long, with a gentle shoulder behind the head,
// tapering into a slim stalk before the tail; it carries the design's patterns, shaded darker
// toward the head, and the dorsal fin's pale line. It sways with the swimming wave and curves
// into its turns, and everything attached rides on it. Under it lie the fins, translucent and
// paler with a light rim and faint rays: two pectoral membranes behind the head and two small
// pelvic ones, draped as `k` gives, and a forked tail fan swinging after the stalk. The fins
// pass less light than the body, so they cast a lighter shadow too.
float koiLook(Koi k, vec2 p, float edge, bool coloured, out vec3 colour) {
    colour = vec3(0.0);
    vec2 d = p - k.position;
    float reach = 1.6 * k.scale + edge;
    if (dot(d, d) > reach * reach) {
        return 0.0;
    }
    COST(1);
    vec2 q = vec2(dot(d, vec2(k.ahead.y, -k.ahead.x)), dot(d, k.ahead)) / k.scale;
    float px = edge / k.scale;  // the ramp, in scales
    // The body's centre line: the wave, growing from mid-body (y 0.3) to the stalk, the head
    // yawing a little against the stalk, and the turn's curve (positive turns bow it left).
    const float STALK = -0.74;
    float amp = KOI_SWIM * k.swim;
    float curve = KOI_TURN_BEND * k.turn / 2.5;  // per scale
    float e = clamp((0.3 - q.y) / (0.3 - STALK), 0.0, 1.0);
    float wave = 4.0 * q.y + k.beat;
    float stalkWave = 4.0 * STALK + k.beat;
    float yaw = 0.15 * smoothstep(0.2, 0.9, q.y);
    float centre = amp * (e * e * sin(wave) - yaw * sin(stalkWave)) - 0.5 * curve * q.y * q.y;
    float slope = amp * (4.0 * e * e * cos(wave) - 2.0 * e / (0.3 - STALK) * sin(wave)) - curve * q.y;
    vec2 b = vec2(q.x - centre, q.y);
    float stretch = sqrt(1.0 + slope * slope);
    float body = min(min(unevenCapsule(b - vec2(0.0, 0.38), 0.24, 0.16, 0.42),
                         unevenCapsule(b - vec2(0.0, -0.15), 0.19, 0.24, 0.53)),
                     unevenCapsule(b - vec2(0.0, -0.72), 0.065, 0.19, 0.57)) / stretch;
    float bodyCover = koiCover(body, k.scale, edge);

    // Fins, on the swaying body's sides, the nearest one's ray coordinates kept: its distance
    // out from its root and its direction there. Right first (x), then left.
    vec3 fin = vec3(1e9, 0.0, 0.0);
    for (int side = 0; side < 2; ++side) {
        vec2 m = vec2(side == 0 ? b.x : -b.x, b.y);
        vec2 angle = side == 0 ? k.pectoral.xy : k.pectoral.zw;
        float ripple = k.ripple + (side == 0 ? 0.0 : 1.3);
        vec3 pectoral = koiFin(m, vec2(0.13, 0.44), angle.x, angle.y, 0.6, ripple);
        vec3 pelvic = koiFin(m, vec2(0.08, -0.28), 0.15 + 0.3 * k.spread, 0.2 + 0.35 * k.spread,
                             0.3, ripple + 0.8);
        fin = pectoral.x < fin.x ? pectoral : fin;
        fin = pelvic.x < fin.x ? pelvic : fin;
    }
    // The tail: a fan from the stalk's end, forked into two longer lobes. It points along the
    // body's line there, swings after the stalk, the farther out the later, so it cups like a
    // flexible paddle, and flicks to the outside of a turn.
    const float SPREAD = 0.55;
    const float LOBE = 0.76;
    float stalkCentre = amp * sin(stalkWave) - 0.5 * curve * STALK * STALK;
    float stalkSlope = amp * 4.0 * cos(stalkWave) - curve * STALK;
    vec2 v = q - vec2(stalkCentre, STALK);
    float r = length(v);
    float swing = atan(stalkSlope) - KOI_TURN_TAIL * k.turn
                + KOI_TAIL_SWING * k.swim * sin(stalkWave - KOI_TAIL_LAG * (0.4 + 0.6 * r / LOBE));
    v = vec2(cos(swing) * v.x - sin(swing) * v.y, sin(swing) * v.x + cos(swing) * v.y);
    float theta = atan(v.x, -v.y);
    float lobe = LOBE * (0.72 + 0.28 * smoothstep(0.0, SPREAD, abs(theta)));
    float tail = max((abs(theta) - SPREAD) * max(r, 0.05), r - lobe);
    fin = tail < fin.x ? vec3(tail, r, theta) : fin;
    float finCover = koiCover(fin.x, k.scale, edge);
    // A pale rim along the fins' edge, a twentieth of a scale wide, at least a pixel and a half;
    // it passes a little less light than the rest of the fin.
    float rim = 1.0 - smoothstep(0.0, max(0.05, 1.5 * px), -fin.x);
    float finAlpha = KOI_FIN_ALPHA * mix(0.85, 1.25, rim) * finCover;
    float under = finAlpha * (1.0 - bodyCover);
    float cover = (bodyCover + under) * k.shown;
    if (!coloured || cover <= 0.0) {
        return cover;
    }
    float patches = smoothstep(0.2, 0.5, sin(6.0 * b.x + k.pattern) * cos(4.0 * b.y - k.pattern));
    float head = smoothstep(1.5, -1.0, b.y);
    vec3 skin = mix(k.ground, k.patches, patches) * smoothstep(0.0, 0.8, head + 0.2);
    // The dorsal fin: a pale line along the front and middle of the back, wider raised.
    float dorsal = length(vec2(b.x, max(abs(b.y - 0.05) - 0.4, 0.0))) - mix(0.012, 0.04, k.dorsal);
    skin = mix(skin, mix(k.ground, vec3(0.97), 0.7),
               KOI_DORSAL * mix(0.35, 1.0, k.dorsal) * koiCover(dorsal, k.scale, edge));
    // Faint rays fan out from each fin's root, about 18 to a turn; they fade out near the root
    // and wherever they would lie closer than about 3 px.
    float rays = smoothstep(0.7, 1.0, cos(18.0 * fin.z))
               * smoothstep(0.05, 0.2, fin.y) * smoothstep(2.0, 4.0, 0.35 * fin.y / px);
    vec3 finColour = mix(mix(k.ground, vec3(0.95), 0.4), vec3(0.97), 0.7 * rim) * (1.0 - 0.2 * rays);
    colour = (skin * bodyCover + finColour * under) / max(bodyCover + under, 1e-4);
    return cover;
}

// The tip of koi `k`'s snout on the pond (pond px), in its pose now: the head yaws against
// the swimming wave and bows into the turn as koiLook() draws it.
vec2 koiMouth(Koi k) {
    const float TIP = 0.96;     // the head's front, scales ahead of the koi's position
    const float STALK = -0.74;  // as in koiLook()
    float yaw = 0.15 * smoothstep(0.2, 0.9, TIP);
    float side = -KOI_SWIM * k.swim * yaw * sin(4.0 * STALK + k.beat)
               - 0.5 * KOI_TURN_BEND * k.turn / 2.5 * TIP * TIP;
    return k.position + k.scale * (side * vec2(k.ahead.y, -k.ahead.x) + TIP * k.ahead);
}

// The lattice cells (see KOI_SPACING) whose candidates may swim on this tab, from `first` to
// `last`, rows upward and each left to right, at most 64 a side.
void koiScan(out ivec2 first, out ivec2 last) {
    float spacing = KOI_SPACING * pondUnit();
    vec2 low = vec2(pondPoint(vec2(0.0, tabSize().y)).x, pondPoint(vec2(0.0)).y);
    first = ivec2(floor(low / spacing)) - 1;
    last = min(ivec2(floor(pondPoint(tabSize()) / spacing)) + 1, first + 63);
}

// The lattice points that cannot swim under `threshold` (see koiRank()), as a mask on both
// indices: under 1/16 only every fourth point swims, under 4/16 every other one.
int koiSkip(float threshold) {
    return threshold <= 1.0 / 16.0 ? 3 : threshold <= 4.0 / 16.0 ? 1 : 0;
}

// Whether candidate `cell` swims on this tab under `threshold` (`skip` from koiSkip()), with
// its hash, home and loop size (see koiFits()); the cheap tests first.
bool koiSwims(ivec2 cell, float threshold, int skip, out uint id, out vec2 home, out float roam) {
    id = 0u;
    home = vec2(0.0);
    roam = 0.0;
    if (((cell.x | cell.y) & skip) != 0) {
        return false;
    }
    id = koiId(cell);
    return koiRank(cell, id) < threshold && koiFits(cell, id, home, roam)
        && !koiCrowded(cell, threshold, home, roam);
}

// Ring `i` (see KOI_RING_SLOTS): ring i % 2 of the (i / 2)-th koi, in a fixed scan of the
// tab's candidate homes, that lies near the surface now or did a ring's life ago. xy its
// centre (pond px): the koi's mouth when the ring set off, worked out from the clock at that
// moment, so the ring stays where it was made as the koi swims on; z its age (seconds); w how
// near the surface the koi was then (0: no ring). A koi that only touched the surface between
// the two moments is missed; more than KOI_RING_SLOTS / 2 surfacing koi lose the rest.
vec4 koiRingSlot(int i) {
    if (!KOI_ON || !KOI_SURFACE_RINGS || !LAYERS_ON) {
        return vec4(0.0);
    }
    ivec2 first;
    ivec2 last;
    koiScan(first, last);
    float threshold = koiThreshold();
    int skip = koiSkip(threshold);
    int found = 0;
    for (int y = first.y; y <= last.y; ++y) {
        for (int x = first.x; x <= last.x; ++x) {
            ivec2 cell = ivec2(x, y);
            uint id;
            vec2 home;
            float roam;
            if (!koiSwims(cell, threshold, skip, id, home, roam)
                || min(koiDepth(id, 0.0), koiDepth(id, -KOI_RING_LIFE)) >= 0.07) {
                continue;
            }
            if (found++ < i / 2) {
                continue;
            }
            float pattern = TAU * random(mixBits(id ^ 7u) + 3u);  // the koi's k.pattern
            float age = KOI_RING_LIFE * fract(cycle(1.0 / KOI_RING_LIFE) / TAU + 0.5 * float(i % 2)
                                              + pattern / TAU);
            Koi k = koiAt(id, home, roam, -age);
            return vec4(koiMouth(k), age, k.surface);
        }
    }
    return vec4(0.0);
}

// Ring `ring` (from koiRingSlot() or clickRing()) now (see KOI_RING_BIRTH): its radius and
// its crest's half width (pond px), and its strength, 0 to 1: KOI_RING_BIRTH_LIGHT at birth,
// at its peak KOI_RING_PEAK seconds on, then fading out.
float koiRingNow(vec4 ring, out float radius, out float halfWidth) {
    float a = clamp(ring.z / KOI_RING_LIFE, 0.0, 1.0);
    radius = (KOI_RING_BIRTH + (KOI_RING_REACH - KOI_RING_BIRTH) * (1.0 - (1.0 - a) * (1.0 - a)))
           * pondUnit();
    halfWidth = mix(KOI_RING_WIDTH.x, KOI_RING_WIDTH.y, a) * pondUnit();
    return ring.w * mix(KOI_RING_BIRTH_LIGHT, 1.0, smoothstep(0.0, KOI_RING_PEAK, ring.z)) * pow(1.0 - a, 1.5);
}

// Click ring `i` (see CLICK_SLOTS) as koiRingSlot() gives a koi's: at the press, its age, and
// CLICK_RING_LIGHT; 0 once a ring's life is over, or for no press.
vec4 clickRing(int i) {
    vec4 click = texelFetch(BufferA, ivec2(i, 30), 0);
    float age = sinceTab(click.z, 0.0);
    return POKE_ON && click.w > 0.0 && age >= 0.0 && age < KOI_RING_LIFE ? vec4(click.xy, age, CLICK_RING_LIGHT)
                                                                          : vec4(0.0);
}

// Ring `i` of this frame: the koi's (KOI_RING_SLOTS, from buffer A's row 31) then the clicks'.
vec4 ringAt(int i) {
    return i < KOI_RING_SLOTS ? texelFetch(BufferA, ivec2(i, 31), 0) : clickRing(i - KOI_RING_SLOTS);
}

// ---- Water ----

// The CAUSTIC light the surface focuses onto the floor, and the shadow it casts (see The
// stack).
//
// The light follows a Blender caustics scene of the "Simple Toon Shaded Water" lineage:
// Voronoi F1 minus Voronoi Smooth F1 (Smoothness 0.75), on coordinates wobbled along y only
// by two fBM noise octaves. At Detail under 1, Blender's fBM is one signed noise times its
// Detail, so the wobble is gentle: 0.4 cell at half a wave per cell, 0.1 cell at 2.5 waves
// per cell. The network bends and its edges ripple, but it never folds over itself. The
// noise boils along a time axis of its own (see valueNoise3()) and each seed wanders in place
// on a small loop (see causticSeed()), so the cells change shape without drifting anywhere.
//
// One value, the ripples, makes the light through a ramp: an over-bright core along every
// line. On a border between two cells the ripples peak near 0.094; where three meet, near
// 0.11.

const bool CAUSTIC_ON = true;
const float CAUSTIC_CELL = 5.0;              // a pattern cell, in text cell heights. The
                                             // thresholds below are in cell units, so lines
                                             // widen with the cell: the scene frames its
                                             // cells near 50 to 90 px, its line widths with
                                             // them; at 8 rows (about 140 px) they read thick
const vec2 CAUSTIC_OFFSET = vec2(8.0, 8.0);  // where the pattern starts, picks its seeds
const float CAUSTIC_SMOOTHNESS = 0.75;       // Blender's Smooth F1 input, which it halves
const float CAUSTIC_WOBBLE = 0.4;            // the coarse octave's push along y, in cells:
                                             // the scene's Detail 0.02 times its Voronoi
                                             // Scale 20
const float CAUSTIC_WOBBLE_FREQ = 0.5;       // its frequency, per cell (Musgrave Scale 10 on
                                             // Voronoi Scale 20)
// Harmonics on the walls: CAUSTIC_HARMONICS octaves of noise pushing the network along both
// axes, the first CAUSTIC_HARMONIC_PUSH (cells) at CAUSTIC_HARMONIC_FREQ a cell, each next at
// twice the frequency and CAUSTIC_HARMONIC_GAIN of the push. They ripple the walls' course
// without stretching the cells, so the network reads less as Voronoi. A push times its
// frequency well under 1/(2 pi) keeps the walls from folding over.
const int CAUSTIC_HARMONICS = 2;
const float CAUSTIC_HARMONIC_FREQ = 1.0;
const float CAUSTIC_HARMONIC_PUSH = 0.1;
const float CAUSTIC_HARMONIC_GAIN = 4.0;
const float CAUSTIC_HARMONIC_BOIL = 0.3;     // their boil's pace, a share of CAUSTIC_BOIL: they
                                             // bend the walls far, so they move them slowly
// Where the caustics and the koi show: a coarse noise CAUSTIC_MAP_FREQ a pattern cell, boiling
// CAUSTIC_MAP_BOIL noise units a second, ramped from CAUSTIC_MAP_LOW (CAUSTIC_MAP_FLOOR of
// them) to CAUSTIC_MAP_HIGH (whole), scales the light, its details and its shadow, and the
// koi and theirs, so they fade over stretches of the pond and come back elsewhere.
const bool CAUSTIC_MAP_ON = true;
const float CAUSTIC_MAP_FREQ = 0.25;
const float CAUSTIC_MAP_BOIL = 0.02;
const float CAUSTIC_MAP_LOW = -0.3;
const float CAUSTIC_MAP_HIGH = 0.05;
const float CAUSTIC_MAP_FLOOR = 0.3;
const float CAUSTIC_RIPPLE = 0.1;            // the fine octave's push, in cells (0.005 x 20)
const float CAUSTIC_RIPPLE_FREQ = 2.5;       // its frequency, per cell (Scale 50 on 20)
const float CAUSTIC_NOISE_SPREAD = 0.71;     // scales 2v - 1 value noise to Perlin's spread,
                                             // which Blender's push sizes assume (standard
                                             // deviation 0.26 against 0.37)
const float CAUSTIC_BOIL = 0.25;             // noise units a second along the coarse octave's
                                             // time axis: it renews in about 4 s (the scene's
                                             // 0.48, calmed for a background)
const float CAUSTIC_BOIL_FINE = 1.25;        // the fine octave boils that much faster, as the
                                             // scene's 0.6 against 0.48
const float CAUSTIC_BOIL_LOOP = 64.0;        // the time axis's period, in noise units
const float CAUSTIC_RANDOMNESS = 0.4;        // Blender's Voronoi Randomness: a seed lies in
                                             // the middle that share of its cell, so two
                                             // seeds keep 1 - CAUSTIC_RANDOMNESS - 2 x
                                             // CAUSTIC_WANDER apart; nearer, the ripples
                                             // light their two cells whole
const float CAUSTIC_WANDER = 0.08;            // how far a seed strays from its place, in cells
                                             // (see causticRipples() for the bound)
const float CAUSTIC_WANDER_RATE = 0.04;      // its loops a second, give or take a quarter:
                                             // about 25 s each
const float CAUSTIC_CORE_LOW = 0.0738;       // the core's ramp, from its outer edge
const float CAUSTIC_CORE_HIGH = 0.1328;      // to full
const float CAUSTIC_CORE_GAIN = 3.0;         // over-bright: a third of the ramp reads white,
                                             // so edges stay thin and junctions flare
// The details below follow two pictures of toon water (see causticLight()); lengths are in
// text cell heights, and a pixel is a screen pixel's reach on the pond (see pondPixel()). The walls of the tutorial's final frame: a band of even width with a
// crisp edge, flaring into pools where cells meet. Off, the core ramp above draws thin lines
// with a soft glow instead.
const bool CAUSTIC_WIDE_WALLS = true;
const float CAUSTIC_WALL = 0.2;              // the walls' width: the core ramp's line, which
                                             // reads about 0.21 wide, made crisp
const float CAUSTIC_WALL_EDGE = 0.06;        // their edge's ramp, at least a screen pixel
// Foam at the junctions, as in the illustration: a few bubbles of mixed sizes, each in a rim
// of light fused into the walls. A bubble is a hole in the light: the water shows through.
// Bubbles bulge the wall where they sit, about twice its width at most.
const bool CAUSTIC_FOAM_ON = true;
const float CAUSTIC_FOAM_SHARE = 0.65;       // of junctions with foam
const float CAUSTIC_FOAM_HEART_SHARE = 0.5;  // of those with a bubble at the heart
const vec2 CAUSTIC_FOAM_HEART = vec2(0.13, 0.22);  // its radius range, across
const vec2 CAUSTIC_FOAM_BEAD = vec2(0.09, 0.15);   // that of the first bubble strung along a
                                                   // wall, across; a second is smaller
const float CAUSTIC_FOAM_OVAL = 0.5;         // bubbles are up to that much longer than wide
const float CAUSTIC_FOAM_RIM = 0.05;         // the light left round each bubble
const float CAUSTIC_FOAM_FILLET = 0.12;      // the smooth minimum's radius joining the rims
                                             // to the walls
// Thin arcs of light inset along the inside of the cells' sides, broken into pieces.
const bool CAUSTIC_ARCS_ON = true;
const float CAUSTIC_ARC_SHARE = 0.5;         // of cell sides with an arc
const float CAUSTIC_ARC_INSET = 0.4;         // from the wall's centre line
const float CAUSTIC_ARC_WIDTH = 0.06;        // their width, before a pixel's ramp each side
const float CAUSTIC_ARC_LIGHT = 0.8;         // their brightness against a wall's
// Small dots of light in the cells, near a corner.
const bool CAUSTIC_DOTS_ON = true;
const float CAUSTIC_DOT_SHARE = 0.05;        // of cell corners with a dot
const float CAUSTIC_DOT_RADIUS = 0.1;
const float CAUSTIC_DOT_DISTANCE = 1.4;      // from the junction into the cell, give or take
                                             // a third of a text cell
const float CAUSTIC_DOT_CLEAR = 0.25;        // the least water between a dot and its cell's
                                             // walls, or the dot is left out
// The farthest from its junction any foam or dot is drawn: the heart's bubble and two beads
// at their largest (1.25), and the fillet's reach past them, or a dot at its farthest (1.67).
const float CAUSTIC_JUNCTION_REACH = 1.75;
// Refraction: the network is the water's surface as its light shows it, a bowl in each cell
// rising to a rounded ridge under each wall (see causticRefraction()). Seen through it, the
// floor is read off along the surface's slope, so the stones swell, squeeze and slide as the
// walls bend and the cells change shape. REFRACTION is the largest offset in text cell
// heights; positive reads toward the cell's middle, which magnifies the middles and squeezes
// the floor under the walls, where the bright lines hide it; negative reads toward the walls
// and magnifies the floor along them. That is for the full water depth, the floor and the
// shadows lying on it; a koi at depth d shifts d of it. The text's calm and the caustics' map
// scale it as they scale the light, so the floor lies still under the text. The floor folds
// over, mirrored, past about 1.4 (a few spots, inside cells) and past about -0.6 (along the
// walls, which REFRACTION_SOFT widens: softer walls bend gentler but the cells' middles
// steeper at the same offset).
//
// The network barely moves, so its bend alone reads as a still distortion of a floor nobody
// knows undistorted. Waves riding on the surface add a bend that keeps moving (see
// surfaceWaves()): the stones wobble as a pool floor does, which is what tells refraction from
// a painted warp. REFRACTION_WAVES is their largest offset, in text cell heights, calmed and
// mapped as the rest; their bumps are about REFRACTION_WAVE_SIZE text cell heights across and
// travel REFRACTION_WAVE_SPEED of them a second, so a bump passes in about 3 s. Their
// stretch is about 5 REFRACTION_WAVES / REFRACTION_WAVE_SIZE at its steepest (0.42 here),
// added to the network's: the floor then folds on 0.03 % of the pond against 0.02 % without
// them, nearly all in the network's own spots; a smaller size for the same offset folds more.
// The koi take their depth's share like the rest: at most 0.3 text cell, which bends a body
// without breaking it.
const bool REFRACTION_ON = true;
const float REFRACTION = 1.25;
const float REFRACTION_SOFT = 1.0;          // how far the ridges round the walls, in text
                                             // cell heights
const float REFRACTION_WAVES = 0.5;
const float REFRACTION_WAVE_SIZE = 6.0;
const float REFRACTION_WAVE_SPEED = 2.0;

// The value of lattice corner `i` on layer `z` of the noise's time axis, in [0, 1).
float corner3(uvec2 i, uint z) {
    return random(i.x * 1597334677u ^ i.y * 3812015801u ^ z * 2654435761u);
}

// One layer of valueNoise3(): its four corners around cell `i`, blended by `u`.
float noiseLayer(uvec2 i, vec2 u, uint z) {
    float bottom = mix(corner3(i, z), corner3(i + uvec2(1u, 0u), z), u.x);
    float top = mix(corner3(i + uvec2(0u, 1u), z), corner3(i + uvec2(1u, 1u), z), u.x);
    return mix(bottom, top, u.y);
}

// Smooth value noise in [0, 1] over (`p`, `z`), repeating every `period` units along z, so a
// noise moved along z by cycle() wraps with the clock; `p` must stay positive. It costs two
// valueNoise() lookups: eight corners.
float valueNoise3(vec2 p, float z, uint period) {
    COST(2);
    float below = floor(z);
    uint z0 = uint(below) % period;
    vec3 f = vec3(fract(p), z - below);
    vec3 u = f * f * (3.0 - 2.0 * f);
    uvec2 i = uvec2(floor(p));
    return mix(noiseLayer(i, u.xy, z0), noiseLayer(i, u.xy, (z0 + 1u) % period), u.z);
}

// Signed noise at (`p`, `z`) with Perlin's spread, so push sizes taken from Blender's fBM
// (at Detail under 1, one Perlin octave times Detail) carry over; z is the boil's looping
// time axis (see boilTime()).
float boilNoise(vec2 p, float z) {
    float v = valueNoise3(p, z, uint(CAUSTIC_BOIL_LOOP));
    return CAUSTIC_NOISE_SPREAD * (2.0 * v - 1.0);
}

// The place along the boil's time axis of noise boiling `perSecond` units a second, looping
// with the clock.
float boilTime(float perSecond) {
    return CAUSTIC_BOIL_LOOP * cycle(perSecond / CAUSTIC_BOIL_LOOP) / TAU;
}

// The seed of pattern cell `cell` (not negative): anywhere in the middle CAUSTIC_RANDOMNESS
// of the cell, as Blender's Voronoi with that randomness, then wandering on an ellipse of CAUSTIC_WANDER by half that, at a tilt,
// phase and pace of its own. It comes back where it started each loop, so the cells change
// shape in place and the network never drifts. `id` is the cell's hash, which the details
// drawn on the network take their chances from (see causticLight()).
vec2 causticSeed(vec2 cell, out uint id) {
    COST(1);
    uvec2 u = uvec2(cell);
    uint h = mixBits(u.x * 1597334677u ^ u.y * 3812015801u);
    uint g = mixBits(h + 1u);
    vec4 r = (vec4(uvec4(g, g >> 8, g >> 16, g >> 24) & 0xffu) + 0.5) / 256.0;
    vec2 along = normalize(2.0 * r.xy - 1.0);  // never zero: r is never exactly 0.5
    float turn = cycle(CAUSTIC_WANDER_RATE * (0.75 + 0.5 * r.z)) + TAU * r.w;
    vec2 wander = along * sin(turn) + 0.5 * vec2(-along.y, along.x) * cos(turn);
    id = h;
    vec2 place = 0.5 + CAUSTIC_RANDOMNESS * (vec2(uvec2(h, h >> 16) & 0xffffu) / 65536.0 - 0.5);
    return cell + place + CAUSTIC_WANDER * wander;
}

// The pattern's coordinates at pond point `pond` (see pondPoint()): in pattern cells, from
// the tab's bottom-left, so the pattern runs on unbroken from one pane into the next.
vec2 causticSpace(vec2 pond) {
    return pond / (CAUSTIC_CELL * pondUnit()) + CAUSTIC_OFFSET;
}

// ---- Buffer B's caustic seeds ----

// Buffer B's rows 0 to 63 hold this frame's caustic seeds, worked out once for the whole pane
// instead of sixteen times at every pixel, twice over: texel (x, y) the seed of pattern cell
// causticSeedsFrom() + (x, y), its cell's hash split in two 16-bit halves, and texel (0, 64)
// that first cell. The pane's pattern cells, with CAUSTIC_SEED_MARGIN round them for the
// wobble, the refraction and the shadows' offset, fit in 64 x 64 up to 6400 px at 20 px text
// cells; a seed outside is worked out where it is needed, alike.
const int CAUSTIC_SEED_SIDE = 64;
const float CAUSTIC_SEED_MARGIN = 4.0;

// The first pattern cell buffer B holds: the pane's lowest, less CAUSTIC_SEED_MARGIN.
vec2 causticSeedsFrom() {
    vec2 origin = paneOrigin();
    vec2 size = tililixPaneRect.zw * tabSize();
    vec2 a = causticSpace(pondPoint(origin));
    vec2 b = causticSpace(pondPoint(origin + vec2(size.x, 0.0)));
    vec2 c = causticSpace(pondPoint(origin + vec2(0.0, size.y)));
    vec2 d = causticSpace(pondPoint(origin + size));
    return floor(min(min(a, b), min(c, d))) - CAUSTIC_SEED_MARGIN;
}

// Buffer B's texel `slot` in rows 0 to 63 (see above).
vec4 causticSeedSlot(ivec2 slot) {
    uint id;
    vec2 seed = causticSeed(causticSeedsFrom() + vec2(slot), id);
    return vec4(seed, float(id & 0xffffu), float(id >> 16));
}

// causticSeed() for pattern cell `cell`, read from buffer B, whose first cell is `from`, when
// it holds the cell.
vec2 causticSeedAt(vec2 cell, vec2 from, out uint id) {
    ivec2 at = ivec2(cell - from);
    if (all(greaterThanEqual(at, ivec2(0))) && all(lessThan(at, ivec2(CAUSTIC_SEED_SIDE)))) {
        vec4 t = texelFetch(BufferB, at, 0);
        id = uint(t.z) | (uint(t.w) << 16);
        return t.xy;
    }
    return causticSeed(cell, id);
}

// The surface's fine waves at pattern point `p`, signed, with Perlin's spread; `shift` picks
// one of several independent fields boiling alike (17 is the one that ripples the caustics).
float fineWaves(vec2 p, float shift) {
    return boilNoise(CAUSTIC_RIPPLE_FREQ * p + shift, boilTime(CAUSTIC_BOIL_FINE * CAUSTIC_BOIL));
}

// The network around one point, from one Voronoi pass: the point after the wobble, its
// ripples, its six nearest seeds, which place the details drawn on the network (see
// causticLight()), and every seed the pass visited, which tells the network's real junctions
// from false ones (see causticJunction()). Lengths are in pattern cells.
struct CausticField {
    vec2 q;          // the point, wobbled
    float ripples;   // see causticField()
    float d[6];      // the distances to the six nearest seeds, nearest first
    vec2 s[6];       // those seeds
    uint id[6];      // their cells' hashes
    vec2 corner;     // the first of the 4 x 4 cells the pass visited (see causticFieldSeed())
    vec2 from;       // buffer B's first seed cell (see causticSeedAt())
};

// The network at pattern point `p`, whose fine waves are `fine` (fineWaves(p, 17.0), which
// the caller may reuse). Its ripples are Blender's F1 minus Smooth F1, 0 inside a cell and
// rising toward its borders, after the wobble.
// Pattern point `p` after the wobble and the harmonics, its fine waves `fine`.
vec2 causticWarp(vec2 p, float fine) {
    float coarse = boilNoise(CAUSTIC_WOBBLE_FREQ * p, boilTime(CAUSTIC_BOIL));
    vec2 q = vec2(p.x, p.y + CAUSTIC_WOBBLE * coarse + CAUSTIC_RIPPLE * fine);
    float frequency = CAUSTIC_HARMONIC_FREQ;
    float push = CAUSTIC_HARMONIC_PUSH;
    float t = boilTime(CAUSTIC_HARMONIC_BOIL * CAUSTIC_BOIL);
    for (int i = 0; i < CAUSTIC_HARMONICS; ++i) {
        vec2 at = frequency * p + 31.0 + 7.0 * float(i);
        q += push * vec2(boilNoise(at, t), boilNoise(at + 19.0, t));
        frequency *= 2.0;
        push *= CAUSTIC_HARMONIC_GAIN;
    }
    return q;
}

CausticField causticField(vec2 p, float fine) {
    const float K = 0.5 * CAUSTIC_SMOOTHNESS;
    vec2 q = causticWarp(p, fine);

    // One pass over the 4 x 4 cells nearest `q`: they reach at least 1.5 from it along each
    // axis, and a seed strays at most CAUSTIC_WANDER (0.2) outside its cell, so every seed
    // left out is farther than 1.3. A seed changes neither F1 nor Smooth F1 past F1 + K; that
    // passes 1.3 only where F1 > 0.93, about one pixel in 200, and there the seed left
    // out barely counts: on a numpy model the ripples differ from a 7 x 7 pass by at most
    // 0.002, on one pixel in 100 000. So this is Blender's 5 x 5 pass for 16 seeds, not 25.
    // The six nearest seeds are kept by insertion as the pass goes, so F1 is the first.
    vec2 corner = floor(q - 0.5) - 1.0;
    vec2 from = texelFetch(BufferB, ivec2(0, CAUSTIC_SEED_SIDE), 0).xy;
    CausticField f;
    f.q = q;
    f.corner = corner;
    f.from = from;
    f.d = float[6](1e9, 1e9, 1e9, 1e9, 1e9, 1e9);
    f.s = vec2[6](vec2(0.0), vec2(0.0), vec2(0.0), vec2(0.0), vec2(0.0), vec2(0.0));
    f.id = uint[6](0u, 0u, 0u, 0u, 0u, 0u);
    float smoothF1 = 0.0;
    for (int j = 0; j < 4; ++j) {
        for (int i = 0; i < 4; ++i) {
            uint id;
            vec2 s = causticSeedAt(corner + vec2(i, j), from, id);
            float d = distance(s, q);
            float h = i + j == 0 ? 1.0 : smoothstep(0.0, 1.0, 0.5 + 0.5 * (smoothF1 - d) / K);
            smoothF1 = mix(smoothF1, d, h) - K * h * (1.0 - h);
            for (int n = 0; n < 6; ++n) {
                if (d < f.d[n]) {
                    float dn = f.d[n];
                    vec2 sn = f.s[n];
                    uint idn = f.id[n];
                    f.d[n] = d;
                    f.s[n] = s;
                    f.id[n] = id;
                    d = dn;
                    s = sn;
                    id = idn;
                }
            }
        }
    }
    f.ripples = f.d[0] - smoothF1;
    return f;
}

// How much of the caustics show at pattern point `p`, in [0, 1] (see CAUSTIC_MAP_ON).
float causticPresence(vec2 p) {
    if (!CAUSTIC_MAP_ON) {
        return 1.0;
    }
    float n = boilNoise(CAUSTIC_MAP_FREQ * p + 71.0, boilTime(CAUSTIC_MAP_BOIL));
    return mix(CAUSTIC_MAP_FLOOR, 1.0, smoothstep(CAUSTIC_MAP_LOW, CAUSTIC_MAP_HIGH, n));
}

// The ripples alone at pattern point `p`, as causticField() gives them, from the same pass
// with no seeds kept: F1 is the nearest distance, which the insertion there keeps first.
float causticRipples(vec2 p, float fine) {
    const float K = 0.5 * CAUSTIC_SMOOTHNESS;
    vec2 q = causticWarp(p, fine);
    vec2 corner = floor(q - 0.5) - 1.0;
    vec2 from = texelFetch(BufferB, ivec2(0, CAUSTIC_SEED_SIDE), 0).xy;
    float f1 = 1e9;
    float smoothF1 = 0.0;
    for (int j = 0; j < 4; ++j) {
        for (int i = 0; i < 4; ++i) {
            uint id;
            float d = distance(causticSeedAt(corner + vec2(i, j), from, id), q);
            float h = i + j == 0 ? 1.0 : smoothstep(0.0, 1.0, 0.5 + 0.5 * (smoothF1 - d) / K);
            smoothF1 = mix(smoothF1, d, h) - K * h * (1.0 - h);
            f1 = min(f1, d);
        }
    }
    return f1 - smoothF1;
}

// Seed `k` (4 j + i) of field `f`'s pass, that of cell f.corner + (i, j).
vec2 causticFieldSeed(CausticField f, int k) {
    uint id;
    return causticSeedAt(f.corner + vec2(k % 4, k / 4), f.from, id);
}

// The caustic core in [0, 1] for `ripples`: the light, and the shadow it casts.
float causticCore(float ripples) {
    float ramp = clamp((ripples - CAUSTIC_CORE_LOW) / (CAUSTIC_CORE_HIGH - CAUSTIC_CORE_LOW),
                       0.0, 1.0);
    return min(1.0, CAUSTIC_CORE_GAIN * ramp);
}

// The distance (text cell heights) from the nearest line of the network for `ripples`, 0 on
// a line and at junctions. Across a border between two cells, Smooth F1 makes the ripples
// (K - 2x)^2 / 4K at x pattern cells from it, within a percent up to half a text cell.
float causticLineDistance(float ripples) {
    const float K = 0.5 * CAUSTIC_SMOOTHNESS;
    return max(0.0, 0.5 * CAUSTIC_CELL * (K - sqrt(4.0 * K * max(ripples, 0.0))));
}

// The walls' light in [0, 1] for `ripples`, `lineDistance` (causticLineDistance()) from the
// network: a crisp band CAUSTIC_WALL wide, or the core ramp (see CAUSTIC_WIDE_WALLS). `pixel`
// is a screen pixel's reach on the pond, in pond px (see pondPixel()).
float causticWall(float ripples, float lineDistance, float pixel) {
    if (!CAUSTIC_WIDE_WALLS) {
        return causticCore(ripples);
    }
    float edge = max(CAUSTIC_WALL_EDGE, pixel / pondUnit());
    return 1.0 - smoothstep(0.5 * (CAUSTIC_WALL - edge), 0.5 * (CAUSTIC_WALL + edge), lineDistance);
}

// The centre of the circle through `a`, `b` and `c`: where their three cells meet, if they
// are neighbours all round (see causticJunction()).
vec2 circumcentre(vec2 a, vec2 b, vec2 c) {
    vec2 ab = b - a;
    vec2 ac = c - a;
    float d = 2.0 * (ab.x * ac.y - ab.y * ac.x);
    d = abs(d) < 1e-6 ? 1e-6 : d;  // three seeds in a row: a junction far away
    return a + vec2(ac.y * dot(ab, ab) - ab.y * dot(ac, ac),
                    ab.x * dot(ac, ac) - ac.x * dot(ab, ab)) / d;
}

// Byte `i` of hash `h`, in [0, 1).
float hashByte(uint h, int i) {
    return float((h >> (8 * i)) & 0xffu) / 256.0;
}

// A junction of the network, where three cells meet, and its cells' seeds and hashes; `hash`
// is the same whichever order they come in, as is each detail's chance drawn from it.
struct CausticJunction {
    vec2 centre;
    vec2 s[3];
    uint id[3];
    uint hash;
};

// Whether field `f`'s nearest seeds `t` (indices into f.s) may meet at a junction within
// CAUSTIC_JUNCTION_REACH of the point, at `centre`: the cheap half of causticJunction(), which
// leaves only seeds beyond the nearest six to test. Three seeds near a point need not be
// neighbours all round: deep in a cell, or where two junctions lie close, the circle through
// them holds a fourth seed and its centre is no junction at all, but a spot mid-cell or off
// in a wall. The nearest seeds spoil most such circles.
bool causticNearJunction(CausticField f, ivec3 t, out vec2 centre) {
    centre = circumcentre(f.s[t.x], f.s[t.y], f.s[t.z]);
    if (distance(f.q, centre) > CAUSTIC_JUNCTION_REACH / CAUSTIC_CELL) {
        return false;
    }
    vec2 toA = f.s[t.x] - centre;
    float inside = (1.0 - 1e-3) * dot(toA, toA);  // the circle, less its own seeds' rounding
    for (int k = 0; k < 6; ++k) {
        vec2 v = f.s[k] - centre;
        if (dot(v, v) < inside) {
            return false;
        }
    }
    return true;
}

// The junction of field `f`'s nearest seeds `t` at `centre`, which causticNearJunction()
// passed, if it is a real one: no seed the pass visited lies inside its circle. One left out
// lies over 1.3 pattern cells from the point, so over 0.95 from a junction within reach: it
// could only spoil a circle that wide, which a junction's seldom is.
bool causticJunction(CausticField f, ivec3 t, vec2 centre, out CausticJunction j) {
    COST(1);
    vec2 toA = f.s[t.x] - centre;
    float inside = (1.0 - 1e-3) * dot(toA, toA);
    for (int k = 0; k < 16; ++k) {
        vec2 v = causticFieldSeed(f, k) - centre;
        if (dot(v, v) < inside) {
            return false;
        }
    }
    j.centre = centre;
    j.s = vec2[3](f.s[t.x], f.s[t.y], f.s[t.z]);
    j.id = uint[3](f.id[t.x], f.id[t.y], f.id[t.z]);
    j.hash = mixBits((j.id[0] ^ j.id[1] ^ j.id[2]) + 0x9e3779b9u);
    return true;
}

// The length of the wall between seed `a` and another of junction `j`, leaving it along unit
// `along`: up to its far end, where a seed of field `f` first comes as near as `a`. A point
// `t` along the wall is equidistant from `a` and seed `y` where |c - y|^2 - r^2 = 2t
// along.(y - a), c the centre and r the circle's radius; seeds behind the wall never meet it.
float causticWallLength(CausticField f, CausticJunction j, vec2 a, vec2 along) {
    COST(1);
    vec2 toA = a - j.centre;
    float r2 = dot(toA, toA);
    float far = 9.0;
    for (int k = 0; k < 16; ++k) {
        vec2 y = causticFieldSeed(f, k);
        float ahead = dot(along, y - a);
        if (ahead > 1e-3) {
            vec2 v = y - j.centre;
            far = min(far, (dot(v, v) - r2) / (2.0 * ahead));
        }
    }
    return far;
}

// The polynomial smooth minimum of `a` and `b` (Inigo Quilez): a fillet of radius about `k`
// where two distance fields meet.
float smoothMin(float a, float b, float k) {
    float h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0);
    return mix(b, a, h) - k * h * (1.0 - h);
}

// The distance from the origin to `v` in units stretched `stretch` times along unit `axis`:
// an oval's, near enough for edges a pixel wide.
float ovalDistance(vec2 v, vec2 axis, float stretch) {
    return length(vec2(dot(v, axis) / stretch, dot(v, vec2(-axis.y, axis.x))));
}

// The foam at junction `j` of field `f`: x its light, y its bubbles' cover. One junction in
// CAUSTIC_FOAM_SHARE gets some: perhaps an oval bubble at its heart, set off it a little, and
// along each of its three walls none, one or two beads drawn out along the wall, shrinking
// outward and set off the wall's line to either side. A bead stays on the near half of its
// wall, so it never hangs past the wall's end nor meets the far junction's foam. Each bubble
// brings its own rim of light, whose disc a smooth minimum fuses into the walls, so a bubble
// never cuts a wall in two. `px` is a screen pixel's reach on the pond, in pattern cells.
vec2 causticFoam(CausticField f, CausticJunction j, float px) {
    COST(2);
    if (hashByte(j.hash, 0) >= CAUSTIC_FOAM_SHARE) {
        return vec2(0.0);
    }
    const float UNIT = 1.0 / CAUSTIC_CELL;  // a text cell height, in pattern cells
    float rim = CAUSTIC_FOAM_RIM * UNIT;
    float disc = 9.0;  // the distance from the rims of light, and from the bubbles
    float cut = 9.0;
    float heart = 0.0;
    if (hashByte(j.hash, 1) < CAUSTIC_FOAM_HEART_SHARE) {
        heart = mix(CAUSTIC_FOAM_HEART.x, CAUSTIC_FOAM_HEART.y, hashByte(j.hash, 2)) * UNIT;
        float turn = TAU * hashByte(j.hash, 3);
        vec2 axis = vec2(cos(turn), sin(turn));
        float d = ovalDistance(f.q - j.centre - 0.3 * heart * axis, axis,
                               1.0 + CAUSTIC_FOAM_OVAL * fract(8.0 * hashByte(j.hash, 3)));
        disc = d - heart - rim;
        cut = d - heart;
    }
    for (int k = 0; k < 3; ++k) {
        // The wall between the other two cells leaves the junction away from this one; its
        // beads take their chances from the cell it faces, not from k, which is only the
        // seeds' order of nearness to the point.
        uint h = mixBits((j.hash ^ j.id[k]) + 1u);
        if (hashByte(h, 0) < 0.45) {
            continue;
        }
        vec2 a = j.s[(k + 1) % 3];
        vec2 b = j.s[(k + 2) % 3];
        vec2 along = normalize(vec2(a.y - b.y, b.x - a.x));
        along = dot(along, j.s[k] - a) > 0.0 ? -along : along;
        float end = 0.5 * causticWallLength(f, j, a, along);
        float r = mix(CAUSTIC_FOAM_BEAD.x, CAUSTIC_FOAM_BEAD.y, hashByte(h, 1)) * UNIT;
        float reach = heart > 0.0 ? 1.4 * heart + rim : rim;
        float aside = (hashByte(h, 3) - 0.5) * 0.8;
        float stretch = 1.0 + CAUSTIC_FOAM_OVAL * fract(8.0 * hashByte(h, 3));
        for (int n = 0; n < 2; ++n) {
            if (hashByte(h, 0) < 0.45 + 0.35 * float(n) || reach + 2.0 * stretch * r + rim > end) {
                break;
            }
            reach += stretch * r;
            vec2 at = j.centre + reach * along + aside * r * vec2(-along.y, along.x);
            float d = ovalDistance(f.q - at, along, stretch);
            disc = min(disc, d - r - rim);
            cut = min(cut, d - r);
            reach += stretch * r + rim;
            r *= mix(0.5, 0.85, hashByte(h, 2));
            aside = -aside;
        }
    }
    const float FILLET = CAUSTIC_FOAM_FILLET * UNIT;
    float wallHalf = (CAUSTIC_WIDE_WALLS ? 0.5 * CAUSTIC_WALL
                                         : 0.5 * causticLineDistance(CAUSTIC_CORE_LOW)) * UNIT;
    float pool = smoothMin(disc, 0.5 * (f.d[1] - f.d[0]) - wallHalf, FILLET);
    // Only near the rims: elsewhere the pool would only redraw the walls.
    float near = 1.0 - smoothstep(1.5 * FILLET - 2.0 * px, 1.5 * FILLET, disc);
    return vec2((1.0 - smoothstep(-px, px, pool)) * near, 1.0 - smoothstep(-px, px, cut));
}

// The arcs of light inset along the inside of the cells' sides for field `f`, `lineDistance`
// (causticLineDistance()) from the network, in [0, 1]: the level line CAUSTIC_ARC_INSET from
// the walls' centre, which rounds the corners as the cells do. Each cell's side toward a
// neighbour (a hash of the ordered pair) carries one in CAUSTIC_ARC_SHARE, over a stretch of
// 0.3 to 0.75 pattern cells somewhere along it; an arc stops where its side meets the next.
// `pixel` is a screen pixel's reach on the pond, in pond px (see pondPixel()).
float causticArcs(CausticField f, float lineDistance, float pixel) {
    COST(1);
    uint side = mixBits(f.id[0] * 0x85ebca6bu ^ f.id[1]);
    if (hashByte(side, 0) >= CAUSTIC_ARC_SHARE) {
        return 0.0;
    }
    vec2 across = normalize(f.s[1] - f.s[0]);
    float t = dot(f.q - 0.5 * (f.s[0] + f.s[1]), vec2(-across.y, across.x));  // along the side
    float start = -0.35 + 0.35 * hashByte(side, 1);
    float end = start + 0.3 + 0.45 * hashByte(side, 2);
    float stretch = smoothstep(start, start + 0.05, t) * (1.0 - smoothstep(end - 0.05, end, t));
    float halfWidth = 0.5 * CAUSTIC_ARC_WIDTH;
    float arc = 1.0 - smoothstep(halfWidth, halfWidth + pixel / pondUnit(),
                                 abs(lineDistance - CAUSTIC_ARC_INSET));
    return CAUSTIC_ARC_LIGHT * arc * stretch;
}

// The dots of light near junction `j` of field `f`, in [0, 1]: one in CAUSTIC_DOT_SHARE of
// the junction's three cell corners gets one, on the line from the junction to the cell's
// seed, unless that leaves it within CAUSTIC_DOT_CLEAR of one of the cell's walls (a narrow
// corner, a small cell). `px` is a screen pixel's reach on the pond, in pattern cells.
float causticDots(CausticField f, CausticJunction j, float px) {
    COST(1);
    const float UNIT = 1.0 / CAUSTIC_CELL;
    float dots = 0.0;
    for (int k = 0; k < 3; ++k) {
        uint h = mixBits(j.hash ^ j.id[k]);
        if (hashByte(h, 0) < CAUSTIC_DOT_SHARE) {
            float away = (CAUSTIC_DOT_DISTANCE + 0.33 * (hashByte(h, 1) - 0.5)) * UNIT;
            vec2 at = j.centre + normalize(j.s[k] - j.centre) * away;
            float r = CAUSTIC_DOT_RADIUS * UNIT;
            // The distance from `at` to the wall between the cell and that of seed y.
            float clear = 9.0;
            for (int n = 0; n < 16; ++n) {
                vec2 y = causticFieldSeed(f, n);
                vec2 across = y - j.s[k];
                float apart = length(across);
                if (apart > 1e-4) {
                    clear = min(clear, dot(at - 0.5 * (y + j.s[k]), -across) / apart);
                }
            }
            if (clear - r >= (0.5 * CAUSTIC_WALL + CAUSTIC_DOT_CLEAR) * UNIT) {
                dots = max(dots, 1.0 - smoothstep(r - px, r + px, distance(f.q, at)));
            }
        }
    }
    return dots;
}

// The caustic light of field `f`: x its light in [0, 1], the walls with the details turned on
// over them, y its bubbles' cover, where the light is cut and the water shows. The walls
// follow the Blender tutorial's final frame; the foam, arcs and dots a flat illustration of
// toon water. The details hang on the network's junctions and sides, so they move with it.
// A junction whose foam or dots reach the point has its three seeds within F1 plus twice
// CAUSTIC_JUNCTION_REACH of it, so among its nearest few: the triples of the six nearest
// catch all but a rare dot (left out whole), where five now and then cut a bubble short.
// Most triples are too uneven to meet within reach, and are skipped before their centre.
// The likely junctions are tested in full and drawn after, so that code is written out once,
// not per triple; more than four within reach of one point would take a cluster of tiny
// cells. `pixel` is a screen pixel's reach on the pond, in pond px (see pondPixel()).
vec2 causticLight(CausticField f, float pixel) {
    float lineDistance = causticLineDistance(f.ripples);
    float light = causticWall(f.ripples, lineDistance, pixel);
    if (CAUSTIC_ARCS_ON) {
        light = max(light, causticArcs(f, lineDistance, pixel));
    }
    float bubbles = 0.0;
    if (CAUSTIC_FOAM_ON || CAUSTIC_DOTS_ON) {
        float px = pixel / (CAUSTIC_CELL * pondUnit());
        const ivec3 TRIPLES[20] = ivec3[20](
            ivec3(0, 1, 2), ivec3(0, 1, 3), ivec3(0, 1, 4), ivec3(0, 1, 5), ivec3(0, 2, 3),
            ivec3(0, 2, 4), ivec3(0, 2, 5), ivec3(0, 3, 4), ivec3(0, 3, 5), ivec3(0, 4, 5),
            ivec3(1, 2, 3), ivec3(1, 2, 4), ivec3(1, 2, 5), ivec3(1, 3, 4), ivec3(1, 3, 5),
            ivec3(1, 4, 5), ivec3(2, 3, 4), ivec3(2, 3, 5), ivec3(2, 4, 5), ivec3(3, 4, 5));
        const float SPREAD = 2.0 * CAUSTIC_JUNCTION_REACH / CAUSTIC_CELL;
        ivec3 near[4];
        vec2 centres[4];
        int count = 0;
        for (int t = 0; t < 20 && count < 4; ++t) {
            if (f.d[TRIPLES[t].z] - f.d[TRIPLES[t].x] <= SPREAD
                && causticNearJunction(f, TRIPLES[t], centres[count])) {
                near[count++] = TRIPLES[t];
            }
        }
        for (int n = 0; n < count; ++n) {
            CausticJunction j;
            if (!causticJunction(f, near[n], centres[n], j)) {
                continue;
            }
            if (CAUSTIC_FOAM_ON) {
                vec2 foam = causticFoam(f, j, px);
                light = max(light, foam.x);
                bubbles = max(bubbles, foam.y);
            }
            if (CAUSTIC_DOTS_ON) {
                light = max(light, causticDots(f, j, px));
            }
        }
    }
    return vec2(light * (1.0 - bubbles), bubbles);
}

// The refraction's offset (pond px, for the full water depth, before the calm and the map) at
// the point of field `f`: the floor seen there lies that far off (see REFRACTION_ON).
// `toPattern` is the pattern's derivative along the pond, the warp's included (columns: pattern
// cells per pond px along x and along y). The surface over the pattern is the soft minimum of
// the squared distances to the nearest seeds,
//   h = -log(sum exp(-k d^2)) / k,  k = CAUSTIC_CELL / REFRACTION_SOFT,
// a bowl round each seed rising to a ridge on each wall, rounded over about REFRACTION_SOFT
// text cell heights. Its slope sum w 2 (q - s), w the softmax of -k d^2, is smooth everywhere,
// so the floor swells and slides without a crease. The five nearest seeds weigh in, each less
// the sixth's weight: no weight jumps when the sixth and seventh trade places, where cutting
// at six would leave a step of 0.6 % of the offset at REFRACTION_SOFT 1, 7 % at 2. The row
// vector slope * toPattern is the slope on the pond, the warp's bends included, so the bowls
// follow the walls as drawn. Where the warp squeezes the pattern (to 3 times and more along
// the boil's push), the slope grows by the squeeze and its curvature by its square, and the
// floor folded there at a third of the strength it holds elsewhere; dividing by the squeeze
// squared, past 1, keeps the curvature as it is on the unwarped pattern. The steepest slope
// on the unwarped pattern, measured on a numpy model of the seeds at 99.9 %, is about
// 1 / (0.52 + 0.65 REFRACTION_SOFT) cell between REFRACTION_SOFT 0.5 and 2; scaled by it,
// the largest offset is REFRACTION text cell heights (measured: 0.98 at 1.0, 1.98 at 2.0).
vec2 causticRefraction(CausticField f, mat2 toPattern) {
    float k = CAUSTIC_CELL / REFRACTION_SOFT;
    float nearest = f.d[0] * f.d[0];
    float sixth = exp(-k * (f.d[5] * f.d[5] - nearest));
    vec2 slope = vec2(0.0);
    float total = 0.0;
    for (int n = 0; n < 5; ++n) {
        float w = exp(-k * (f.d[n] * f.d[n] - nearest)) - sixth;
        slope += w * (f.q - f.s[n]);
        total += w;
    }
    slope *= 2.0 / max(total, 1e-6);
    // The squeeze squared: the larger eigenvalue of t^T t, t the pattern's derivative in
    // pattern cells per pattern cell, 1 with no warp.
    mat2 t = CAUSTIC_CELL * pondUnit() * toPattern;
    float spread = dot(t[0], t[0]) + dot(t[1], t[1]);
    float area = determinant(t);
    float squeeze = 0.5 * (spread + sqrt(max(spread * spread - 4.0 * area * area, 0.0)));
    vec2 onPond = (slope * t) / max(1.0, squeeze);
    return -REFRACTION * (0.52 + 0.65 * REFRACTION_SOFT) * pondUnit() * onPond;
}

// One layer of surfaceWaves(): value noise on a lattice repeating every `period` units, so a
// layer travelling a whole period along an axis comes back as it was. Quintic blending makes
// the slope's own slope continuous, so the floor it bends stretches without a crease. Returns
// the slope (xy, per lattice unit) and the value (z, in [0, 1]); `p` must stay positive.
vec3 waveNoise(vec2 p, uint period) {
    COST(1);
    vec2 f = fract(p);
    vec2 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    vec2 du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    uvec2 i = uvec2(floor(p)) % period;
    uvec2 j = (i + 1u) % period;
    float a = corner(i);
    float b = corner(uvec2(j.x, i.y)) - a;
    float c = corner(uvec2(i.x, j.y)) - a;
    float d = corner(j) - a - b - c;
    return vec3(du * vec2(b + d * u.y, c + d * u.x), a + b * u.x + c * u.y + d * u.x * u.y);
}

// The waves' refraction offset (pond px, for the full water depth, before the calm and the
// map) at pond point `pond` (see REFRACTION_ON): the slope of two layers of noise crossing at
// about 100 degrees, the second smaller and fainter, each travelling along its own axis. Two
// layers passing through each other never just slide: the bumps grow, merge and fade as they
// go, at a steady pace with no pause. The pond's own coordinates carry them, so the camera's
// tilt foreshortens them as it does the floor. The slope's 99.9th percentile on a numpy model
// of the two layers is 2.44 per lattice unit; scaled by it, the largest offset is
// REFRACTION_WAVES text cell heights.
vec2 surfaceWaves(vec2 pond) {
    const uint PERIOD = 64u;
    const mat2 TURNS[2] = mat2[2](mat2(0.825, 0.565, -0.565, 0.825),     // 0.6 radians
                                  mat2(-0.737, 0.675, -0.675, -0.737));  // 2.4 radians
    const float SCALES[2] = float[2](1.0, 1.0 / 0.7);
    const float WEIGHTS[2] = float[2](1.0, 0.7);
    vec2 p = pond / (REFRACTION_WAVE_SIZE * pondUnit());
    vec2 slope = vec2(0.0);
    for (int n = 0; n < 2; ++n) {
        float rate = SCALES[n] * REFRACTION_WAVE_SPEED / REFRACTION_WAVE_SIZE / float(PERIOD);
        float travel = float(PERIOD) * cycle(rate * (1.0 - 0.15 * float(n))) / TAU;
        vec2 q = SCALES[n] * (TURNS[n] * p) + vec2(travel, 0.0) + 1024.0 + 17.0 * float(n);
        slope += WEIGHTS[n] * SCALES[n] * (waveNoise(q, PERIOD).xy * TURNS[n]);
    }
    return -REFRACTION_WAVES * pondUnit() * slope / 2.44;
}

// ---- Floor ----

// The pond floor, still: a painted texture of mossy stones, blue water and a brown bed (the
// `rocks` image at the end of the file), laid without a visible repeat by hex-tiling (see
// floorColour()). Its colours are the floor's own, painted in the texture, not the scheme's.
const float FLOOR_TILE = 32.0;  // one tile of the texture, in text cell heights: 6 to 8
                                // stones across, each four or five text rows wide,
                                // so the stones read as a floor far below the text
const float FLOOR_DETAIL = 0.5;  // the finest floor detail drawn, in text cell heights: a
                                 // period of half a cell stays coarser than the letters'
                                 // band (about 3 cycles a letter), where texture masks text
                                 // most, and keeps the stones' shapes
const float FLOOR_TEXELS = 192.0;  // the rocks image's side
// The mip level the floor's softened reads select (see floorBlur()): a level-n texel spans
// 2^n * FLOOR_TILE / FLOOR_TEXELS cell heights, and FLOOR_DETAIL / 2 of them is a period of
// FLOOR_DETAIL. Tile and detail are both in cell heights, so it is the same at every font
// size: log2(1.5) = 0.585 at 0.5 and 32.
const float FLOOR_LOD = log2(FLOOR_TEXELS * FLOOR_DETAIL / (2.0 * FLOOR_TILE));

// Hex-tiling, after Mikkelsen, "Practical Real-Time Hex-Tiling" (JCGT 11(3), 2022): the floor
// is cut into hexagons, each showing the texture shifted at random (not turned: the painted
// light comes from one side), and a pixel blends the three hexagons around it. The blend
// favours the brighter sample, so near a border a stone of one hexagon lies whole over the
// other's dark bed rather than fading into it as a ghost.
const bool FLOOR_HEX_ON = true;       // off false: plain tiling, one read instead of three
const float FLOOR_HEX = 0.5;          // distance between hexagon centres, in tiles
const float FLOOR_FALLOFF = 7.0;      // power on the blend weights: higher, narrower borders
const float FLOOR_BRIGHT_WINS = 0.6;  // 0 a plain blend; toward 1 the brighter sample wins
const float FLOOR_SHARPNESS = 0.7;    // 0.5 off; toward 1 a harder cut between hexagons

// Weights `w` summing to 1 pushed toward the largest, as Mikkelsen's Gain3: `r` 0.5 keeps
// them, toward 1 the largest takes all.
vec3 sharpened(vec3 w, float r) {
    float k = log(1.0 - r) / log(0.5);
    vec3 high = 2.0 * step(0.5, w);
    vec3 low = 2.0 * (1.0 - high);
    vec3 g = 0.5 * high + 0.25 * low * pow(max(vec3(0.0), high + w * low), vec3(k));
    return g / (g.x + g.y + g.z);
}

// The factor on the floor's texture derivatives that makes its reads select FLOOR_LOD, so
// no detail finer than FLOOR_DETAIL shows. Never sharper than the texture as drawn (only for
// cells under a pixel). The derivatives are taken on the screen, through the camera (see
// pondPoint()), so the limit holds in screen cell heights, where it keeps the floor off the
// letters' band: the far floor reads coarser levels, the near one finer. The reads filter
// isotropically, so where the view foreshortens the pond they take the coarser axis's level.
float floorBlur() {
    float drawn = float(textureSize(rocks, 0).x) / (FLOOR_TILE * pondUnit());  // texels a px
    return max(1.0, exp2(FLOOR_LOD) / drawn);
}

// The texture's colour (linear) in hexagon `hex` (its centre's index on the triangular grid
// of centres) at texture coordinate `st`, whose screen derivatives are `dx` and `dy`. The
// hexagon's shift comes from a hash of its index, so the floor stays put.
vec3 hexSample(ivec2 hex, vec2 st, vec2 dx, vec2 dy) {
    COST(1);
    uvec2 key = uvec2(hex + 32768);  // positive, for the hash
    uint seed = key.x * 1597334677u ^ key.y * 3812015801u;
    vec2 shift = vec2(random(seed), random(seed ^ 0x9e3779b9u));
    // The derivatives ignore the jump in shift between hexagons, so the mip level is the
    // same on both sides of a border: no seam of blurred texels.
    return textureGrad(rocks, st + shift, dx, dy).rgb;
}

// The texture's colour (linear) at texture coordinate `st`, hex-tiled: three reads, from the
// hexagons whose centres make the triangle around `st`, each weighted by nearness to its
// centre and by brightness (the cube root of luminance, OKLab's lightness on a grey), each
// with the derivatives `dx` and `dy` (see floorAt()). The samples are summed in linear light:
// within one texture that is filtering, not mixing.
vec3 floorColour(vec2 st, vec2 dx, vec2 dy) {
    // Skewed so the hexagon centres, FLOOR_HEX apart, fall on whole numbers.
    vec2 p = st / FLOOR_HEX;
    vec2 skewed = vec2(p.x - 0.57735027 * p.y, 1.15470054 * p.y);
    ivec2 base = ivec2(floor(skewed));
    vec2 f = fract(skewed);
    float down = step(1.0, f.x + f.y);  // 1 in the triangle pointing down
    float flip = 2.0 * down - 1.0;
    vec3 near = vec3((f.x + f.y - 1.0) * flip, down - f.y * flip, down - f.x * flip);
    int d = int(down);
    vec3 c1 = hexSample(base + ivec2(d, d), st, dx, dy);
    vec3 c2 = hexSample(base + ivec2(d, 1 - d), st, dx, dy);
    vec3 c3 = hexSample(base + ivec2(1 - d, d), st, dx, dy);
    vec3 bright = pow(vec3(luminance(c1), luminance(c2), luminance(c3)), vec3(1.0 / 3.0));
    vec3 w = mix(vec3(1.0), bright, FLOOR_BRIGHT_WINS) * pow(near, vec3(FLOOR_FALLOFF));
    w = sharpened(w / (w.x + w.y + w.z), FLOOR_SHARPNESS);
    return w.x * c1 + w.y * c2 + w.z * c3;
}

// The floor (sRGB, encoded: the stack blends there) seen at pond point `pond` (see
// pondPoint()) and read `shift` pond px from it (the refraction, see REFRACTION_ON), its
// detail `blur` times wider than FLOOR_DETAIL (1 or more: a coarser mip level). The mip level
// comes from the unshifted point, so the refraction's stretch neither blurs the floor where it
// squeezes nor sharpens it where it swells: the detail limit holds as drawn. The texture lies
// from the tab's bottom-left corner, so it runs on unbroken from one pane into the next; its
// top row lies at v = 0 and y grows upward, hence 1 - v to keep it upright.
vec3 floorAt(vec2 pond, vec2 shift, float blur) {
    vec2 uv = pond / (FLOOR_TILE * pondUnit());
    vec2 st = vec2(uv.x, 1.0 - uv.y);
    blur *= floorBlur();
    vec2 dx = dFdx(st) * blur;
    vec2 dy = dFdy(st) * blur;
    st += vec2(shift.x, -shift.y) / (FLOOR_TILE * pondUnit());
    if (FLOOR_HEX_ON) {
        return toSrgb(floorColour(st, dx, dy));
    }
    COST(1);
    return toSrgb(textureGrad(rocks, st, dx, dy).rgb);
}

// ---- Blend modes ----

// The W3C Compositing and Blending formulas (https://www.w3.org/TR/compositing-1/), per
// channel, on gamma-encoded sRGB in [0, 1] as the design tool blends: `b` the backdrop, `s`
// the layer. A layer of opacity a lands as mix(b, blend(b, s), a).

vec3 screen(vec3 b, vec3 s) {
    return b + s - b * s;
}

// Multiply where the backdrop is dark, screen where it is light: contrast up around 0.5.
vec3 overlay(vec3 b, vec3 s) {
    return mix(2.0 * b * s, screen(s, 2.0 * b - 1.0), step(0.5, b));
}

// Darkens where the layer is under 0.5, lightens over it, never past black or white.
vec3 softLight(vec3 b, vec3 s) {
    vec3 d = mix(sqrt(b), ((16.0 * b - 12.0) * b + 4.0) * b, step(b, vec3(0.25)));
    return mix(b + (2.0 * s - 1.0) * (d - b), b - (1.0 - 2.0 * s) * b * (1.0 - b),
               step(s, vec3(0.5)));
}

// ---- The stack ----

// The pond follows the user's design, layer for layer: an image editor's stack, blended in
// sRGB, from the bottom up (see background()):
//   floor; the water's illumination (overlay, twice); the water over it, a full depth; the
//   floor's shadows (the lily pads' among them); the caustics (screen); the koi, each under
//   the water of its own depth, and over them the caustic lines (normal); the lily pads on
//   the surface over all (normal)
// the theme's layers lying over the water and the lines, not the koi, which keep their own
// colours, and only LILY_FOG over the lily pads (LILY_FLOWER_FOG over their flowers). Around
// the text the pond calms (see TEXT_CALM): its shadows and caustics fade and its floor blurs,
// so the text lies on the pond's own colour. On a light background shafts of sunlight cross
// the pond over all of it, pads included, brightest behind the text (see SUN_RAYS). The
// theme's layers take the theme's own
// background, without the context tint; the tint takes the water's body instead (see
// WATER_LAB), so whatever lies under water picks it up. Colours are sRGB as the design stores
// them (hex in the comments).
// The water, a blue-teal body the floor and the koi lie in: what lies at depth d (1 the floor,
// 0 the surface) shows through it as Beer-Lambert absorption, each channel keeping
// WATER_CLARITY^d of its own light and taking the rest from WATER_BODY, the light the water
// itself scatters back. Red goes first, so the deeper a thing lies, the more it turns the
// water's colour and the less its own contrast shows.
const vec3 WATER_BODY = vec3(0.1339, 0.3745, 0.4776);  // #22607a, OKLCH 0.46 0.075 230, between
                                                      // the illumination's two ends
const vec3 WATER_CLARITY = vec3(0.20, 0.30, 0.34);     // the floor's own light that reaches
                                                      // the surface, per channel
// A context tint (root, ssh) colours the water rather than the theme's layers: WATER_BODY
// turns, in OKLCH, to the context's hue, keeping its lightness so neither the scene's contrast
// nor the text's moves; its chroma rises to the context's when that is the more colourful,
// as far as the sRGB gamut allows at that lightness (see waterBody()). The caustic light, the
// illumination and the painted floor keep their own colours: it is the water that changes.
const vec3 WATER_LAB = vec3(0.4613, -0.0488, -0.0571);  // WATER_BODY in OKLab
// How tinted the pane is, read from how far its painted background lies from the theme's in
// OKLab (a, b): the tint's strength is not given to shaders, and the gap it makes depends on
// the theme (HCT chroma is worth less OKLab chroma near white). From TINT_SEEN_LOW to
// _HIGH the water turns; past it, it is the context's whole. Tililix's default tint (0.3)
// lies past _HIGH on dark and light themes alike; a tint of 0 leaves the water as designed.
const float TINT_SEEN_LOW = 0.005;   // under it, 8-bit rounding of a translucent pane
const float TINT_SEEN_HIGH = 0.015;
const vec3 CAUSTIC_CAP = vec3(0.5451, 0.6863, 0.8000);         // #8BAFCC, the light's cap
const float CAUSTIC_GAIN = 0.8;                                // the core's share in it
// The shadows, one model for both casters. The light falls from the upper right; a caster at
// the surface (the caustic network) casts its shape moved SHADOW_OFFSET left and down onto the
// floor, edged by a penumbra SHADOW_SOFT wide (see causticShadow() and koiLook()). A koi lies
// under the surface, nearer the floor, so its shadow is both closer and sharper: offset and
// penumbra scale with its height over the floor, 1 - depth. Both are in text cell heights
// (20 px at the design's 20 px cell), so they scale with the font. The shadows only darken
// the floor: the caustic light, the surface's, lies over them, and the shadows multiply, so
// the network's pattern runs on through a koi's shadow.
const float SHADOW_OFFSET = 1.0;
const float SHADOW_SOFT = 0.5;
// The share of the floor's light each shadow takes at full coverage (1 black).
const float CAUSTIC_SHADOW = 0.3;
const float KOI_SHADOW = 0.5;
// The illumination, a linear gradient across the tab from ILLUMINATION_TOP (upper right) to
// ILLUMINATION_BOTTOM (lower left), mixed in sRGB; ILLUMINATION_AXIS maps the tab's
// normalised (x, y down, 1) to its parameter, the design's paint transform as stored.
const vec3 ILLUMINATION_TOP = vec3(0.2706, 0.4706, 0.5529);     // #45788D
const vec3 ILLUMINATION_BOTTOM = vec3(0.3020, 0.3804, 0.5686);  // #4D6191
const vec3 ILLUMINATION_AXIS = vec3(-0.8218885, 0.7842044, 0.4847467);
// The theme's layers: on a light background, soft light then LIGHT_VEIL of it; on a dark one,
// difference, screen, then DARK_VEIL of it. THEME_LIGHT_LOW to _HIGH (the background's OKLab
// L) crossfades the two, so mid-grey backgrounds get neither stack whole.
const float LIGHT_VEIL = 0.2;
const float DARK_VEIL = 0.4;
const float THEME_LIGHT_LOW = 0.4;
const float THEME_LIGHT_HIGH = 0.6;
// The calm around the text, as maps mask the busy layers under their labels and glass blurs
// what lies behind it: the pond keeps its colour but loses its detail. Where it is drawn
// follows a soft box shadow under the text runs, as CSS draws one: every cell that holds
// something (a character, or a background of its own) is a box, moved TEXT_CALM_OFFSET right
// and down and blurred by a Gaussian of TEXT_CALM_SIGMA (both in text cell heights). From a
// cover of TEXT_CALM_WHOLE on (a lone line of text covers about 0.8 along its middle, 0.4
// along its edges), TEXT_CALM of the caustics, the koi and the floor's shadows fade, and the
// floor is read TEXT_CALM_LEVELS mip levels coarser (each level doubles the blur).
const float TEXT_CALM = 1.0;
const float TEXT_CALM_WHOLE = 0.4;
const float TEXT_CALM_OFFSET = 0.1;
const float TEXT_CALM_SIGMA = 0.4;
const float TEXT_CALM_LEVELS = 3.0;
// On a light background slanted beams of sunlight cross the pane, in front of everything in
// the pond, lily pads included, and the text sits in them, so dark text reads on sunlight.
// They run along SUN_RAYS_SLANT (screen x, y up) and are placed by the text: across them the
// pane is cut into SUN_BEAM_BINS bands, and along them into eighths; a stretch of a band
// lights up as its text grows dense (SUN_BEAM_SPARSE of it nothing, SUN_BEAM_DENSE whole,
// see sunBeamSlot()), easing over SUN_BEAM_FADE seconds, and lights its neighbours' too. A
// lit band glows along its whole length at SUN_BEAM_TAIL of its brightest, brighter along the
// stretches with text, so a beam is brightest where it falls on the text. A beam's edge is a
// cel step SUN_BEAM_EDGE of a band wide, each band is SUN_BEAM_DIM or 1 of SUN_RAYS_BRIGHT
// strong, and streaks, two cel steps of a noise SUN_BEAM_STREAKS to a band, dim it to
// SUN_BEAM_STREAK_LOW between, so a beam is a bundle of rays. All of it scales with the pane.
// Over the rest of the pond faint shafts, SUN_RAYS_FAINT strong, sway by SUN_RAYS_SWAY: a
// slow noise SUN_RAYS_FREQ across them, cut into two cel steps at SUN_RAYS_STEPS, boiling
// SUN_RAYS_BOIL noise units a second, broken along their length and flickering with the
// surface's ripples, in units of the tab's diagonal over SUN_RAYS_SCALE. The light,
// SUN_RAYS_COLOUR, is screened over the pond. It scales with the light stack's share
// (THEME_LIGHT_LOW to _HIGH): dark backgrounds get none.
const bool SUN_RAYS = true;
const vec2 SUN_RAYS_SLANT = vec2(0.45, -1.0);
const float SUN_RAYS_FREQ = 0.3;
const vec2 SUN_RAYS_STEPS = vec2(0.12, 0.38);
const float SUN_RAYS_SWAY = 1.5;
const float SUN_RAYS_BOIL = 0.06;
const float SUN_RAYS_FAINT = 0.15;
const float SUN_RAYS_SCALE = 70.0;
const float SUN_RAYS_BRIGHT = 0.9;
const vec3 SUN_RAYS_COLOUR = vec3(1.0, 0.96, 0.86);  // a warm white
const int SUN_BEAM_BINS = 10;
const float SUN_BEAM_FADE = 0.6;
const float SUN_BEAM_EDGE = 0.04;
const float SUN_BEAM_DIM = 0.6;
const float SUN_BEAM_TAIL = 0.15;
const float SUN_BEAM_SPARSE = 0.1;
const float SUN_BEAM_DENSE = 0.45;
const float SUN_BEAM_STREAKS = 1.5;
const float SUN_BEAM_STREAK_LOW = 0.45;


// The illumination's colour at tab pixel `tabPixel`, in tab coordinates so it runs on across
// panes. The design's ends lie a little inside the corners: it is flat in their last stretch.
// It stays on the screen, not the pond (see pondPoint()): it is the light over the view as the
// design paints it, a gradient without a feature to foreshorten, and its ends keep to the
// tab's corners as drawn.
vec3 illumination(vec2 tabPixel) {
    vec2 uv = vec2(tabPixel.x, tabSize().y - tabPixel.y) / tabSize();
    float t = clamp(dot(ILLUMINATION_AXIS, vec3(uv, 1.0)), 0.0, 1.0);
    return mix(ILLUMINATION_TOP, ILLUMINATION_BOTTOM, t);
}

// The caustic network's shadow coverage where its caster has `ripples`, in [0, 1]: whole on
// a line's centre, fading out across its half width (the light's core) and SHADOW_SOFT past
// it, so the band stays dark but narrow; a box blur of such thin lines would only pale them.
float causticShadow(float ripples) {
    float x = causticLineDistance(ripples);
    float halfWidth = causticLineDistance(CAUSTIC_CORE_LOW);
    return 1.0 - smoothstep(0.0, halfWidth + SHADOW_SOFT, x);
}

// The theme's layers over the scene `scene` for the theme's background `bg` (sRGB, no context
// tint) of OKLab lightness `lbg`. Both stacks are cheap, so both run and crossfade.
vec3 themed(vec3 scene, vec3 bg, float lbg) {
    vec3 light = mix(softLight(scene, bg), bg, LIGHT_VEIL);
    vec3 dark = mix(screen(abs(scene - bg), bg), bg, DARK_VEIL);
    return mix(dark, light, smoothstep(THEME_LIGHT_LOW, THEME_LIGHT_HIGH, lbg));
}

// `colour` (sRGB) seen through `depth` floor depths of water whose body is `body` (sRGB,
// see waterBody()).
vec3 underWater(vec3 colour, float depth, vec3 body) {
    vec3 through = pow(WATER_CLARITY, vec3(depth));
    return colour * through + body * (1.0 - through);
}

// Whether OKLab `lab` lies in the sRGB gamut, give or take rounding.
bool inGamut(vec3 lab) {
    vec3 c = linearFromOklab(lab);
    return all(greaterThanEqual(c, vec3(-1e-4))) && all(lessThanEqual(c, vec3(1.0001)));
}

// The water's body (sRGB) for a context of OKLab (a, b) `context`, turned `strength` of the
// way (see WATER_LAB): WATER_BODY's lightness; the hue along the shorter arc toward the
// context's; the chroma toward the larger of the two, then cut back into the gamut by
// bisection (eight halvings: under 0.001 of chroma). Exactly WATER_BODY at strength 0.
vec3 waterBody(vec2 context, float strength) {
    float chroma = length(context);
    if (strength <= 0.0 || chroma < 1e-4) {
        return WATER_BODY;
    }
    float waterChroma = length(WATER_LAB.yz);
    float waterHue = atan(WATER_LAB.z, WATER_LAB.y);
    float turn = mod(atan(context.y, context.x) - waterHue + 0.5 * TAU, TAU) - 0.5 * TAU;
    float hue = waterHue + strength * turn;
    vec2 along = vec2(cos(hue), sin(hue));
    float c = mix(waterChroma, max(waterChroma, chroma), strength);
    if (!inGamut(vec3(WATER_LAB.x, c * along))) {
        float low = 0.0;
        for (int i = 0; i < 8; ++i) {
            float mid = 0.5 * (low + c);
            if (inGamut(vec3(WATER_LAB.x, mid * along))) {
                low = mid;
            } else {
                c = mid;
            }
        }
        c = low;
    }
    return toSrgb(linearFromOklab(vec3(WATER_LAB.x, c * along)));
}

// erf(x) per component, to about 5e-4 (Abramowitz and Stegun 7.1.27).
vec4 erf4(vec4 x) {
    vec4 a = abs(x);
    vec4 d = 1.0 + (0.278393 + (0.230389 + 0.078108 * a * a) * a) * a;
    d *= d;
    return sign(x) - sign(x) / (d * d);
}

// Whether cell `cell` calms the pond around it: it holds a character (spaces aside, the second
// half of a wide one included), is selected, or has a background of its own.
bool calmsPond(ivec2 cell) {
    COST(1);
    if (any(lessThan(cell, ivec2(0))) || any(greaterThanEqual(cell, tililixGridSize))) {
        return false;  // tililixCell() reads such a cell as all zeros: no scheme background flag
    }
    TililixCell c = tililixCell(cell);
    return (c.codepoint != 0u && c.codepoint != 32u)
        || tililixCellIs(c, TILILIX_CELL_WIDE_SECOND_HALF)
        || tililixCellIs(c, TILILIX_CELL_SELECTED)
        || !tililixCellIs(c, TILILIX_CELL_SCHEME_BACKGROUND);
}

// The text's calm's coverage at pixel `fragCoord`, in [0, 1]: the calming cells' boxes, moved
// TEXT_CALM_OFFSET right and down, blurred by a Gaussian of TEXT_CALM_SIGMA. A blurred box
// is the product of two erf steps (Evan Wallace, "Fast rounded rectangle shadows"), and the
// blur is linear, so summing each cell's own over a 5 x 3 window (the cells within 2.5 sigma
// and more) shades a whole run as one box: no seam between cells.
float textCalmCover(vec2 fragCoord) {
    vec2 size = tililixCellSize.x > 0.0 ? tililixCellSize : vec2(0.5, 1.0) * cellHeight();
    float sigma = TEXT_CALM_SIGMA * cellHeight();
    // The point whose cells' unmoved boxes cover this pixel's shadow.
    vec2 q = fragCoord - vec2(1.0, -1.0) * TEXT_CALM_OFFSET * cellHeight();
    vec2 top = vec2(tililixCellArea.x, tililixCellArea.y + tililixCellArea.w);
    // q in the grid, in cells, columns rightward and rows downward.
    vec2 from = vec2(q.x - top.x, top.y - q.y) / size;
    ivec2 centre = ivec2(floor(from));
    vec2 inCell = (from - vec2(centre)) * size;  // px past the centre cell's left and top
    float k = 1.0 / (sqrt(2.0) * sigma);
    // Column c's box spans [c - 2, c - 1) cells from the centre one's left, minus inCell.x.
    vec4 xa = (vec4(-2.0, -1.0, 0.0, 1.0) * size.x - inCell.x) * k;
    vec2 xb = (vec2(2.0, 3.0) * size.x - inCell.x) * k;
    vec4 ex = erf4(xa);
    vec2 ex2 = erf4(vec4(xb, 0.0, 0.0)).xy;
    float cols[5] = float[5](ex.y - ex.x, ex.z - ex.y, ex.w - ex.z, ex2.x - ex.w, ex2.y - ex2.x);
    vec4 ey = erf4((vec4(-1.0, 0.0, 1.0, 2.0) * size.y - inCell.y) * k);
    float rows[3] = float[3](ey.y - ey.x, ey.z - ey.y, ey.w - ey.z);
    float cover = 0.0;
    for (int r = 0; r < 3; ++r) {
        float run = 0.0;
        for (int c = 0; c < 5; ++c) {
            if (calmsPond(centre + ivec2(c - 2, r - 1))) {
                run += cols[c];
            }
        }
        cover += run * rows[r];
    }
    return clamp(0.25 * cover, 0.0, 1.0);
}

// The faint rays' light at pond point `pond`, in [0, 1] before their strength (see SUN_RAYS):
// two cel steps across the shafts, broken along them and flickering with the ripples.
float sunRays(vec2 pond) {
    vec2 q = pond * SUN_RAYS_SCALE / length(tabSize());
    vec2 along = normalize(SUN_RAYS_SLANT);
    float t = boilTime(SUN_RAYS_BOIL);
    float l = dot(q, along);
    float across = dot(q, vec2(-along.y, along.x)) + SUN_RAYS_SWAY * sin(cycle(0.05) + 0.04 * l);
    float n = (0.65 * boilNoise(vec2(SUN_RAYS_FREQ * across + 40.0, 3.0), t)
             + 0.35 * boilNoise(vec2(2.3 * SUN_RAYS_FREQ * across + 60.0, 7.0), t))
            / CAUSTIC_NOISE_SPREAD;
    float steps = 0.5 * smoothstep(SUN_RAYS_STEPS.x, SUN_RAYS_STEPS.x + 0.06, n)
                + 0.5 * smoothstep(SUN_RAYS_STEPS.y, SUN_RAYS_STEPS.y + 0.06, n);
    float broken = mix(0.35, 1.0, smoothstep(-0.5, 0.5,
        boilNoise(vec2(0.06 * l + 20.0, 0.03 * across + 20.0), t) / CAUSTIC_NOISE_SPREAD));
    float ripple = 0.7 + 0.3 * boilNoise(0.9 * q + 90.0, boilTime(0.5)) / CAUSTIC_NOISE_SPREAD;
    return steps * broken * ripple;
}

// The beams' direction across them on the screen (see SUN_RAYS), a unit vector.
vec2 sunBeamAcross() {
    return normalize(vec2(-SUN_RAYS_SLANT.y, SUN_RAYS_SLANT.x));
}

// The pane's extent across the beams, in px along sunBeamAcross(): its corners' least and most.
vec2 sunBeamSpan() {
    vec2 size = tililixPaneRect.zw * tabSize();
    vec2 across = sunBeamAcross();
    float x = size.x * across.x;
    float y = size.y * across.y;
    return vec2(min(0.0, x) + min(0.0, y), max(0.0, x) + max(0.0, y));
}

// Where pane pixel `p` lies across the beams, in bins from the pane's first: SUN_BEAM_BINS of
// them span the pane.
float sunBeamBin(vec2 p) {
    vec2 span = sunBeamSpan();
    return float(SUN_BEAM_BINS) * (dot(p, sunBeamAcross()) - span.x) / max(span.y - span.x, 1.0);
}

int lilyKeep();

// The pane's extent along the beams, in px along SUN_RAYS_SLANT: its corners' least and most.
vec2 sunBeamLength() {
    vec2 size = tililixPaneRect.zw * tabSize();
    vec2 along = normalize(SUN_RAYS_SLANT);
    float x = size.x * along.x;
    float y = size.y * along.y;
    return vec2(min(0.0, x) + min(0.0, y), max(0.0, x) + max(0.0, y));
}

// Where pane pixel `p` lies along the beams, in eighths of the pane's length along them.
float sunBeamEighth(vec2 p) {
    vec2 span = sunBeamLength();
    return 8.0 * (dot(p, normalize(SUN_RAYS_SLANT)) - span.x) / max(span.y - span.x, 1.0);
}

// Buffer A's beam texel `slot` this frame (see SUN_RAYS): band `slot` modulo 16, its eighths
// 0 to 3 in the first 16 texels and 4 to 7 in the next, each channel easing toward how dense
// the text is in that stretch of the band (SUN_BEAM_SPARSE of it nothing, SUN_BEAM_DENSE
// whole), by the frame's time over SUN_BEAM_FADE. The band is read on three lines along it,
// every text cell height.
vec4 sunBeamSlot(int slot) {
    int bin = slot % 16;
    if (!SUN_RAYS || bin >= SUN_BEAM_BINS || slot >= 32 || tililixGridSize.x <= 0) {
        return vec4(0.0);
    }
    int first = slot >= 16 ? 4 : 0;
    vec2 size = tililixPaneRect.zw * tabSize();
    vec2 along = normalize(SUN_RAYS_SLANT);
    vec2 span = sunBeamSpan();
    float binPx = (span.y - span.x) / float(SUN_BEAM_BINS);
    vec2 centre = 0.5 * size;
    float steps = ceil(0.5 * length(size) / cellHeight());
    vec4 text = vec4(0.0);
    vec4 seen = vec4(0.0);
    for (int k = 0; k < 3; ++k) {
        float offset = (float(bin) + 0.25 + 0.25 * float(k) - sunBeamBin(centre)) * binPx;
        vec2 start = centre + offset * sunBeamAcross();
        for (int i = -96; i <= 96 + lilyKeep(); ++i) {
            if (abs(float(i)) > steps) {
                continue;
            }
            vec2 q = start + float(i) * cellHeight() * along;
            int e = int(floor(sunBeamEighth(q))) - first;
            if (e < 0 || e > 3 || any(lessThan(q, vec2(0.0))) || any(greaterThanEqual(q, size))) {
                continue;
            }
            vec4 one = vec4(equal(ivec4(0, 1, 2, 3), ivec4(e)));
            seen += one;
            if (calmsPond(tililixCellAt(q))) {
                text += one;
            }
        }
    }
    vec4 target = smoothstep(vec4(SUN_BEAM_SPARSE), vec4(SUN_BEAM_DENSE), text / max(seen, vec4(1.0)));
    if (tililixBufferFrame.x == 0) {
        return target;
    }
    vec4 last = texelFetch(BufferA, ivec2(slot, 28), 0);
    float pace = tililixTimeDelta / SUN_BEAM_FADE;
    return last + clamp(target - last, -pace, pace);
}

// Band `bin`'s own strength, SUN_BEAM_DIM or 1 from a slow noise across the bands, so
// neighbouring beams can differ.
float sunBeamLevel(int bin) {
    return valueNoise(vec2(0.6 * float(bin) + 3.0, 7.0)) < 0.5 ? SUN_BEAM_DIM : 1.0;
}

// The beams' light at pane pixel `fragCoord`, in [0, 1] (see SUN_RAYS): a bin with text along
// it lights its neighbours too, a beam's edge is a cel step SUN_BEAM_EDGE text cell heights
// wide, and each beam's strength wanders between SUN_BEAM_DIM and 1 of SUN_RAYS_BRIGHT across
// the pane.
float sunBeams(vec2 fragCoord) {
    float f = sunBeamBin(fragCoord) - 0.5;
    int b = int(floor(f));
    // Along the beam: the eighths' text eased smoothly from one eighth's middle to the next.
    float s = clamp(sunBeamEighth(fragCoord) - 0.5, 0.0, 7.0);
    int e = min(int(floor(s)), 6);
    float u = smoothstep(0.0, 1.0, s - float(e));
    float profile[4];
    float whole[4];
    for (int i = 0; i < 4; ++i) {
        int at = clamp(b - 1 + i, 0, SUN_BEAM_BINS - 1);
        vec4 lo = texelFetch(BufferA, ivec2(at, 28), 0);
        vec4 hi = texelFetch(BufferA, ivec2(at + 16, 28), 0);
        float t[8] = float[8](lo.x, lo.y, lo.z, lo.w, hi.x, hi.y, hi.z, hi.w);
        profile[i] = mix(t[e], t[e + 1], u);
        vec4 m = max(lo, hi);
        whole[i] = max(max(m.x, m.y), max(m.z, m.w));
    }
    // A band lights its neighbours too; along its length it is bright by its text and keeps
    // SUN_BEAM_TAIL of its brightest elsewhere.
    float here = max(max(whole[0], whole[1]), whole[2]) * SUN_BEAM_TAIL
               + (1.0 - SUN_BEAM_TAIL) * max(max(profile[0], profile[1]), profile[2]);
    float next = max(max(whole[1], whole[2]), whole[3]) * SUN_BEAM_TAIL
               + (1.0 - SUN_BEAM_TAIL) * max(max(profile[1], profile[2]), profile[3]);
    float w = f - float(b);
    float beam = mix(here * sunBeamLevel(b), next * sunBeamLevel(b + 1),
                     smoothstep(0.5 - SUN_BEAM_EDGE, 0.5 + SUN_BEAM_EDGE, w));
    // Streaks within the beams, two cel steps of a noise SUN_BEAM_STREAKS to a band, so a beam
    // is a bundle of rays rather than a flat band; they scale with the pane as the bands do.
    float n = boilNoise(vec2(SUN_BEAM_STREAKS * f + 13.0, 2.0), boilTime(SUN_RAYS_BOIL)) / CAUSTIC_NOISE_SPREAD;
    float streaks = 0.5 * smoothstep(-0.25, -0.15, n) + 0.5 * smoothstep(0.2, 0.3, n);
    return SUN_RAYS_BRIGHT * beam * mix(SUN_BEAM_STREAK_LOW, 1.0, streaks);
}

// A 4 x 4 Bayer matrix: its 16 thresholds in reading order.
const float BAYER[16] = float[16](0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0,
                                  3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);

// An ordered-dither offset in (-0.5, 0.5) at pixel `fragCoord`: without it the pond's gentle
// gradients would band in 8-bit storage.
float bayer(vec2 fragCoord) {
    ivec2 p = ivec2(fragCoord) & 3;
    return (BAYER[4 * p.y + p.x] + 0.5) / 16.0 - 0.5;
}

// ---- Lily pads ----

// A few clusters of lily pads float on the surface, moored: each pad keeps its spot on the
// pond and only rides the waves a little and turns a few degrees back and forth, slowly. Some
// carry a water lily. They lie on the water over everything under it (the koi pass under
// them), cast a soft shadow on the floor as a koi at the surface does, and sit in a faint
// bright meniscus; the theme's layers veil them as they do the water, a little less. Where
// text lies over a pad, the pad fades out whole, slowly, and comes back once the text has
// gone (see bufferA()).
//
// Where they float: a lattice of candidate clusters LILY_SPACING text cell heights apart on
// the pond plane (see pondPoint()), each jittered LILY_JITTER of the spacing. A candidate
// floats only near the tab's edges, its centre within LILY_EDGE_BAND text cell heights of one
// and at least LILY_INSET of its first pad's radius inside, so the middle stays open for the
// koi and the text; and only if its rank (nested as the koi's are, see koiRank(); halved in
// the corners, which the clusters favour) is under the tab's threshold: LILY_DENSITY clusters
// per 1000 square text cell heights of tab, at least LILY_MIN_COUNT, over the candidates the
// edges hold. The lowest-ranked candidate that fits floats whatever its rank, so a small tab
// still gets one. A cluster whose home lies nearer a lower-ranked one beside it than
// LILY_CROWDING of their reaches' sum gives way. The homes and the ranks lie on the pond, and
// the threshold depends only on the tab's size in text cells, so a resize only turns clusters
// on or off (fading them, see bufferA()), and never moves one that stays.
//
// Text hides the clusters it lies over (see LILY_TEXT_MARGIN), and a busy screen hides most:
// the screen then shows hardly more pads than a sparser pond would. With LILY_STAND_IN, a
// cluster hidden whole by the text lets the candidates of the lattice cells round it float in
// its stead where the text leaves them room, each only if no shown cluster nor a lower-ranked
// stand-in crowds it, and only while the hidden one stays hidden (it comes back once they have
// faded out). A clear screen keeps the plain layout.
const bool LILY_ON = true;  // off: no lily pads, and buffer A keeps none
const bool LILY_STAND_IN = true;
const float LILY_SPACING = 11.0;
const float LILY_JITTER = 0.5;
const float LILY_EDGE_BAND = 16.0;
const float LILY_INSET = 0.3;
const float LILY_DENSITY = 2.2;
const float LILY_MIN_COUNT = 1.0;
const float LILY_CROWDING = 0.55;
// A cluster holds 1 to 4 pads, the first lying lowest, laid out one of three ways: a fan round
// the first, a chain each off the one before, or loosely round the first, barely touching.
// The fan's spread, the chain's bends, the overlaps, which pad is the largest and every pad's
// turn are the cluster's own. The largest pad's radius lies in LILY_RADIUS (text cell
// heights), the others LILY_SMALLER of it, at random in the range; no pad's centre lies
// farther than LILY_CLUSTER_REACH text cell heights from the cluster's home.
const vec2 LILY_RADIUS = vec2(1.8, 2.8);
const vec2 LILY_SMALLER = vec2(0.45, 0.85);
const float LILY_CLUSTER_REACH = 5.0;
// A pad's outline: a circle whose radius wanders LILY_RIM_WOBBLE either way round the rim,
// less a slit LILY_NOTCH radians either side of its axis, whose apex lies LILY_NOTCH_APEX of
// the radius past the centre, so the two lobes nearly meet in the middle.
const float LILY_RIM_WOBBLE = 0.05;
const float LILY_NOTCH = 0.09;
const float LILY_NOTCH_APEX = 0.06;
// The moorings: a pad drifts LILY_SWAY of the waves' offset under it (see surfaceWaves()),
// and turns LILY_TURN_DEGREES either way, about once in 1 / LILY_TURN_RATE seconds.
const float LILY_SWAY = 0.3;
const float LILY_TURN_DEGREES = 4.0;
const float LILY_TURN_RATE = 1.0 / 30.0;
// One cluster in LILY_FLOWER_SHARE has a water lily on one of its pads, LILY_FLOWER_SIZE text
// cell heights round (at random in the range); one lily in LILY_PINK_SHARE is a bright pink,
// the rest, rare, white.
const float LILY_FLOWER_SHARE = 0.6;
const vec2 LILY_FLOWER_SIZE = vec2(0.95, 1.2);
const float LILY_PINK_SHARE = 0.9;
// The pads' colours, OKLCH (lightness, chroma, hue in degrees), after an illustration of
// lotus leaves seen from above: a bright yellow-green, each pad a mix of it and a slightly
// deeper green, its hue turned up to LILY_LEAF_HUE_JITTER degrees either way; a thin rim
// LILY_RIM_WIDTH of the radius wide in a darker green; up to dozens of fine veins (LILY_VEIN_COUNT,
// LILY_VEIN_SHARE of the way to a deeper green, LILY_VEIN_COLOUR, faded out wherever
// they would lie closer than LILY_VEIN_MIN_GAP screen px, so they never moire); and a lighter
// glow, LILY_GLOW brighter at the middle, where they meet. Where a pad lies under another,
// in the upper one's outline moved LILY_UNDER_OFFSET text cell heights down and to the left,
// it turns LILY_UNDER of the way to a shaded green, LILY_SILHOUETTE, so the upper pads stand
// out; and one pad in LILY_SUBMERGED_SHARE, never a cluster's top one nor one with a lily,
// lies a little under water, LILY_UNDER of the way to that shade whole. The lily keeps the
// palette's pink.
const vec3 LILY_LEAF_BRIGHT = vec3(0.74, 0.135, 132.0);
const vec3 LILY_LEAF_DEEP = vec3(0.62, 0.12, 142.0);
const float LILY_LEAF_HUE_JITTER = 4.0;
const vec3 LILY_RIM_COLOUR = vec3(0.50, 0.12, 146.0);
const float LILY_RIM_WIDTH = 0.04;
const int LILY_VEIN_COUNT = 28;
const int LILY_VEIN_FEWEST = 5;
const vec3 LILY_VEIN_COLOUR = vec3(0.48, 0.11, 140.0);
const float LILY_VEIN_SHARE = 0.6;
const float LILY_VEIN_MIN_GAP = 2.5;
const float LILY_GLOW = 0.07;
const vec3 LILY_SILHOUETTE = vec3(0.50, 0.10, 145.0);
const float LILY_UNDER = 0.6;
const float LILY_UNDER_OFFSET = 0.3;
const float LILY_SUBMERGED_SHARE = 0.2;
const vec3 LILY_PINK = vec3(231.0, 122.0, 177.0);
// The light: from the upper right and high, as the shadows have it (see SHADOW_OFFSET), in pond
// axes (right, ahead, up); normalised where used.
const vec3 LILY_LIGHT = vec3(0.45, 0.55, 0.7);
// The shading, nearly flat as in the illustration: a pad's crescent away from the light
// LILY_TOON_SHADE darker and a sheen arc inside its rim LILY_TOON_SHINE lighter (0: none);
// every band edge, the lilies' too, ramped over LILY_TOON_EDGE screen px either side.
const float LILY_TOON_SHADE = 0.05;
const float LILY_TOON_SHINE = 0.0;
const float LILY_TOON_EDGE = 0.75;
// How much the theme's layers veil the pads (see themed()): 0 leaves their own colours, 1 lays
// the layers over them as over the water.
const float LILY_FOG = 0.5;
// The same for the flowers, less, so their pink stays bright.
const float LILY_FLOWER_FOG = 0.25;
// The share of the floor's light a pad's shadow takes. It lies as a koi's at the surface does
// (KOI_SHADOW_REACH times the shadow model's offset and softness), and only darkens the
// floor: the caustic light lies over it, as over a koi's.
const float LILY_SHADOW = 0.5;
// The meniscus round each pad: a band of light LILY_MENISCUS_WIDTH text cell heights wide, as
// bright as LILY_MENISCUS of the caustic light's cap.
const float LILY_MENISCUS = 0.3;
const float LILY_MENISCUS_WIDTH = 0.12;
// The fade under the text: a pad over which any cell calms the pond (see calmsPond()), its
// outline grown by LILY_TEXT_MARGIN text cell heights, fades out over LILY_FADE_OUT seconds,
// and back in over LILY_FADE_IN once the text has gone.
const float LILY_TEXT_MARGIN = 0.5;
const float LILY_FADE_OUT = 3.0;
const float LILY_FADE_IN = 5.0;

// 0, unknown to the compiler: loops over large functions add it to their bound so that they
// are not unrolled, which would make the shader slow to compile.
int lilyKeep() {
    return int(min(tililixTabTime, 0.0));
}

// A candidate cluster (see LILY_SPACING); lilyPadAtRest() gives its pads.
struct LilyCluster {
    uint id;
    vec2 home;     // pond px
    int count;     // its pads, 1 to 4
    float reach;   // how far its pads may reach from its home, pond px
    int flower;    // the pad carrying a lily, -1 for none
};

uint lilyId(ivec2 cell) {
    return mixBits(uint(cell.x) * 1597334677u ^ uint(cell.y) * 3812015801u ^ 0x5bd1e995u);
}

// The cluster of candidate `cell` (see LILY_SPACING). Its reach is a bound over the pads it
// could hold (see lilyPadAtRest()), so it needs none of them worked out.
LilyCluster lilyCluster(ivec2 cell) {
    float unit = pondUnit();
    LilyCluster c;
    c.id = lilyId(cell);
    c.home = (vec2(cell) + 0.5 + LILY_JITTER * (vec2(random(c.id + 1u), random(c.id + 2u)) - 0.5))
           * LILY_SPACING * unit;
    float n = random(c.id + 3u);
    c.count = n < 0.06 ? 1 : n < 0.3 ? 2 : n < 0.65 ? 3 : 4;
    c.reach = (LILY_CLUSTER_REACH + LILY_RADIUS.y) * unit * (1.0 + LILY_RIM_WOBBLE);
    c.flower = random(c.id + 6u) < LILY_FLOWER_SHARE ? int(float(c.count) * random(c.id + 7u)) : -1;
    return c;
}

// Pad `i` of cluster `c` at rest: its centre and radius (pond px), the direction its notch
// points (radians) and its seed (see LILY_RADIUS for the layouts). Each pad's place depends
// on those before it, so they are laid out in turn up to `i`.
void lilyPadAtRest(LilyCluster c, int i, out vec2 centre, out float radius, out float angle,
                   out uint seed) {
    float unit = pondUnit();
    int largest = int(float(c.count) * random(c.id + 8u));
    int arrangement = int(3.0 * random(c.id + 9u));  // 0 a fan, 1 a chain, 2 loose
    float way = random(c.id + 5u) < 0.5 ? -1.0 : 1.0;
    float spread = mix(0.8, 2.4, random(c.id + 10u));  // the fan's step, radians
    float heading = TAU * random(c.id + 4u);
    float firstRadius = 0.0;
    vec2 last = c.home;
    float lastRadius = 0.0;
    centre = c.home;
    radius = 0.0;
    seed = 0u;
    for (int j = 0; j <= i; ++j) {
        seed = mixBits(c.id + 16u * uint(j + 1));
        radius = unit * mix(LILY_RADIUS.x, LILY_RADIUS.y, random(seed))
               * (j == largest ? 1.0 : mix(LILY_SMALLER.x, LILY_SMALLER.y, random(seed + 4u)));
        if (j == 0) {
            firstRadius = radius;
        } else {
            float jitter = random(seed + 1u) - 0.5;
            float overlap = random(seed + 2u);
            vec2 from = c.home;
            float fromRadius = firstRadius;
            float a = heading + way * spread * float(j - 1) + 0.5 * jitter;
            float apart = mix(0.55, 0.95, overlap);
            if (arrangement == 1) {
                heading += way * mix(0.3, 1.0, random(seed + 5u));
                a = heading + 0.5 * jitter;
                from = last;
                fromRadius = lastRadius;
            } else if (arrangement == 2) {
                a = heading + TAU * (float(j - 1) / 3.0 + 0.3 * jitter);
                apart = mix(0.9, 1.3, overlap);
            }
            vec2 off = from - c.home + (fromRadius + radius) * apart * vec2(cos(a), sin(a));
            centre = c.home + off * min(1.0, LILY_CLUSTER_REACH * unit / max(length(off), 1e-3));
        }
        last = centre;
        lastRadius = radius;
    }
    angle = TAU * random(seed + 3u);
}

// Whether cluster `c` lies near an edge of this tab and inside it (see LILY_EDGE_BAND), and its
// rank's factor in `cornered`: 0.5 near two edges, 1 near one.
bool lilyFits(LilyCluster c, out float cornered) {
    float band = LILY_EDGE_BAND * pondUnit();
    vec2 t = tabPixelOf(c.home);
    vec2 near = min(t, tabSize() - t);  // to the nearer side and the nearer top or bottom
    cornered = all(lessThan(near, vec2(band))) ? 0.5 : 1.0;
    return all(greaterThanEqual(near, vec2(LILY_INSET * LILY_RADIUS.x * pondUnit()))) && min(near.x, near.y) < band;
}

// Whether candidate `cell` fits on this tab (see lilyFits()); its cluster in `c` and its rank
// in `rank`.
bool lilyRoomy(ivec2 cell, out LilyCluster c, out float rank) {
    c = lilyCluster(cell);
    float cornered;
    rank = 1.0;
    if (!lilyFits(c, cornered)) {
        return false;
    }
    rank = cornered * koiRank(cell, lilyId(cell) ^ 0x68e31da4u);
    return true;
}

// The rank under which candidates float on this tab, from its size alone (see LILY_DENSITY):
// the clusters wanted over the candidates the edge band holds.
float lilyThreshold() {
    float unit = pondUnit();
    vec2 size = vec2(tabSize().x, pondPoint(tabSize()).y - pondPoint(vec2(0.0)).y) / unit;
    vec2 inner = max(size - 2.0 * LILY_EDGE_BAND, 0.0);
    float candidates = (size.x * size.y - inner.x * inner.y) / (LILY_SPACING * LILY_SPACING);
    float wanted = max(LILY_MIN_COUNT, LILY_DENSITY * size.x * size.y / 1000.0);
    return wanted / max(candidates, 1e-3);
}

// The lattice cell at the bottom-left corner of the pond the tab shows, less one: buffer A
// holds the LILY_SLOTS cells from there (see lilyTexel()), enough for a 4K tab at 14 px cells
// (the pond the tilted camera shows is half as wide again at the top as at the bottom).
const ivec2 LILY_SLOTS = ivec2(42, 21);
ivec2 lilyBase() {
    vec2 low = vec2(pondPoint(vec2(0.0, tabSize().y)).x, pondPoint(vec2(0.0)).y);
    return ivec2(floor(low / (LILY_SPACING * pondUnit()))) - 1;
}

// `v` modulo LILY_SLOTS on each axis, never negative (GLSL leaves % of a negative undefined).
ivec2 lilyWrap(ivec2 v) {
    return v - LILY_SLOTS * ivec2(floor(vec2(v) / vec2(LILY_SLOTS)));
}

// The texel of buffer A holding lattice cell `cell`: its slot in LILY_SLOTS, read in rows of
// 32 texels (the first 28 rows).
ivec2 lilyTexel(ivec2 cell) {
    ivec2 slot = lilyWrap(cell);
    int index = slot.y * LILY_SLOTS.x + slot.x;
    return ivec2(index % 32, index / 32);
}

// Whether fitting candidate `cell` (cluster `c`, rank `rank`) floats on this tab, under
// `threshold`: by rank unless a lower-ranked neighbour floating by rank would touch it; above
// it only as the tab's lowest-ranked fitting candidate, which takes scanning the tab's
// candidates (done only for tabs of up to 12 x 12 of them, which always want a cluster or
// more by LILY_DENSITY anyway).
bool lilyFloats(ivec2 cell, LilyCluster c, float rank, float threshold) {
    LilyCluster other;
    float otherRank;
    if (rank < threshold) {
        for (int n = 0; n < 9 + lilyKeep(); ++n) {
            ivec2 next = cell + ivec2(n % 3 - 1, n / 3 - 1);
            if (n != 4 && lilyRoomy(next, other, otherRank) && otherRank < rank
                && otherRank < threshold && distance(other.home, c.home) < LILY_CROWDING * (other.reach + c.reach)) {
                return false;
            }
        }
        return true;
    }
    float unit = pondUnit();
    ivec2 base = lilyBase();
    ivec2 top = ivec2(floor(pondPoint(tabSize()) / (LILY_SPACING * unit))) + 1;
    if (any(greaterThan(top - base, ivec2(11)))) {
        return false;
    }
    for (int n = 0; n < 144 + lilyKeep(); ++n) {
        ivec2 next = base + ivec2(n % 12, n / 12);
        if (next.y > top.y) {
            break;
        }
        if (next.x <= top.x && next != cell && lilyRoomy(next, other, otherRank) && otherRank < rank) {
            return false;
        }
    }
    return true;
}

// Whether text lies over the pad at `centre` of radius `radius` (pond px) in this pane: any
// cell that calms the pond (see calmsPond()) with its centre in the pad's circle as the screen
// shows it, grown by LILY_TEXT_MARGIN. Cells of other panes are not seen, so a pad lying across
// two panes fades in each as its own text has it.
bool lilyUnderText(vec2 centre, float radius) {
    vec2 origin = paneOrigin();
    float x0 = tabPixelOf(centre - vec2(radius, 0.0)).x;
    float x1 = tabPixelOf(centre + vec2(radius, 0.0)).x;
    float y0 = tabPixelOf(centre - vec2(0.0, radius)).y;
    float y1 = tabPixelOf(centre + vec2(0.0, radius)).y;
    float margin = LILY_TEXT_MARGIN * cellHeight();
    vec2 middle = 0.5 * vec2(x0 + x1, y0 + y1) - origin;
    vec2 halfSize = 0.5 * vec2(x1 - x0, y1 - y0) + margin;
    ivec2 first = max(tililixCellAt(middle + vec2(-halfSize.x, halfSize.y)), ivec2(0));
    ivec2 last = min(tililixCellAt(middle + vec2(halfSize.x, -halfSize.y)), tililixGridSize - 1);
    for (int j = 0; j < 24 + lilyKeep(); ++j) {
        int row = first.y + j;
        if (row > last.y) {
            break;
        }
        for (int i = 0; i < 48 + lilyKeep(); ++i) {
            ivec2 cell = ivec2(first.x + i, row);
            if (cell.x > last.x) {
                break;
            }
            vec4 rect = tililixCellRect(cell);
            vec2 off = (rect.xy + 0.5 * rect.zw - middle) / halfSize;
            if (dot(off, off) <= 1.0 && calmsPond(cell)) {
                return true;
            }
        }
    }
    return false;
}

// The presence buffer A held last frame for candidate `cell`'s cluster, its pads' greatest;
// 0 for a cell outside the slots or on the buffer's first frame.
float lilyShown(ivec2 cell) {
    ivec2 slot = cell - lilyBase();
    if (tililixBufferFrame.x == 0 || any(lessThan(slot, ivec2(0))) || any(greaterThanEqual(slot, LILY_SLOTS))) {
        return 0.0;
    }
    vec4 fade = texelFetch(BufferA, lilyTexel(cell), 0);
    return max(max(fade.x, fade.y), max(fade.z, fade.w));
}

// Whether any pad of cluster `c` lies clear of the text.
bool lilyClear(LilyCluster c) {
    for (int i = 0; i < 4 + lilyKeep(); ++i) {
        vec2 centre;
        float radius;
        float angle;
        uint seed;
        lilyPadAtRest(c, i, centre, radius, angle, seed);
        if (i < c.count && !lilyUnderText(centre, radius)) {
            return true;
        }
    }
    return false;
}

// Whether candidate `cell` (cluster `c`, rank `rank`), floating or not, has a neighbour that
// would overlap it (nearer than LILY_CROWDING of their reaches' sum) in one of the ways
// `want` names: 0 a cluster floating by rank that is shown or has a pad clear of the text, or
// one showing that ranks under `rank`, so a stand-in gives way; 1 a showing one that does not
// float by rank, so a cluster floating by rank waits for it to fade. With `hidden` it tells
// whether a cluster floating by rank in the 3 x 3 cells round it, near or not, is hidden whole
// by the text, which a stand-in needs.
bool lilyCrowdedBy(ivec2 cell, LilyCluster c, float rank, float threshold, int want, out bool hidden) {
    hidden = false;
    LilyCluster other;
    float otherRank;
    for (int n = 0; n < 9 + lilyKeep(); ++n) {
        ivec2 next = cell + ivec2(n % 3 - 1, n / 3 - 1);
        if (n == 4 || !lilyRoomy(next, other, otherRank)) {
            continue;
        }
        bool near = distance(other.home, c.home) < LILY_CROWDING * (other.reach + c.reach);
        float shown = lilyShown(next);
        if (want == 1) {
            if (near && shown > 0.0 && !lilyFloats(next, other, otherRank, threshold)) {
                return true;
            }
        } else if (lilyFloats(next, other, otherRank, threshold)) {
            if (shown > 0.0 || lilyClear(other)) {
                if (near) {
                    return true;
                }
            } else {
                hidden = true;
            }
        } else if (near && shown > 0.0 && otherRank < rank) {
            return true;
        }
    }
    return false;
}

// ---- Buffer A ----

// Buffer A's press slot `slot` this frame (see POKE_ON): row 30 the rings' history, row 29
// the pulls'. A new press (its moment differs from the newest kept) shifts a row by one,
// dropping its oldest; the pulls' row only once its oldest has let go whole. On the buffer's
// first frame the press shown, however old, is kept as the newest, so it is not taken for new.
vec4 clickSlot(ivec2 slot) {
    bool rings = slot.y == 30;
    if (!POKE_ON || !LAYERS_ON || slot.x >= (rings ? CLICK_SLOTS : POKE_SLOTS)) {
        return vec4(0.0);
    }
    vec4 now = clickNow();
    if (tililixBufferFrame.x == 0) {
        return slot.x == 0 ? now : vec4(0.0);
    }
    vec4 kept = texelFetch(BufferA, slot, 0);
    vec4 newest = texelFetch(BufferA, ivec2(0, 30), 0);
    float apart = sinceTab(now.z, 0.0) - sinceTab(newest.z, 0.0);
    if (now.w <= 0.0 || (newest.w > 0.0 && abs(apart) < 0.01)) {
        return kept;
    }
    if (!rings && POKE_SLOTS > 1) {
        // The oldest lets go POKE_FALL after the next newer poke or at its own end.
        vec4 oldest = texelFetch(BufferA, ivec2(POKE_SLOTS - 1, 29), 0);
        float age = sinceTab(oldest.z, 0.0);
        float end = min(POKE_RISE + POKE_HOLD + POKE_FALL,
                        age - sinceTab(texelFetch(BufferA, ivec2(POKE_SLOTS - 2, 29), 0).z, 0.0) + POKE_FALL);
        if (oldest.w > 0.0 && age >= 0.0 && age < end + KOI_RING_LIFE) {
            return kept;
        }
    }
    return slot.x == 0 ? now : texelFetch(BufferA, slot - ivec2(1, 0), 0);
}

// ---- Buffer B: the seeds and the koi ----

// Buffer B holds this frame's caustic seeds (rows 0 to 64, see causticSeedSlot()) and its
// swimming koi, both worked out once for the whole pane instead of at every pixel. Koi j, the
// j-th of the tab in koiScan()'s order, has its pose (see koiField()) in texels 0 to 6 of
// koiTexel(j, 0) on; texel (1, 64) says how many there are. It runs after buffer A, so the koi
// follow this frame's pokes. A tab with more than KOI_SLOTS koi loses the rest.
const int KOI_SLOTS = 128;
const int KOI_ROW = 65;  // the koi's first row, eight to a row

// Where texel `field` of koi `j` lies in buffer B.
ivec2 koiTexel(int j, int field) {
    return ivec2(8 * (j % 8) + field, KOI_ROW + j / 8);
}

// Texel `field` of koi `k`, whose home is lattice cell `cell`.
vec4 koiField(Koi k, ivec2 cell, int field) {
    if (field == 0) {
        return vec4(k.position, k.ahead);
    }
    if (field == 1) {
        return vec4(k.scale, k.depth, k.shown, k.pattern);
    }
    if (field == 2) {
        return vec4(k.beat, k.swim, k.turn, k.spread);
    }
    if (field == 3) {
        return k.pectoral;
    }
    if (field == 4) {
        return vec4(k.dorsal, k.ripple, k.speed, k.surface);
    }
    if (field == 5) {
        return vec4(k.ground, float(cell.x));
    }
    return vec4(k.patches, float(cell.y));
}

// Koi `j` of buffer B, whose first two texels `t0` and `t1` are read already.
Koi koiLoad(int j, vec4 t0, vec4 t1) {
    vec4 t2 = texelFetch(BufferB, koiTexel(j, 2), 0);
    vec4 t4 = texelFetch(BufferB, koiTexel(j, 4), 0);
    Koi k;
    k.position = t0.xy;
    k.ahead = t0.zw;
    k.scale = t1.x;
    k.depth = t1.y;
    k.shown = t1.z;
    k.pattern = t1.w;
    k.beat = t2.x;
    k.swim = t2.y;
    k.turn = t2.z;
    k.spread = t2.w;
    k.pectoral = texelFetch(BufferB, koiTexel(j, 3), 0);
    k.dorsal = t4.x;
    k.ripple = t4.y;
    k.speed = t4.z;
    k.surface = t4.w;
    k.ground = texelFetch(BufferB, koiTexel(j, 5), 0).rgb;
    k.patches = texelFetch(BufferB, koiTexel(j, 6), 0).rgb;
    return k;
}

// Texel `field` of the `j`-th swimming koi, or with `j` -1 how many swim (see KOI_SLOTS).
vec4 koiSlot(int j, int field) {
    bool counting = j < 0;
    if (!KOI_ON || !LAYERS_ON) {
        return vec4(0.0);
    }
    loadPokes();
    ivec2 first;
    ivec2 last;
    koiScan(first, last);
    float threshold = koiThreshold();
    int skip = koiSkip(threshold);
    int found = 0;
    for (int y = first.y; y <= last.y; ++y) {
        for (int x = first.x; x <= last.x; ++x) {
            ivec2 cell = ivec2(x, y);
            uint id;
            vec2 home;
            float roam;
            if (!koiSwims(cell, threshold, skip, id, home, roam)) {
                continue;
            }
            if (counting || found < j) {
                ++found;
                continue;
            }
            return koiField(koiAt(id, home, roam, 0.0), cell, field);
        }
    }
    return counting ? vec4(float(min(found, KOI_SLOTS)), 0.0, 0.0, 0.0) : vec4(0.0);
}

vec4 bufferB(vec2 fragCoord) {
    ivec2 slot = ivec2(fragCoord);
    if (slot.y < CAUSTIC_SEED_SIDE) {
        return causticSeedSlot(slot);
    }
    if (slot.y == CAUSTIC_SEED_SIDE) {
        return slot.x == 0 ? vec4(causticSeedsFrom(), 0.0, 0.0) : slot.x == 1 ? koiSlot(-1, 0) : vec4(0.0);
    }
    int field = slot.x % 8;
    return field < 7 ? koiSlot(8 * (slot.y - KOI_ROW) + slot.x / 8, field) : vec4(0.0);
}

// Keeps each lily pad's fade under the text from frame to frame, the recent clicks, and works
// out the koi's surface rings once a frame: the top row's first KOI_RING_SLOTS texels are the
// rings (see koiRingSlot()), rows 30 and 29 the clicks (see clickSlot()); the koi themselves
// need no memory (see koiAt()). In the first 28 rows, a texel is a candidate lily cluster, the
// lattice cell it holds taken modulo LILY_SLOTS (see lilyTexel()), and its four channels its
// pads' presence, 0 gone to 1 whole. Each frame every channel moves toward its target (1 for
// a pad of a floating cluster or a stand-in, see LILY_STAND_IN, with no text over it, 0
// otherwise) by at most the frame's time over LILY_FADE_OUT going out, LILY_FADE_IN
// coming in, so a pad fades as a whole and never faster; background() eases it. On the
// buffer's first frame the targets are taken as they are, so the pane opens without a fade.
vec4 bufferA(vec2 fragCoord) {
    ivec2 slot = ivec2(fragCoord);
    loadPokes();
    if (slot.y == 31) {
        return slot.x < KOI_RING_SLOTS ? koiRingSlot(slot.x) : vec4(0.0);
    }
    if (slot.y == 30 || slot.y == 29) {
        return clickSlot(slot);
    }
    if (slot.y == 28) {
        return sunBeamSlot(slot.x);
    }
    int index = slot.y * 32 + slot.x;
    if (!LILY_ON || !LAYERS_ON || index >= LILY_SLOTS.x * LILY_SLOTS.y) {
        return vec4(0.0);
    }
    ivec2 base = lilyBase();
    ivec2 cell = base + lilyWrap(ivec2(index % LILY_SLOTS.x, index / LILY_SLOTS.x) - base);
    float target[4] = float[4](0.0, 0.0, 0.0, 0.0);
    LilyCluster c;
    float rank;
    float threshold = lilyThreshold();
    bool floats = false;
    if (lilyRoomy(cell, c, rank)) {
        bool hidden;
        if (lilyFloats(cell, c, rank, threshold)) {
            // It waits for a stand-in beside it to fade out first (see LILY_STAND_IN).
            floats = !LILY_STAND_IN || !lilyCrowdedBy(cell, c, rank, threshold, 1, hidden);
        } else if (LILY_STAND_IN && tililixBufferFrame.x > 0) {
            floats = !lilyCrowdedBy(cell, c, rank, threshold, 0, hidden) && hidden;
        }
    }
    if (floats) {
        for (int i = 0; i < 4 + lilyKeep(); ++i) {
            vec2 centre;
            float radius;
            float angle;
            uint seed;
            lilyPadAtRest(c, i, centre, radius, angle, seed);
            if (i < c.count && !lilyUnderText(centre, radius)) {
                target[i] = 1.0;
            }
        }
    }
    vec4 goal = vec4(target[0], target[1], target[2], target[3]);
    if (tililixBufferFrame.x == 0) {
        return goal;
    }
    vec4 last = texelFetch(BufferA, slot, 0);
    vec4 pace = tililixTimeDelta / mix(vec4(LILY_FADE_OUT), vec4(LILY_FADE_IN), step(last, goal));
    return last + clamp(goal - last, -pace, pace);
}

// OKLab of OKLCH lightness `l`, chroma `c` and hue `h` (degrees).
vec3 oklch(float l, float c, float h) {
    return vec3(l, c * cos(radians(h)), c * sin(radians(h)));
}

// OKLab of sRGB bytes `rgb` (see LILY_PINK).
vec3 paletteLab(vec3 rgb) {
    return oklabFromLinear(toLinear(rgb / 255.0));
}

// Inigo Quilez's vesica: the lens where two circles of radius `r`, centred `d` either side of
// the y axis, overlap, pointed at (0, +-sqrt(r^2 - d^2)); the exact distance from `p`.
float vesica(vec2 p, float r, float d) {
    p = abs(p);
    float b = sqrt(r * r - d * d);
    return (p.y - b) * d > p.x * b ? length(p - vec2(0.0, b)) : length(p - vec2(-d, 0.0)) - r;
}

// A pad's outline at `q`, in its own frame (its radii, the notch along +y), for pad seed `s`:
// the signed distance, in radii, negative inside (see LILY_RIM_WOBBLE), and in `rim` the
// circle's alone, without the slit. The slit's lobe tips are rounded by a smooth maximum.
float lilyShape(vec2 q, uint s, out float rim) {
    float r = length(q);
    vec2 seed = 8.0 + 32.0 * vec2(random(s + 6u), random(s + 7u));
    rim = r - 1.0 - LILY_RIM_WOBBLE * (2.0 * valueNoise(1.6 * q / max(r, 1e-4) + seed) - 1.0);
    vec2 v = q - vec2(0.0, LILY_NOTCH_APEX);
    v.x = abs(v.x);
    vec2 side = vec2(sin(LILY_NOTCH), cos(LILY_NOTCH));  // the slit's right wall
    float slit = dot(v, side) > 0.0 ? v.x * side.y - v.y * side.x : length(v);
    return -smoothMin(-rim, slit, 0.06);
}

// A flat band's cover where its signed distance (negative inside) is `sd`, ramped over
// LILY_TOON_EDGE of `px` either side: a crisp edge that never aliases.
float lilyBand(float sd, float px) {
    float w = LILY_TOON_EDGE * px;
    return 1.0 - smoothstep(-w, w, sd);
}

// The pad of seed `s` at pond point `p`, centred at `centre`, its notch pointing along unit
// `ahead`, `radius` pond px, its outline ramped over `edge` pond px: its cover and its signed
// distance `sd` (pond px) and the meniscus's `wet` (pond px), and with `coloured` its colour
// (OKLab) in `lab`. Drawn nearly flat, after the illustration (see LILY_LEAF_BRIGHT): its own
// green, fine darker veins from its middle to its rim with a lighter glow where they meet, a
// thin darker rim, and a faint crescent of shade on the side away from the light so it reads
// on the water. All of it lies in the pad's own frame, so it turns with it. A `submergedIn`
// pad takes the dark silhouette's colour (see LILY_SUBMERGED_SHARE).
float lilyPad(vec2 p, vec2 centre, vec2 ahead, float radius, uint s, float edge, bool coloured,
              bool submergedIn, out vec3 lab, out float sd, out float wet) {
    COST(1);
    vec2 right = vec2(ahead.y, -ahead.x);
    vec2 d = p - centre;
    vec2 q = vec2(dot(d, right), dot(d, ahead)) / radius;
    float rim;
    sd = lilyShape(q, s, rim) * radius;
    // The meniscus's distance: the outline's, but far inside the slit, whose narrow water would
    // otherwise light up between its two walls.
    wet = sd + 4.0 * max(-rim * radius, 0.0);
    float cover = clamp(0.5 - sd / edge, 0.0, 1.0);
    lab = vec3(0.0);
    if (!coloured || cover <= 0.0) {
        return cover;
    }
    float r = length(q);
    float inside = -sd / radius;  // radii in from the rim
    float px = edge / radius;     // a screen pixel's reach, in radii
    vec3 leaf = mix(LILY_LEAF_BRIGHT, LILY_LEAF_DEEP, pow(random(s + 8u), 1.5));
    leaf.z += LILY_LEAF_HUE_JITTER * (2.0 * random(s + 14u) - 1.0);
    lab = oklch(leaf.x, leaf.y, leaf.z);
    float submerged = submergedIn ? LILY_UNDER : 0.0;
    // The veins: radial lines about a pixel (a block) wide, from near the middle to the rim,
    // each wandering a little; up to LILY_VEIN_COUNT, as many as leave twice LILY_VEIN_MIN_GAP
    // px between two at the rim, so a pad a few blocks wide still shows a few; nearer the
    // middle, where they would lie closer than LILY_VEIN_MIN_GAP, they fade out instead of
    // crowding.
    float angle = atan(q.x, q.y) + 0.04 * sin(5.0 * r + TAU * random(s + 9u));
    int veins = clamp(int(TAU / (2.0 * LILY_VEIN_MIN_GAP * px)), LILY_VEIN_FEWEST, LILY_VEIN_COUNT);
    float veinStep = TAU / float(veins);
    float gap = veinStep * r / px;                        // screen px between two veins here
    float off = abs(fract(angle / veinStep + 0.5) - 0.5) * gap;  // screen px from the nearest
    float vein = (1.0 - smoothstep(0.5, 1.0, off)) * smoothstep(LILY_VEIN_MIN_GAP, 2.0 * LILY_VEIN_MIN_GAP, gap)
               * smoothstep(0.08, 0.2, r);
    lab = mix(lab, oklch(LILY_VEIN_COLOUR.x, LILY_VEIN_COLOUR.y, LILY_VEIN_COLOUR.z), LILY_VEIN_SHARE * vein);
    lab.x += LILY_GLOW * (1.0 - smoothstep(0.0, 0.35, r));
    lab = mix(lab, oklch(LILY_SILHOUETTE.x, LILY_SILHOUETTE.y, LILY_SILHOUETTE.z), submerged);
    // The rim: thin, darker, its edge wavy as the outline is.
    lab = mix(lab, oklch(LILY_RIM_COLOUR.x, LILY_RIM_COLOUR.y, LILY_RIM_COLOUR.z),
              lilyBand(inside - LILY_RIM_WIDTH, px));
    // The faint shade away from the light, and the sheen arc on its side.
    vec2 toLight = normalize(LILY_LIGHT.xy);
    toLight = vec2(dot(toLight, right), dot(toLight, ahead));
    float shade = 1.0 - lilyBand(length(q - 0.25 * toLight) - 0.93, px);
    float facing = dot(q, toLight) / max(r, 1e-4);  // 1 toward the light
    float sheen = lilyBand(abs(inside - 0.1) - 0.03, px) * lilyBand((0.8 - facing) * r, px);
    lab.x *= 1.0 - LILY_TOON_SHADE * shade;
    lab.x += LILY_TOON_SHINE * sheen;
    return cover;
}

// The water lily of seed `s` at pond point `p`, centred at `centre`, `radius` pond px, turned
// `turn` radians, pink or white: its cover, ramped over `edge` pond px, and its colour (OKLab)
// in `lab`. Seen from above and cel-shaded: three rings of eight pointed petals, each ring
// shorter than the one under it, turned half a petal and a flat shade lighter, every other
// petal of a ring over its neighbours and the ones under them a flat shade darker; each petal
// in three flat bands, deeper at the base and lighter at the tip; and a flat golden heart with
// a few bold stamen dots.
float lilyFlower(vec2 p, vec2 centre, float radius, float turn, bool pink, uint s, float edge,
                 out vec3 lab) {
    lab = vec3(0.0);
    vec2 d = (p - centre) / radius;
    float r = length(d);
    if (r > 1.1) {
        return 0.0;
    }
    COST(1);
    d = vec2(cos(turn) * d.x + sin(turn) * d.y, cos(turn) * d.y - sin(turn) * d.x);
    float px = edge / radius;
    float a = atan(d.y, d.x);
    vec3 petal = paletteLab(LILY_PINK);
    vec3 body = pink ? petal : oklch(0.93, 0.02, 100.0);
    vec3 tip = pink ? vec3(petal.x + 0.1, 0.75 * petal.yz) : oklch(0.97, 0.01, 95.0);
    vec3 base = pink ? vec3(petal.x - 0.1, 1.1 * petal.yz) : oklch(0.86, 0.05, 112.0);
    const float SECTOR = TAU / 8.0;
    vec3 colour = vec3(0.0);  // premultiplied by cover
    float cover = 0.0;
    for (int ring = 0; ring < 3; ++ring) {
        float halfLength = 0.48 * (1.0 - 0.22 * float(ring));
        float halfWidth = 0.34 * halfLength;
        float rr = 0.5 * (halfLength * halfLength / halfWidth + halfWidth);
        float phase = 0.5 * SECTOR * float(ring) + 0.15 * (random(s + 30u + uint(ring)) - 0.5);
        float k = floor((a - phase) / SECTOR + 0.5);  // the nearest petal
        float side = (a - phase) / SECTOR - k > 0.0 ? 1.0 : -1.0;
        float sdTop = 1e9;
        float sdUnder = 1e9;
        float alongTop = 0.0;
        float alongUnder = 0.0;
        for (int j = 0; j < 2; ++j) {
            float n = k + float(j) * side;
            float at = phase + n * SECTOR;
            vec2 axis = vec2(cos(at), sin(at));
            vec2 pp = vec2(dot(d, vec2(-axis.y, axis.x)), dot(d, axis) - 0.04 - halfLength);
            float sdv = vesica(pp, rr, rr - halfWidth);
            if (mod(n, 2.0) < 0.5) {
                sdTop = sdv;
                alongTop = pp.y;
            } else {
                sdUnder = sdv;
                alongUnder = pp.y;
            }
        }
        float top = lilyBand(sdTop, px);
        float along = mix(alongUnder, alongTop, top);  // from the petal's middle, outward
        float petals = lilyBand(min(sdTop, sdUnder), px);
        vec3 c = mix(base, body, lilyBand(-0.4 * halfLength - along, px));
        c = mix(c, tip, lilyBand(0.45 * halfLength - along, px));
        c.x += 0.03 * float(ring) - 0.05 * (1.0 - top);
        colour = mix(colour, c, petals);
        cover = mix(cover, 1.0, petals);
    }
    // The heart: flat gold, with five lighter stamen dots round it.
    float dots = 1e9;
    for (int n = 0; n < 5; ++n) {
        float at = TAU * (float(n) / 5.0 + random(s + 33u));
        dots = min(dots, length(d - 0.13 * vec2(cos(at), sin(at))) - 0.05);
    }
    vec3 gold = mix(oklch(0.76, 0.14, 82.0), oklch(0.90, 0.13, 98.0), lilyBand(dots, px));
    float heart = lilyBand(r - 0.2, px);
    colour = mix(colour, gold, heart);
    cover = mix(cover, 1.0, heart);
    lab = colour / max(cover, 1e-4);
    return cover;
}

// The lily pads at pond point `pond` this frame, read from buffer A for the clusters round it
// (see bufferA()): their colour (OKLab, premultiplied by cover) and cover; how much of the
// floor's light their shadows take at `shadowPoint` (the pond point whose caster lies over this
// floor point, see SHADOW_OFFSET), in `shade`; the meniscus round them, in `meniscus`; and
// the flowers' share of the cover (premultiplied, as the colour), in `blooms`.
// Each cluster composes on its own: its under-water pads first, then its floating ones in
// order, the first lowest, each floating pad casting a short flat shadow on the pads of its
// cluster under it, and a lily casting one on its own pad; the floor shadows lie on the floor
// alone, as the koi's do (see background()). `pixel` is a screen pixel's reach on the pond,
// in pond px. A cluster's pads reach at most its `reach` (about 8.2 text cell heights) from its
// home, which lies in the middle half of its lattice cell, so the 3 x 3 cells round the point
// hold every pad that can reach it, or its shadow.
vec4 lilyLayer(vec2 pond, vec2 shadowPoint, float pixel, out float shade, out float meniscus,
               out float blooms) {
    blooms = 0.0;
    shade = 0.0;
    meniscus = 0.0;
    vec3 colour = vec3(0.0);
    float cover = 0.0;
    float unit = pondUnit();
    ivec2 base = lilyBase();
    ivec2 centre = ivec2(floor(pond / (LILY_SPACING * unit)));
    float soft = KOI_SHADOW_REACH * SHADOW_SOFT * unit;  // as a koi's at the surface
    vec2 overhead = vec2(0.2 * unit);  // where a lily over its pad casts its shadow from
    vec2 padOverhead = vec2(LILY_UNDER_OFFSET * unit);  // and a pad over the pads under it
    for (int n = 0; n < 9 + lilyKeep(); ++n) {
        ivec2 cell = centre + ivec2(n % 3 - 1, n / 3 - 1);
        if (any(lessThan(cell - base, ivec2(0))) || any(greaterThanEqual(cell - base, LILY_SLOTS))) {
            continue;
        }
        vec4 fade = texelFetch(BufferA, lilyTexel(cell), 0);
        if (max(max(fade.x, fade.y), max(fade.z, fade.w)) <= 0.0) {
            continue;  // no cluster floats there: the cheap test first
        }
        LilyCluster c = lilyCluster(cell);
        float margin = c.reach + 2.0 * unit;
        if (distance(pond, c.home) > margin && distance(shadowPoint, c.home) > margin + soft) {
            continue;
        }
        // The cluster composes on its own, under-water pads first, then the floating ones in
        // order, so a pad shades only the pads of its own cluster it lies over; then it lies
        // over the clusters before it.
        vec3 clusterColour = vec3(0.0);  // premultiplied by clusterCover
        float clusterCover = 0.0;
        float clusterBlooms = 0.0;
        for (int k = 0; k < 8 + lilyKeep(); ++k) {
            int i = k % 4;
            float shown = smoothstep(0.0, 1.0, i == 0 ? fade.x : i == 1 ? fade.y : i == 2 ? fade.z : fade.w);
            if (i >= c.count || shown <= 0.0) {
                continue;
            }
            vec2 rest;
            float radius;
            float angle;
            uint s;
            lilyPadAtRest(c, i, rest, radius, angle, s);
            bool flower = c.flower == i;
            bool submerged = i < c.count - 1 && !flower && random(s + 18u) < LILY_SUBMERGED_SHARE;
            if (submerged != (k < 4)) {
                continue;
            }
            vec2 flowerAt = 0.25 * vec2(sin(4.0 * random(s + 11u) - 2.0), -cos(4.0 * random(s + 11u) - 2.0));
            float flowerSize = unit * mix(LILY_FLOWER_SIZE.x, LILY_FLOWER_SIZE.y, random(s + 12u));
            float reach = max(radius * (1.0 + LILY_RIM_WOBBLE),
                              flower ? 0.25 * radius + 1.1 * flowerSize : 0.0) + 0.5 * unit;
            bool near = distance(pond, rest) < reach + LILY_MENISCUS_WIDTH * unit;
            bool nearShadow = distance(shadowPoint, rest) < reach + soft;
            if (!near && !nearShadow) {
                continue;
            }
            vec2 at = rest + LILY_SWAY * surfaceWaves(rest);
            float turn = angle + radians(LILY_TURN_DEGREES)
                       * sin(cycle(LILY_TURN_RATE * (0.75 + 0.5 * random(s + 4u))) + TAU * random(s + 5u));
            vec2 ahead = vec2(cos(turn), sin(turn));
            vec2 right = vec2(ahead.y, -ahead.x);
            vec2 flowerCentre = at + radius * (flowerAt.x * right + flowerAt.y * ahead);
            vec3 lab;
            float sd;
            float wet;
            if (nearShadow) {
                float casts = lilyPad(shadowPoint, at, ahead, radius, s, max(pixel, soft), false, false, lab, sd, wet);
                if (flower) {
                    casts = max(casts, 1.0 - smoothstep(0.5, 1.0, distance(shadowPoint, flowerCentre) / flowerSize));
                }
                shade = mix(shade, 1.0, casts * shown);
            }
            if (!near) {
                continue;
            }
            // A floating pad's shadow on its cluster's pads under it, a flat band toward the
            // dark silhouette (see LILY_UNDER): its outline from a little up and to the right.
            if (!submerged && clusterCover > 0.0) {
                float over = lilyPad(pond + padOverhead, at, ahead, radius, s, pixel, false, false, lab, sd, wet);
                vec3 dark = oklch(LILY_SILHOUETTE.x, LILY_SILHOUETTE.y, LILY_SILHOUETTE.z);
                clusterColour = mix(clusterColour, clusterCover * dark, LILY_UNDER * over * shown);
            }
            float padCover = lilyPad(pond, at, ahead, radius, s, pixel, true, submerged, lab, sd, wet);
            if (!submerged) {
                meniscus = max(meniscus, shown * (1.0 - smoothstep(0.0, max(LILY_MENISCUS_WIDTH * unit, 2.0 * pixel),
                                                                   max(wet, 0.0))));
            }
            if (padCover > 0.0) {
                if (flower) {
                    float under = lilyBand(distance(pond + overhead, flowerCentre) - 0.8 * flowerSize, pixel);
                    lab.x *= 1.0 - 0.3 * under;
                }
                clusterColour = mix(clusterColour, lab, padCover * shown);
                clusterCover = mix(clusterCover, 1.0, padCover * shown);
                clusterBlooms *= 1.0 - padCover * shown;
            }
            if (flower) {
                float bloom = lilyFlower(pond, flowerCentre, flowerSize, turn, random(s + 13u) < LILY_PINK_SHARE,
                                         s, pixel, lab);
                clusterColour = mix(clusterColour, lab, bloom * shown);
                clusterCover = mix(clusterCover, 1.0, bloom * shown);
                clusterBlooms = mix(clusterBlooms, 1.0, bloom * shown);
            }
        }
        colour = clusterColour + colour * (1.0 - clusterCover);
        blooms = clusterBlooms + blooms * (1.0 - clusterCover);
        cover = clusterCover + cover * (1.0 - clusterCover);
    }
    return vec4(colour, cover);
}

// ---- Warp ----

// The text over a koi's or a click's ring ripples as if it lay on the water (see
// KOI_RING_TEXT_WARP): each ring's crest pushes the glyphs out from its centre on its outer
// side and back toward it on its inner side, by up to KOI_RING_TEXT_WARP screen px times the
// ring's strength, so the ripple runs outward through the letters and dies with the ring. Only
// the drawing moves: selection, the cursor's cell and clicks stay on the grid. A pixel far from
// every ring reads the text where it is.
vec2 warp(vec2 fragCoord) {
    if (KOI_RING_TEXT_WARP <= 0.0 || !LAYERS_ON) {
        return fragCoord;
    }
    vec2 tabPixel = paneOrigin() + fragCoord;
    vec2 pond = pondPoint(tabPixel);
    mat2 toScreen = inverse(pondJacobian(tabPixel));
    float band = KOI_RING_TEXT_BAND * cellHeight();
    vec2 push = vec2(0.0);
    for (int i = 0; i < KOI_RING_SLOTS + CLICK_SLOTS; ++i) {
        vec4 ring = ringAt(i);
        if (ring.w <= 0.0) {
            continue;
        }
        float radius;
        float halfWidth;
        float strength = koiRingNow(ring, radius, halfWidth);
        vec2 d = pond - ring.xy;
        float dist = length(d);
        float x = (dist - radius) / band;
        if (abs(x) < 3.0 && dist > 1e-3) {
            // x e^(-x^2) peaks at 0.4289, at x = 0.71.
            push += normalize(toScreen * (d / dist)) * strength * x * exp(-x * x) / 0.4289;
        }
    }
    return fragCoord - KOI_RING_TEXT_WARP * push;
}

#ifdef KOI_COUNT_COST
// The pixel KOI_COUNT_COST paints instead of the pond: the count of costly calls, red its
// low byte and green its high byte, so the stored 8-bit sRGB bytes read back as the count.
vec4 costPixel() {
    vec3 code = vec3(float(costCount % 256), float(costCount / 256), 0.0) / 255.0;
    return vec4(toLinear(code), 1.0);
}
#endif

// Whether the text calms the pond whole over the 2 x 2 quad of blocks centred on `centre`, in
// pane px (see TEXT_CALM, PIXEL_BLOCK), so the caustics, the refraction, the rings and the
// koi, which all fade to nothing there, are not computed; whole quads, so the derivatives the
// refraction takes stay defined. It tests the cover at the quad's centre against
// TEXT_CALM_WHOLE plus how far the cover can move over half a block each way (its slope is
// under 0.92 / sigma across and 0.44 / sigma down, sigma in px) and the window's step where
// the centre cell changes (under 0.03), so every block of a still quad calms whole.
bool quadStill(vec2 centre, float block) {
    float sigmaPx = TEXT_CALM_SIGMA * cellHeight();
    return TEXT_CALM == 1.0 && textCalmCover(centre) >= TEXT_CALM_WHOLE + 0.7 * block / sigmaPx + 0.04;
}

// ---- Buffer C: the pond in blocks ----

// The pond is pixel art: it is worked out once per square block PIXEL_BLOCK pond units high
// (see pondUnit()), at the block's centre, into buffer C (one texel a block, the pane's
// bottom-left block at texel 0), and each pixel shows its block's colour snapped to a few
// levels with a dither (see PIXEL_PALETTE_ON). The text stays sharp: Tililix draws it over
// the pond.
const float PIXEL_BLOCK = 0.25;

// A block's side in whole px: PIXEL_BLOCK pond units, or more where the pane would need more
// than buffer C's 512 blocks a side.
float pixelBlock() {
    return ceil(max(PIXEL_BLOCK * pondUnit(), max(iResolution.x, iResolution.y) / 512.0));
}

// The caustics at the centre `fragCoord` of a block `block` px wide, before the text's calm
// (see pondScene()): x the light (see causticLight()), shown as much as the map lets it (see
// CAUSTIC_MAP_ON); y the shadow it casts on the floor, seen through the refraction, less its
// bubbles; zw the refraction's offset for the full water depth, in pond px (see
// REFRACTION_ON). The derivatives step one block.
vec4 causticLayer(vec2 fragCoord, float block) {
    vec2 tabPixel = paneOrigin() + fragCoord;
    vec2 pond = pondPoint(tabPixel);
    float pixel = block * pondPixel(tabPixel);
    vec2 surface = causticSpace(pond);
    float shown = causticPresence(surface);
    CausticField f = causticField(surface, fineWaves(surface, 17.0));
    vec2 caustic = causticLight(f, pixel) * shown;
    vec2 bend = vec2(0.0);
    if (REFRACTION_ON) {
        mat2 toPattern = mat2(dFdx(f.q), dFdy(f.q)) / block * inverse(pondJacobian(tabPixel));
        bend = (causticRefraction(f, toPattern) + surfaceWaves(pond)) * shown;
    }
    // Where a shadow falls, what casts it lies up and to the right on the pond (y grows
    // upward), by SHADOW_OFFSET. Squared, so the shadow fades ahead of the light: the network
    // never shows as dark lines where its light is faint. A bubble shows the water as it is
    // round the network, not a shadow.
    vec2 above = causticSpace(pond + bend + vec2(SHADOW_OFFSET * pondUnit()));
    float presence = causticPresence(above);
    float shade = causticShadow(causticRipples(above, fineWaves(above, 17.0))) * presence * presence;
    return vec4(caustic.x, shade * (1.0 - caustic.y), bend);
}

vec3 pondScene(vec2 fragCoord, float block, vec3 bgLinear, bool reversed, float tintSeen);
// The pane's background as painted, linear: the background of the first cell of a 4 x 4
// sample of the grid that shows the default one (the theme's with any context tint, or the
// theme's foreground under reverse video); the theme's background in a pane without one.
vec3 paintedBackground() {
    for (int k = 0; k < 16; ++k) {
        ivec2 cell = ivec2(k % 4, k / 4) * tililixGridSize / 4;
        TililixCell c = tililixCell(cell);
        if (tililixCellIs(c, TILILIX_CELL_SCHEME_BACKGROUND)) {
            return toLinear(c.bg);
        }
    }
    return toLinear(iBackgroundColor);
}

// One block's pond (see pondScene()), its colour in sRGB, under the background as painted:
// the theme's foreground under reverse video, which Tililix leaves untinted, or the theme's,
// tinted by how far the painted one lies from it (see TINT_SEEN_LOW). The nearer of the two
// tells which.
vec3 blockScene(vec2 centre, float block) {
    vec3 painted = paintedBackground();
    vec3 themeBg = toLinear(iBackgroundColor);
    vec3 fromBg = painted - themeBg;
    vec3 fromFg = painted - toLinear(iForegroundColor);
    bool reversed = dot(fromFg, fromFg) < dot(fromBg, fromBg);
    vec3 bgLinear = reversed ? painted : themeBg;
    float gap = distance(oklabFromLinear(painted).yz, oklabFromLinear(bgLinear).yz);
    return pondScene(centre, block, bgLinear, reversed, smoothstep(TINT_SEEN_LOW, TINT_SEEN_HIGH, gap));
}

vec4 bufferC(vec2 fragCoord) {
    float block = pixelBlock();
    // Whole quads past the pane's edge are left: they show nowhere.
    if (any(greaterThan(floor(0.5 * fragCoord) * 2.0 * block, iResolution.xy))) {
        return vec4(0.0);
    }
    return vec4(blockScene((floor(fragCoord) + 0.5) * block, block), 1.0);
}

// The pond at the centre `fragCoord` of a block `block` px wide (see PIXEL_BLOCK), in sRGB,
// before the palette: `bgLinear` is the theme's background (its foreground under reverse
// video, `reversed`), and `tintSeen` how much of the context tint (root, ssh) shows in the
// background as painted, which goes to the water (see TINT_SEEN_LOW). The theme's layers take
// the theme's own background.
vec3 pondScene(vec2 fragCoord, float block, vec3 bgLinear, bool reversed, float tintSeen) {
    loadPokes();
    vec3 bg = toSrgb(bgLinear);
    vec3 bgLab = oklabFromLinear(bgLinear);
    vec3 waterColour = WATER_BODY;
    if (!reversed && tililixPaneContextColor.a > 0.0) {
        vec2 context = oklabFromLinear(toLinear(tililixPaneContextColor.rgb)).yz;
        waterColour = waterBody(context, tintSeen);
    }
    vec2 tabPixel = paneOrigin() + fragCoord;
    vec2 pond = pondPoint(tabPixel);
    float pixel = block * pondPixel(tabPixel);  // edges soften over a block, so none flickers
    // Where a shadow falls, what casts it lies up and to the right on the pond (y grows
    // upward), by SHADOW_OFFSET from the surface and less from under it.
    vec2 caster = vec2(SHADOW_OFFSET * pondUnit());
    // How far the text calms the pond here (see TEXT_CALM); none of the caustics, the
    // refraction, the rings or the koi where it calms the pond whole (see quadStill()).
    bool still = quadStill((floor(0.5 * fragCoord / block) * 2.0 + 1.0) * block, block);
    float calm = still ? 1.0 : TEXT_CALM * smoothstep(0.0, TEXT_CALM_WHOLE, textCalmCover(fragCoord));
    // On a light background, the sun's rays' share (see SUN_RAYS).
    float sunlit = SUN_RAYS && !RAW_SCENE ? smoothstep(THEME_LIGHT_LOW, THEME_LIGHT_HIGH, bgLab.x) : 0.0;

    // The caustic layer (see causticLayer()): the light, calmed around the text below; the
    // floor's shadow; and the refraction's offset for the full water depth, calmed here. The koi's share of the offset (see KOI_REFRACTION) is worked out only for a pixel
    // near a koi.
    vec2 caustic = vec2(0.0);
    vec2 bend = vec2(0.0);
    vec2 koiBend = vec2(0.0);
    bool koiBendKnown = false;
    float causticShade = 0.0;
    vec4 layer = vec4(0.0);
    vec2 surface = causticSpace(pond);
    float shown = KOI_PRESENCE > 0.0 && !still ? causticPresence(surface) : 1.0;
    if (CAUSTIC_ON && LAYERS_ON && !still) {
        layer = causticLayer(fragCoord, block);
        caustic.x = layer.x;
        causticShade = layer.y;
        bend = layer.zw * (1.0 - calm);
    }

    // The koi of the 9 x 9 candidate homes round this point that swim (see KOI_SPACING),
    // each under its own depth of water and seen through its own share of the refraction,
    // composited deepest first over the others, colour premultiplied by cover; and how much
    // light their shadows, lying on the floor, leave it. The shadows multiply, so their order
    // does not matter.
    vec3 fish = vec3(0.0);
    float fishCover = 0.0;
    float koiLight = 1.0;
    // The rings koi and clicks set off at the surface (see KOI_RING_BIRTH, POKE_ON): their
    // crests' light, the darkening of their troughs, and the bend they give the floor seen
    // under them.
    float rings = 0.0;
    float ringTrough = 0.0;
    if (LAYERS_ON && !still) {
        float unit = pondUnit();
        for (int i = 0; i < KOI_RING_SLOTS + CLICK_SLOTS; ++i) {
            vec4 ring = ringAt(i);
            if (ring.w <= 0.0) {
                continue;
            }
            float radius;
            float halfWidth;
            float strength = koiRingNow(ring, radius, halfWidth);
            vec2 d = pond - ring.xy;
            float dist = length(d);
            if (dist > radius + halfWidth + 2.0 * pixel + 0.2 * unit) {
                continue;
            }
            for (int k = 0; k < 2; ++k) {
                float r = k == 0 ? radius : KOI_RING_INNER * radius;
                float share = k == 0 ? strength : 0.5 * strength;
                float w = max(halfWidth, 0.5 * pixel);
                float crest = 1.0 - smoothstep(w - 0.5 * pixel, w + 0.5 * pixel, abs(dist - r));
                float troughAt = (dist - (r - w - 1.5 * halfWidth - 0.04 * unit)) / (1.5 * halfWidth + 0.04 * unit);
                rings = max(rings, KOI_RING_LIGHT * share * crest);
                ringTrough = max(ringTrough, share * exp(-troughAt * troughAt));
                // The crest lifts the surface: the floor under it is read a little outward on
                // its outer side and inward on its inner side.
                float x = (dist - r) / (2.0 * w + 0.05 * unit);
                bend += KOI_RING_BEND * unit * share * (1.0 - calm) * x * exp(-x * x) / 0.4289 * d / max(dist, 1e-3);
            }
            // The splash: a bright dot at the birth point, shrinking away.
            float young = 1.0 - ring.z / KOI_RING_SPLASH;
            if (young > 0.0) {
                float splash = 0.08 * unit * young;
                rings = max(rings, ring.w * young * (1.0 - smoothstep(splash - 0.5 * pixel, splash + 0.5 * pixel, dist)));
            }
        }
    }
    if (KOI_ON && LAYERS_ON && !still) {
        vec3 hitColour[KOI_LAYERS];
        float hitCover[KOI_LAYERS];
        float hitDepth[KOI_LAYERS];
        int hits = 0;
        ivec2 centre = ivec2(floor(pond / (KOI_SPACING * pondUnit())));
        int count = int(texelFetch(BufferB, ivec2(1, CAUSTIC_SEED_SIDE), 0).x);
        for (int j = 0; j < count; ++j) {
            // Only the koi whose homes lie among the 9 x 9 lattice cells round this point.
            ivec2 cell = ivec2(texelFetch(BufferB, koiTexel(j, 5), 0).w, texelFetch(BufferB, koiTexel(j, 6), 0).w);
            if (any(greaterThan(abs(cell - centre), ivec2(4)))) {
                continue;
            }
            if (!koiBendKnown) {
                koiBendKnown = true;
                if (REFRACTION_ON && CAUSTIC_ON && LAYERS_ON && !still) {
                    // layer.zw is (network + waves) times the map; the koi take KOI_REFRACTION
                    // of the network's share and KOI_REFRACTION_WAVES of the waves'.
                    vec2 waves = surfaceWaves(pond) * causticPresence(surface);
                    koiBend = KOI_REFRACTION * (layer.zw - (1.0 - KOI_REFRACTION_WAVES) * waves) * (1.0 - calm);
                }
            }
            vec4 t0 = texelFetch(BufferB, koiTexel(j, 0), 0);
            vec4 t1 = texelFetch(BufferB, koiTexel(j, 1), 0);
            float depth = t1.y;
            float height = 1.0 - depth;  // over the floor
            float reach = KOI_SHADOW_REACH * height;
            // The fish's own outline softens with its depth; its shadow lies under all the
            // water, so it is at least as soft, else a crisp shadow edge beside a blurred fish
            // reads as the fish cut off.
            float blur = pixel + depth * KOI_DEPTH_SOFT * pondUnit();
            float shadowBlur = max(blur, reach * SHADOW_SOFT * pondUnit());
            vec2 shadowAt = pond + bend + reach * caster;
            vec2 bodyAt = pond + depth * koiBend;
            // Out of koiLook()'s reach for both, the koi leaves this pixel as it is.
            float bodyReach = 1.6 * t1.x + blur;
            float shadowReach = 1.6 * t1.x + shadowBlur;
            vec2 toShadow = shadowAt - t0.xy;
            vec2 toBody = bodyAt - t0.xy;
            if (dot(toShadow, toShadow) > shadowReach * shadowReach && dot(toBody, toBody) > bodyReach * bodyReach) {
                continue;
            }
            Koi k = koiLoad(j, t0, t1);
            if (k.shown <= 0.0) {
                continue;  // out of view, or between fish
            }
            vec3 colour;
            koiLight *= 1.0 - KOI_SHADOW * koiLook(k, shadowAt, shadowBlur, false, colour);
            float cover = koiLook(k, bodyAt, blur, true, colour);
            if (cover > 0.0 && hits < KOI_LAYERS) {
                // Insert in order, deepest first.
                int j = hits;
                for (; j > 0 && hitDepth[j - 1] < k.depth; --j) {
                    hitColour[j] = hitColour[j - 1];
                    hitCover[j] = hitCover[j - 1];
                    hitDepth[j] = hitDepth[j - 1];
                }
                hitColour[j] = underWater(colour, k.depth, waterColour);
                hitCover[j] = cover;
                hitDepth[j] = k.depth;
                ++hits;
            }
        }
        for (int j = 0; j < hits; ++j) {
            fish = mix(fish, hitColour[j], hitCover[j]);
            fishCover = mix(fishCover, 1.0, hitCover[j]);
        }
    }
    float koiShown = mix(1.0, shown, KOI_PRESENCE);
    fishCover *= koiShown;
    fish *= koiShown;  // premultiplied by cover
    koiLight = mix(1.0, koiLight, koiShown);
    // The lily pads on the surface (see lilyLayer()): their colour and cover, the shadow they
    // cast on the floor, and their meniscus. They fade whole, never with the calm (see
    // bufferA()).
    vec4 pads = vec4(0.0);
    float padShade = 0.0;
    float meniscus = 0.0;
    float blooms = 0.0;
    if (LILY_ON && LAYERS_ON) {
        pads = lilyLayer(pond, pond + bend + KOI_SHADOW_REACH * caster, pixel, padShade, meniscus, blooms);
    }
    float core = max(caustic.x, rings) * (1.0 - calm);
    // The floor under the whole water, then its shadows, which multiply: the caustic
    // network's pattern runs on through a koi's shadow (see SHADOW_OFFSET). A bubble shows
    // the water as it is round the network, not a shadow. The floor and the shadows lying on
    // it are seen through the full depth's refraction.
    koiLight = mix(koiLight, 1.0, calm);
    causticShade *= 1.0 - calm;
    vec3 p = floorAt(pond, bend, exp2(calm * TEXT_CALM_LEVELS));
    vec3 light = illumination(tabPixel);
    p = overlay(overlay(p, light), light);
    p = underWater(p, 1.0, waterColour)
      * ((1.0 - CAUSTIC_SHADOW * causticShade) * koiLight * (1.0 - LILY_SHADOW * padShade))
      * (1.0 - KOI_RING_TROUGH * ringTrough * (1.0 - calm));

    // The caustics, the surface, over everything under it: screened onto the water, shadows
    // included; over a koi, a line covers the fish as it looks next to it.
    vec3 water = p;
    vec3 line = p;
    if (CAUSTIC_ON && LAYERS_ON) {
        water = screen(p, min(vec3(CAUSTIC_GAIN * core), CAUSTIC_CAP));
        line = screen(p, CAUSTIC_CAP);
    }
    water = screen(water, LILY_MENISCUS * meniscus * CAUSTIC_CAP);
    if (!RAW_SCENE) {
        water = themed(water, bg, bgLab.x);
        line = themed(line, bg, bgLab.x);
    }
    // The koi fade under the text's calm too, as the rest of the pond's detail does.
    p = water;
    if (fishCover > 0.0) {
        p = mix(water, mix(fish / fishCover, line, core), fishCover * (1.0 - calm));
    }
    // The pads over it all, veiled by LILY_FOG of the theme's layers, their flowers by
    // LILY_FLOWER_FOG, mixed in OKLab so the theme's hue turns the green without greying it.
    if (pads.a > 0.0) {
        vec3 own = pads.rgb / pads.a;  // OKLab
        if (!RAW_SCENE) {
            vec3 veiled = oklabFromLinear(toLinear(themed(toSrgb(linearFromOklab(own)), bg, bgLab.x)));
            own = mix(own, veiled, mix(LILY_FOG, LILY_FLOWER_FOG, blooms / pads.a));
        }
        p = mix(p, toSrgb(linearFromOklab(own)), pads.a);
    }

    // The sun's rays over it all, pads included (see SUN_RAYS).
    if (sunlit > 0.0) {
        float light = max(SUN_RAYS_FAINT * sunRays(pond), sunBeams(fragCoord));
        p = screen(p, sunlit * light * SUN_RAYS_COLOUR);
    }

    return p;
}

// Pixel art's palette: each block's colour snapped, in OKLCH, to lightness steps
// PIXEL_LIGHTNESS_STEP apart, chroma steps PIXEL_CHROMA_STEP apart and PIXEL_HUES hues, all
// counted from the theme's background, so it is one of them and the pond near it snaps to
// it, dithered across blocks between the two nearest
// of each (see PIXEL_DITHER). Off: the blocks keep their colour, dithered per pixel against
// 8-bit banding.
#ifdef KOI_NO_PALETTE
const bool PIXEL_PALETTE_ON = false;
#else
const bool PIXEL_PALETTE_ON = true;
#endif
const float PIXEL_LIGHTNESS_STEP = 0.03;
const float PIXEL_CHROMA_STEP = 0.025;
const float PIXEL_HUES = 16.0;

// How a block between two steps picks one, from a threshold fixed to the block, so the
// pattern holds still as the pond moves:
//   0 Bayer 4 x 4: an even crosshatch over every gradient
//   1 by hand: flat bands, and a checkerboard only where a value lies near the middle of two
//     steps (PIXEL_HAND_BAND wide), as a pixel artist would place it
//   2 blue noise (interleaved gradient noise): an even grain with no grid
//   3 none: flat bands
// PIXEL_DITHER_COLOUR off dithers the lightness alone; chroma and hue snap flat.
const int PIXEL_DITHER = 1;
const float PIXEL_HAND_BAND = 0.4;
const bool PIXEL_DITHER_COLOUR = false;

// The threshold offset of block `cell`, in (-0.5, 0.5) (see PIXEL_DITHER).
float pixelDither(ivec2 cell) {
    if (PIXEL_DITHER == 0) {
        return bayer(vec2(cell));
    }
    if (PIXEL_DITHER == 1) {
        return ((cell.x + cell.y) & 1) == 0 ? 0.5 * PIXEL_HAND_BAND : -0.5 * PIXEL_HAND_BAND;
    }
    if (PIXEL_DITHER == 2) {
        return fract(52.9829189 * fract(dot(vec2(cell), vec2(0.06711056, 0.00583715)))) - 0.5;
    }
    return 0.0;
}

// `colour` (sRGB) snapped to the palette at block `cell`, anchored on the theme's background
// `bgLab` (OKLab).
vec3 pixelPalette(vec3 colour, ivec2 cell, vec3 bgLab) {
    vec3 lab = oklabFromLinear(toLinear(colour));
    float bgChroma = length(bgLab.yz);
    float bgHue = atan(bgLab.z, bgLab.y);
    float turn = TAU / PIXEL_HUES;
    // The hue's turn from the background's, in (-pi, pi].
    float dh = mod(atan(lab.z, lab.y) - bgHue + 0.5 * TAU, TAU) - 0.5 * TAU;
    float d = pixelDither(cell);
    float e = PIXEL_DITHER_COLOUR ? d : 0.0;
    float l = bgLab.x + PIXEL_LIGHTNESS_STEP * floor((lab.x - bgLab.x) / PIXEL_LIGHTNESS_STEP + 0.5 + d);
    float c = max(bgChroma + PIXEL_CHROMA_STEP * floor((length(lab.yz) - bgChroma) / PIXEL_CHROMA_STEP + 0.5 + e), 0.0);
    float h = bgHue + turn * floor(dh / turn + 0.5 + e);
    return toSrgb(linearFromOklab(vec3(l, c * cos(h), c * sin(h))));
}

// The pond covers the whole pane, the header strip of a split tab included, so it runs on
// from one pane into the next: each pixel takes its block's scene from buffer C (calmed
// around the text, then the theme's layers around the koi, see The stack, all in sRGB),
// snapped to the palette; the result goes back to premultiplied linear. KOI_COUNT_COST works
// the block's scene out here instead, so its count lands in this pass.
vec4 background(vec2 fragCoord, vec4 picture) {
    if (picture.a <= 0.0) {
        return picture;  // nothing to paint over
    }
    // The background as painted is the theme's, maybe tinted, or the theme's foreground under
    // reverse video: the nearer of the two tells which.
    vec3 painted = picture.rgb / picture.a;
    vec3 fromBg = painted - toLinear(iBackgroundColor);
    vec3 fromFg = painted - toLinear(iForegroundColor);
    bool reversed = dot(fromFg, fromFg) < dot(fromBg, fromBg);
    vec3 bgLinear = reversed ? painted : toLinear(iBackgroundColor);
    float block = pixelBlock();
    ivec2 cell = ivec2(fragCoord / block);
#ifdef KOI_COUNT_COST
    vec3 p = blockScene((vec2(cell) + 0.5) * block, block);
#else
    vec3 p = texelFetch(BufferC, cell, 0).rgb;
#endif
    if (PIXEL_PALETTE_ON) {
        vec3 bgLab = oklabFromLinear(bgLinear);
        p = pixelPalette(p, cell, bgLab);
        // On a dark background the theme's layers only lighten (see The stack); snapping hue
        // and chroma could take a channel under the background's.
        if (!RAW_SCENE && bgLab.x < THEME_LIGHT_LOW) {
            p = max(p, toSrgb(bgLinear));
        }
    } else if (DITHER_ON) {
        p += bayer(fragCoord) / 255.0;
    }
    vec4 colour = vec4(toLinear(p) * picture.a, picture.a);
#ifdef KOI_COUNT_COST
    colour = costPixel();
#endif
    return colour;
}

// ---- Images ----

// `rocks`: the floor's texture (see Floor), a seamlessly tiling painted pond floor (mossy
// stones, blue water, a brown bed) as 192 x 192 sRGB colour in a 32-colour palette, top row
// first; read back in linear light. Made by
//   python3 scripts/shader-image.py rocks.png --name rocks --size 192 --format indexed --colours 32 --seam
// which closes a step in tone where the picture wraps.
#pragma tililix image rocks size 192x192 format indexed
#pragma tililix image rocks palette 93e6d5 75beaf 9bd07d 7daa58 629044 5e9160 629e89 4f7e35 507b4c 47673e 416558 46642a 487874 345942 305c68 3b5631
#pragma tililix image rocks palette 414f3f 374f50 3a4134 354c20 2a4a55 1e4c62 304937 1c494b 293f46 2e3b27 1b3b57 204231 283637 22321f 183647 1a2c38
#pragma tililix image rocks data 1r2mze95UHOc5yEOIQhFIUowBMEAAmMEzGMYx1Na1R1Pe9iCTACIIAAAAAAACYIRjGmb4RopiosZGMYxddzWpSlBzkIQgyEIMhBkOdb27u51L3vdrr+971Gta1s0GMYx
#pragma tililix image rocks data jGMYxghCExgpfmbVRVSlKUpStdVrWta61r3rTfN5UHWs5znOs4hkIQYQBCEIBFKYzGMYxxmepSmMe16NkIKMQQmCEQQAAAABjOt70lipjIsYqKoqZR1rJelByEIchCDG
#pragma tililix image rocks data MZCEOta2t3tTHXvRraex73lNSg51lMYxjGMYwQhCExkTnmzcXd72qapqta11V1da1r3szfN7CoOtZznOs4hEIsYAACEIhHIVSmMMxwTXc6lKYx7FmpsgoykIkoyGCYwy
#pragma tililix image rocks data HWtKEoc5jIqYpSoxM5zXvSlJCEIQpSjGIYyEOla3qVvbWMvejY45jH+KQda1nKEwTFIYIQhCZC5znnLcUj7GMapSta1q52ta172M5nNpioQta1rOcgyHWsgQACEIhrOh
#pragma tililix image rocks data SlMYxxlUc6lKUxrUbQtx7yEQmc1pIha1vWQ53pVFjFKUpSlRY6jXvSlJDnIMpRjGMYyEQla3tKxu7qZSkY45jHP4QmczrQEISnOUwQhKuc5zn20YqjSMaRpquq1qx2ta
#pragma tililix image rocks data 971pze9pinOta1nOc51rOuYQBCEwSzmlVnta5xnOdTFKUjjVI2bG2cpTDOcveUq1nSk6Xpc5zFMYpSlRc66rPe95zkIQpCjGQYxDO973zSUyt3YamIx5zHP-UmcznQYJ
#pragma tililix image rocks data iHIta0rWtc5znaLWqxjGMYxqiqaqyuta971prW97UnOs51rOdZ1rOtYQBMMokTmlVmvtRjKOpSNKUinGqWta1s2lKUpTel6znfN73qc5znMMxSlKc67mvel5yEIQpSjG
#pragma tililix image rocks data QgxkGd9szm0oWb2ZmMY5znOdsmczkIUJVnPNa5rXNc5znZrYx-znMFQkgx6YzWve9605vWt+ZnIc51nOda1rOs4inKIYizm+LVWypjqUpSjqUSnGtaxje7Wta0LZe+b0
#pragma tililix image rocks data re975Rc5znMMxSlOpW7kLSk5zkOQpSkIc5yHGMiXznvbAqvRiuc5znOf4l85rXM5FnWuc1rnNc5znazY8-znEiENJFeY7Wve97M5vec77LOdazoQc61nOchVrCEpCrnO
#pragma tililix image rocks data zbWzGOKUjGjnUQilKa1jFrWxjGLSe-MHye98rRc5znMYZSlKpWtGNek5DnOchSEGc71nIMY1znazWGpeKo85znOf+lK5znNZFrXOc1rnOb3vnb-Lc5znOIIRKVUZr3ve
#pragma tililix image rocks data 9a05zSU6WqQlKCsKg61nOc61oCEhCLnN77Wa6kXOUSNaUiS2MYVjVKUx73sWtDMpShmVlOc5znKYZimKvqunR285znOs5zkIQiHnWcgyPe-NmqS2MYq5znOf-BL1znNZ
#pragma tililix image rocks data Fzmta5rXN6Z5zm1s85znOfkNEIu16uve3u05zQg52GMwpSsYg51nOc61hCY5DrnN78xc6KVOcRVaRohMI+RHWta1rWPejG1s5z2EYuc5zGOYZimIvqmnO3NKVrSlJyEI
#pragma tililix image rocks data QpinIcgxnfOc7JS+1oqj-nOf-xr1znNa1zWtc5zXNK59znOe9znPOfgnmPV96uvX3uc5zec50BCY5zoMs5znOs6yhMci5rnNM9ucyKVOchDnRcoh2+jhUcUpTWMYxjGO
#pragma tililix image rocks data ZhCNKOc5zGIKUymMprVKOv16XzWlKCEIgpjJKUYhHe977KSl+cRZjnOc-yNlznNM5rOdc5rW985zznue9znOef--n-a9qutb32c5zec85oMU5zlMs5zmKeZzGKQ83znN
#pragma tililix image rocks data NqOMqKXxihDYtUoh04okkI0pSlMYjGlMYVGlKOc5yhjEVjFMprVdapvKUze96TkIcpjGCEpjHS+b7MKh9t4YznOc5-EJznm2ZrWtc1z7Oc5vz3Oe9znve95+A-e9Wvv2
#pragma tililix image rocks data tma5zes61rQQ51oKhZymMuYTJKec5znO0aGN-CUvSk6YWtA60xwlEIYpSlKYpGNMUpSlNUc5zBjEVylKpq+terbL3vm96UnQQqGACEoxDSl73sMyFrcwzGOc5-ipznnM
#pragma tililix image rocks data 1rWufe5nOc89znPe9znve95+wlf9XXv2s+c+zm85zrOdZ1oKZjDGMc5ULIec5znNrlAViyTnSk502glL0wslMMYpjFKUpSmMUpSlECENziCGpjFMde99e1ds3pnNaEvQ
#pragma tililix image rocks data gqGAAFhhDOl77MCqFrb4yPMc5-6pTnnM1rWuc5zn2c89znve9znue9---Pe9rXt2s985zm9a5rOc60sYxhjGMec1rIfs5ve91DBxSz3rSt6YQe+T0vel9sYjjEcRjGMY
#pragma tililix image rocks data xpSlBCENjokUxhmMZW99a9qj3vStZ0wKhCDAAFhikIl73mCl77W2pX8Yxz8YTfmc5zn3s5973Oe973ve573ve85---+9r+92znKXvfOa5rWs5zpQhhjGNOazzW-L3ve2
#pragma tililix image rocks data jgqxi1rPIucs5k+Unve+2MYjGMYxjGMYxc51BiENjkDKxhWKc6t9a167XvSk50wQVBTBAEIAmIRK0GMl6Xt3aP-Yxz+EzzOee973Oc573Oc97nve973ve95---+97++5
#pragma tililix image rocks data znNn2nOa1rnOazrOgxjGRN6VrnOb3tapxmcxiz7Set8s9lnMpSlz-MQhCMY4xGMYxUxjHFGNzhCEVzCqrWta317TmpSk5EIQUpTBCEIAmOMi0qMZ6Ht32OP4xz-5SzKW
#pragma tililix image rocks data e973ve573Oe9z3ve97mUpZ5---+97++9nOeZzfOc3znOcznOhBSmQd71rWt72tU5jOfxZa55zKWc5zmUpc5yUIQhCEIYxjFIxjFzmOc5xRDEVTGKre96u1r13JSlJ0JS
#pragma tililix image rocks data hCDBMYwTEGIY3tMZ67b3ujvc5zn-5lnOc5z3uZZznve973ve5lCEIS7---+97e95znOczXOb0znOazrQhJ0Iet71vSeb2ucxkf4xZ61ylnL1pfnOc85BCEpQdKVvfCGM
#pragma tililix image rocks data YjGMYxU5yhCUpTGKre96ur73rt295zpSlKGGMUxikMEQ02YZL35tvFKY5y3OdznOc5znOc9znue973OewSmCYQl---e9rnc2tnOcznOa0MetaDoKhBzne86EvfOzVOcq
#pragma tililix image rocks data OMc--8n57lZznOt8Eve9AykIQYyHOmCYWxiMYxi5zlMUpSlOre99Xd72tX7t5zpSlKGMQYATBAARUvUiFnvtvHqU97nOd73vc5z3ve5lnOe973PYJKmSIQhz-ve9recv
#pragma tililix image rocks data fPM5vWt6ymStaUoKhK1vSc5UPn1rWupTHP--zL55ec6yEOtKUJSk4xjGQgyDGmCUphCMYxi5znOUpSnOrW97+rX2te3uxzpShKCoSYITBAEIcvhGE3thjHsUxznM973v
#pragma tililix image rocks data e973ve5zmUu97nvUIQhKEwhj-va1r-evfN73zmtKSlQ96zpQea1zed6U2zu27Op----5z8lnOmaTkOtaxEOdZyEIQgxiGuCVvhB8YxipznOcpTnOrWt7607XvevayUpS
#pragma tililix image rocks data hqUWMEITAAEAFPg2z3ztjGP4xznO973ue973Oc5zKEs97LvUDKhKEwjj-va1rHevXOb5zmkxTnPNa3pOt85ze+ebWbSNrY-----l+SSEOl61rOs4xEWdZzrWc5CEOtKU
#pragma tililix image rocks data vg96YRjFTnOcpynUrerq61R2vf82z3pShCEsCEIQgAEIWNS2EHvtjGP-5zneyl3ve5z3Oc5lCEs9lLuUISmCYRpT3va9q-ZrnOb5zm9BTnXNaEvO9ayTnPdrUpSlMf9-
#pragma tililix image rocks data --45xJyEIQhDrWchCHOdZzrWda1zWtaTpW96YRjSLFOc5zHVre9XX15zP-9az3pe9LUsCEIDMCEJmKhFUHwzjmPc5nve5f3ve973OZZlKWcylnvYQSmEI0rr2ve973c5
#pragma tililix image rocks data zmb5znNJTrW9Z0pRNL3zzmzaUpSlP4xj38c-Ka1zIMhCLWchDkIQ5CHOk61rOtazkW+b0vTGjGOY5znVrWlL397zPe9vr0JS96WKMEAAqMEJmGVGCXvzznOcznPe973v
#pragma tililix image rocks data e57nMsyhnMpSlnvZQgmEY0r72ve96++5zmb5ze9ZUznNZEvfOc85zuLqUc6mMYx7-+fzM5DrWs5zrWta1kIQhCEIQZyEGM61rIdKEvfCMWOYpznVrSMaXv7zqe97b0oK
#pragma tililix image rocks data 95TGCEAAsKEIWMU2D5ztzned73ve973ve5znMswhLMs5znveWjGlK1171de97VO5nOb5ze+aUzXN532tbOc5y11aOdSlMe9---2IsYyHn1Z1rWtc5nOdZznItZBjGMZC
#pragma tililix image rocks data EIMiUvm9KlKcyLnUrTEaXv7zne97b3pK9JDBCEIQmQYIWMMqD5zti2ed73ve9fnve973MJZznOc5z3PP4pSta697Vde972t5zOa8zeub1vS9732s+085tFzmOpSlP+--
#pragma tililix image rocks data -+IIQQiLXNa5nPN85nGdaznWtZznIQgxCGMZ0pXNKFMUxznUcqOMXvf16e97b0vKRBTGMEIQmKEximMpSpztvPec73ve9z3ue5zmEJZlDOc5zzn-+9rWvepetda9rXsZ
#pragma tililix image rocks data tZa5ze9aXvnlL3vta3etdRjHUpSnve---0nIMQyHOua1rWsi1oCha1rWtazpO95CEGMQxoTnqVMY5zqOcpir3ve96e95qZ5egiGGKYIQmMERjFQpjLPf3vf853Pe9z3v
#pragma tililix image rocks data e5zKEsyhLOe95jHve973vXGrWtarXXvWpbM5zm9L32zl9rPznvbOcxjqUpT3vf--9lkGMYyLORKznWshSmMtZ1rW9a1pS96SDGMZCIh3sFGZRznOcpjHUpe96X97Ftvm
#pragma tililix image rocks data siEISoJjGMYZSlTNrGvTnve8x-ue9znve5zmWZQhnOefxj+L31rWlKQV2q6rrWva07fZzm9735nPNrPzntnOc6lKUp7-vf--6VjEIYzrOMS1kGMQABClaVrXNb1re9KS
#pragma tililix image rocks data DGNCEJh3uVMZRznKUpjFUpS970972+ve85EkIwxkIKYZDjHOaEvS-ve8p--+9fLve5zmUoJtnn--x-3ve97WlIgp1darXWta173e9znOc572ds5zmznOdSl-a973v---
#pragma tililix image rocks data k0iEIZDnOQhCJEAAAAAVa1rXNK5zm96SEGNCIQh3vYKVSNHKYUpWMpSl73v72+ve860kQYzEoQMZDnSlZ1zOu3e-pz---l3-O5znO7W5zn--9--ve972tUVGtXOrWtda
#pragma tililix image rocks data 173u973ve972ee5zaLnUpemve97GP--+3SCGIhyEOc4wGCAAAAAVa1nOta1znOSSEGRCLWhnvcqjSlKUUUpmMdSl73p73t2ekh0lQhB0oKUhDnek5EvfPf++p--+cz--
#pragma tililix image rocks data N93zn--5z-------XrX2q1c51WDLWta6173sb3vec5zPOc9aqjqa1SlP89jXv--afRjGMhyEWtBgBMAIAuAWa3nIua1znB6SDIhKYWhbPbKjjFIxipDGOdSl73vf3vXe
#pragma tililix image rocks data 850oKlJ0IKU5yLechENnne++p---8t39t933---5j---9iMbXu52tVq5znFGWta11r3tUpels5zntlMZSlNXjSmOcxjHv-snrxkIQhCEOkoQAAAIABAFK0BDB60rWmSy
#pragma tililix image rocks data EOlKoSlbPYxxjGIqUqKmKdWlL3ve-vXbZ73nOdCEIKUh1rOc6ENz3vf0x-+-yf3---73---9--8KQVCZvfujtaq5znOKNGq11r3vac6mOW41jGMjfGMUVHFrcxjHP9e-
#pragma tililix image rocks data pyLOdBznOgIQAAAAAAAAIQAClC5zelKSEO+ELStbPY05jGMUUpSlOde9L3ve9-evac1pOdCEIekhDnOc5C2t3u939--+Jh---973----hSEFGRKUrTbtK61VznOqMTK1
#pragma tililix image rocks data 1r3ve1qjnOYYzqXvj3sYbHDbcxbn-5e-JCHOc5EHOYIQAEAAAAAIAAhCgqFzmtByETa1rWtbmKYxjGMYUpTFRde973pe-vf9uc3rOc5zoSk5DnOdpUbtve9+9--+J---
#pragma tililix image rocks data +9----xMYqTkGM5znOl9qVrpznOqobK11r3va17Wq1dTWr3va28Ys2Nrc5bn+WTPqxkWs5CEOEAAAEIAAAAIAABChCFrWs5CHTa1rWtbFMf9jGMRjGKlOdS+L3pS9-f9
#pragma tililix image rocks data ub3vSc50oQc5zpS2zX7zve-e97-+W--e9---8SmKg61nIMZznOdL90dqjHVdWrnV172ta1rWte9qtL4tZ9rbsm1n26-nN2f3qyHWtaznSAAABCAAAAAAAABCUxZzWchC
#pragma tililix image rocks data Hfm2ZQtzFPe-jHMRVHClRjSmMXo697+9ftmtak5EvWQhzvfbdn77vd7+97fYb------hiEnWc5xjIMRDnOc5F7i69a1rWrnV1r2tYbj2terXV8WtZ792e+1n2y+3N2fm
#pragma tililix image rocks data azrXOa0GAAAAgAAAAAAAAABCYqnzekhDrfa2YQ5zFP+-jHMYjGKlRjSkcXu697+9ffd721KUrelIyNfbe993u9L3v7eYb-----wpCEnOsgyCGQQznOQ5D93R1aOrWrq6
#pragma tililix image rocks data 1r3vYw3Hva1r1223ayXvfbe3ze-f8zfOczrXOaygCAAAgAAAAAAAAAhCZKUrek5zrfbOU25ylP+-znOYjGMcRvSMY0ve97397fe97vbUnbZp02tvfe73u9L39vtuf--+
#pragma tililix image rocks data Ite851rOcYxjGMYyLOQhD23ulaOdrTtarr-ta1iPve1r2G2taz1nfve1nfPfeznOa1rOubwgYEABCCIQhAAAAAhCZKHvWc51pfLkE85imP+-znOcxjGP0pSlKOve973v
#pragma tililix image rocks data 729973drPa1tt73ve973t1L3vvtv--9hkPOc5zkOMZBjGMYxjIQhDvfu+tUdXTq6r7+tape-ve97zUttZ6VrfacznnPOe5nOc5rOdaAAAEwACKMYhAAAATGCV73vOQ50
#pragma tililix image rocks data rtbL3-xSn-e-znP--7--4pS970re963vf3vb3ve973be973ve7b2pV739u2--+4yVnIdZyDIRZBjIc5CDGM6UNba7qac7Wq1r7+te973vex77zve9aXne+cznXPPcznO
#pragma tililix image rocks data c5nItDAgAYggAAIQhAAAxjGM+b3rOdb3vfbnP8xjH+f-yXP---3vexe973verq3ve-vevfe973vvd93ve7qYrd7++m3--wZrznIc5yEIQ5xjGQ5CDEN6UJa3d3Uc7WtV
#pragma tililix image rocks data 173vY972Gtbve7WalJ3nPOazrfbPXzm+c1nPNBggCMghCEMQhACExmGU+b3rSt75Wtzn-4x7-+c5LnOf9--vf-e9-eu51b3ve973ve+977ve7Nve7DMd72972nf--Myy
#pragma tililix image rocks data zkIcZDnIQ6yEOc5CHGJZ0Ja223Vq7Wta97Wvex7--c3be7Wa1J1rOtZ1zfbL3vfOc1rWtIQGMMZBjKUQgBCZjGGa96XrWl8nw5znOY9--+clLnOf9--sY-e-veve973v
#pragma tililix image rocks data e973ve9773e-r0dRRmevf297tv--xC15zjIchDkIdb1rSk5znIIZ1pe1t6VpXXta1qmvfx7-v+snfN2tN6zrOc5JzfLL5znPs5zWRaBDKghCDEAAAmKl6iom9aXre98r
#pragma tililix image rocks data W5znOf9--+clLnOf----Yx--ve9e973ve973ve9-evf1-e96-vXrf3mot-3vmM+azjIcgzkOdb0pSlaznSIR0ve1u7uprWta1XV-f5b---2+1rPfObznOcZJzfmc5znP
#pragma tililix image rocks data M5zWRaRlIgY1iEAAABQl70He970vfOVrc5zn--xjHOclLnOc----+9--ve9eta3ve973ve973vet73v7171ve92p-7--hYmczkOcgzkOc6EISt71rQMRHve21rsprWta
#pragma tililix image rocks data 1XXve41KVNQh9nve+azkIc55ztOc5znOa5zWta1oSkY1jEAAAGelE0pe960vnmVrYx--8e--GOc5znOc57------veu6tbtbe973u6t73ve9b+vf3quve9W7-73-GYla
#pragma tililix image rocks data znWMYyHOdBUnOlc1pQUhFpa229udrWq617Xv--ZKW-20hznXNZzkIc5FznOc5zWtb5rWtZzrWsYznEAABzmlKUpe96Vzzm1sc--mMe-yXJS5znOcx73ve--3veve9-NG
#pragma tililix image rocks data 2973vVzq3rW96X21t3OvV1W73e97sUlaznOMYyHIc5yHGIa0oQQ6CPe21r0drVda973-a----8595znXOayEIchDrnOb5retb3rWQ61rfM5DrKMQirOgh0pS+b0zznGP
#pragma tililix image rocks data --jHP-5KUoQljGMYx73ve973ve97173QNF71rWrnVq517qa1rWpbd127ve-vsY05znOQZznOcgxpKMhzoOciE5e+2-Xc7Vda973ve9-292e975rOc5zkOshDnX2c8vec
#pragma tililix image rocks data 6VvWdb1rnNZznIRIhHIgi1rW9735zzH--jj-5czKUpSlKWMYxj17+973veU2973ukjb1c51aurdzr3o1rdtVe7d3v73vmLM5zkOcZzkOghCmRNaVpOk6H5e+1t+czWta
#pragma tililix image rocks data 97Xvf-6lt5s9K3zOQhCEGQhzrXOc+rWc5DrWt6TrXNaznOlaCHIc60rfnL5Z5zn-x5-nIQlKUpSlKUpcxj3r3973veKK3r+vYiW3u5zq0pe7nXpfe-erfbb+vf-vMZM5
#pragma tililix image rocks data znOQZzkIhCGAAhb5rQk50tba29-cb1a69rXvf86L5vS851vetZ1rIc51re9c5rWc5zrWc5FznNZ5zWdBDnIc51vn3ubdxj+I--znJSlKUkplKUIWxj3ve9f3ve+NP-eu
#pragma tililix image rocks data g6BDbe9I0jS96Na1rbXrfca+9v-vOKs5znIQYyEIRBWBAVc5vSc6H2bvdt-Mb1a61XXvadS1rTnNZzrXOb1nIRa5rfOc5rOQ5DnWtZzznNa1zIM50nGc50vnnvd8xyLO
#pragma tililix image rocks data f-KWc5lKUJSlKEYWtTGPevf3-faNvve2VDSjVRzoxjGlL1pcpbXv7bb3vv3vUKdZznIcYxkIRBgmMVb5zWlKX7tvcdqBrVa61X3vbtntpznM51rW+fZrWda5rXOc5pWs
#pragma tililix image rocks data 5znXOZzrWec1rGM5zpItKUvn3vbW5yOP-53OeShKSYSlKEpc5jGMev6Jef2lv9+2m1ktve9KRjSlKUc5ymtbve9uv7-veYU5zkOs5yEIRLDNMVCXpfOz5vt297md6rq6
#pragma tililix image rocks data 1r3t7TOb5zmgZDnWvM5rWta1rOueerWtK5rXNZDrOuc3zWs5FvnN73vz3vbc7jn+5z3veclnMpQhKEJQhjGMev5QhottNrWtu1t7vdzlKU5zo4cxzm2tazauvf-veUU5
#pragma tililix image rocks data znRNZzkIMY0TSghTpbtr3vfu97u1Wtda173t5e+ec97maSEOchFkOtZzrWcneze9b5vWt4yTWdc1zms5DvnOb3573dud5jv-------lnMpSlKEIQtbGPe9f-xobtrd2T
#pragma tililix image rocks data uyEKuYJioQhSlKo5znW3trb3vffveop51vOc5zkIMY0LOhJyDLbbXz3ve6Uc7Wq6173tvfOZjMYxXerOshM9ms61rXMh+zm985velZyHWRaznWtaVznPMs5zm3Oclzv-
#pragma tililix image rocks data ---nP-5mUpSlKEISlbGPe17+E--ttt7bazbJKYxkpOlrVKjRzruperr+ve9-eu173rSshDkIs5EHIUpRiKh7bPtu9KOc6rnV173npXNQQhAABoTm9dt9nM61rXOZJ9m+
#pragma tililix image rocks data c5zeha0LWtaznWuc1vSvOc5tDueSlzn8R53nJc5--+SlKUIQ5jGPa173--97G2ttuzbIQgpTnOd7WuVFzqOZWt7+97d-e0pL5zWkgyFOk6CDIMYypShLevtSlaOc5zq6
#pragma tililix image rocks data 1r23rXMIQAAAAAGMVCVJWl61nPOZ1973M5zmlL3rnOa1nWua1rXPuc5tnveSzzkoS---+S53-+clKUpSxjHva9----977U23tqHpIQhDnOQ52qapSqOdVzr+969-a0xL
#pragma tililix image rocks data 5vOc50FKhCCjGQZH9Sh7823StaXpd1da173XnnMIAAAAAAAAEIylSl85rIt60973vZzzOecpXOczrW9Z1vn3srWh3OeS5yWeW5jn---3n+clKUpWxjHve9-----7aUvO
#pragma tililix image rocks data c50rIQhDnIc50ta1SnOrVzr3ve9da0xFrPak50IQUqCEEIYyIQic555StLXvelNa97dkrnMIAAAAAAAAEAhDS+1pzORK3vn3OcvfOc+zXNa1zWMh0zzm1rW5nuZSlLPM
#pragma tililix image rocks data 2fa1uf---PylKUuc5jHve9-----vb1nOs6DrIc61nIchDva1Souc6ta1rWtda15it7s1Z0IQhCEDGMhDkQnPZ2pWlrOc6jo0xab1rnAzAgAAIQgCEADFQ-NszWvr85T3
#pragma tililix image rocks data ue5e985zfOc8zOM789zm1rZznuc5zmUJze98+Y5-nOSlKUMYxjHve9----3uaznTN5QlOch0nIQhDre1LFRcx1XVrWta61rTFW3ub0oQRBBlQQhEpTnvd0pSLYudTVKU
#pragma tililix image rocks data S971zeEBShABAQhCEITMTPvczWvMu9l3ve97lL3vtOeczeuecytm1pZznOZSzl71rm985Rxz-OZlKUYxjjF9e9-3-73uayHelKAALMhCHOs5DnS1TFRcytXVrrWq1rXW
#pragma tililix image rocks data nN3vvepIdJCPSUh0vfO1KUpFtmxVj8VKe9J1zSAASmCEITGCEzDKVbvcvetKe2T3ve973M02tbOc5nm1oWza0syznOcye973re984WxjnOShKUpc5jF7+9--74e+azkS
#pragma tililix image rocks data 9KjAAiZDnWshDkOlSiqY6rq61rWtVrWtdVpve+9bac5vmUqUJfajqUipr3pT-CEpSta5zeUxTBCEITGMUxjKTbvXr7NK8vSnOe973uXvtnNrWs+2bWtaWcylnOZPe9a1
#pragma tililix image rocks data rTN782tHnJIhmUJc5jePe---qbe+a1kOlKTAAApDrWcZFnW9qjKVerr61r3tarWta6rf3-e9-tpzmlCUJf2jqUUpSbPz+KXpPOc1pIdJghCYITFQgxmKTnvXrzl6357a
#pragma tililix image rocks data 1ud73ve973NrWs21rQlnOc5lLMnvfNaUrWhL82bDkpQlKEJWxjGP----t9e961pIc5wgAACTrWs5znm9qjKpetda1qrnV1Vzq1vdzKX96tXPSlCUpS+2IudSik5TFT5p
#pragma tililix image rocks data OuaylQUIABKUxjEKxjFITbvUnW9a8yzznOWhbPe973ubWta1s5znsoQhDL3vfM5znOda0vhCUJQhCEJWtjGP----uzS+aVnStJzGAABjrO9ZCLepSmKpe9da04zGtdWr
#pragma tililix image rocks data GVrXwQ1dqta0QUqXoQl9uqdSkU2g1s1nOtayFMAAAhCUxioMxSlJfbNmrS977W5znOcspUJZtnvc55nuc5z3MIPTma3zfNa1kJNKVvtCEsylKErWtjGP---+NzfOaznO
#pragma tililix image rocks data c6TBAAAXzOdZDvepijKvWtdaqZiXrO2tXMvWrAUdWta3QVKUoQlKX2UyNsY5F8znOua1lAAAAhCEyFKU1r3rfayudk975SlBUed73kIKja1rZznOc972zXrXOa3zWt6z
#pragma tililix image rocks data kP2aXztCUpQhKUrWtjFMf--GN7fOa0HOc5ChAAACrOQ5Drm1SjKve+tacg5yHO9taudWtAqvWta7WVL0oQhaUvapUcYxzsznOuc5mCEITBCUqFKjZ71rfZTO8zmb5ylm
#pragma tililix image rocks data SlKhLmec5znM5znOeyz2EErnOa5rWt6SESuc3yjLMsyhKUrWtjGMc5-GN73NaUrSt5zoCEwTHOc5Dpe1SmUve+taUs5DnOlLaucxjnGpfVa9mlKSISlKUvspkcc5zr1p
#pragma tililix image rocks data Wtc5lMYIQmKlNs5zmaVznlSu8ll785znOZQVCUs5znOc5znve57KD3znOa1nOtaCJSnL7cjLMpShKUIQtjGI45z2N732a3rShKSHOhgTIIdZzpSpSlXve+tXOQ5DnOlr
#pragma tililix image rocks data XVrVzKUdfVb7S95yISlBRIspULWtZqUrnOc5pQUITJe-Pe97l5zznZXO85JL8yzKUs9zmWcyzmWc5z3Oe9zB75vfZ6znOc5zvTPr7chLMpSlKUIWtjHMY5z+Od33qTkO
#pragma tililix image rocks data t7znOcpglIQ50pUpSlUve+tUIMYxkOl9nOrWrq+rfWr2QhKEIQlKDJSqNrWs1KUvnOc5rGMxpznOEu5nN835za3ec5BMJQlnMpZznOZSzmUswVLOe5hB63pS+ayLOc51
#pragma tililix image rocks data vfnL7WhLMpSlKUpWtjGOc5zn-93t5znIuZznOtBWFIMpEJUqKlUve+tOQQiEHS99nMrWta3u6-nKQUqEJQgqEtUqFrWs1CXzm+a1oGUqZze983rfOc55zbnOc5KUpSln
#pragma tililix image rocks data Oc5znOZSznOcwhnvewVB6bJQmcznOc51zenL8yhLMpShCUpctbmMc5znN97Z6TnIQ51nW8hEpIMZ0JUqKlXve+tOUlZzve97UudWt61vWnmBMxCHzQQZXtVGFrWtZBHz
#pragma tililix image rocks data nOa0oKVM5vTLOXrS+ecwtbnOczKUJSlnuc5zKWc5lKUpZz3uXvhN73pSlazkOdCEpTnPeyhKUIQlKUpStbnMY5znP-3bb0rOQ5zrSQhEpStL0qVGKlXpXWtOUlZCHS97
#pragma tililix image rocks data 0qdWtb1vd1KmMpRUPShUIKVGFrWtZpEzfnuUlEieZvfnOXve+eYQtzmc5zKEJSz3vc5lnOcyzKUpZ73MHvnN71nOhKznOlJ3zz3vewhKUISlKUpSlbnMYxznOfire92y
#pragma tililix image rocks data 95zrOQ5znS+DVKVGKlXpf2tOUlZznOm1ntdVzq3vVzqUYpqUPSpUGxjG1rWtBJ1vf2aUDLPM32hLM5zm+eYQzzMoZ6hOZSz3sM5znuZQ7KEM9zm03ve961rQlrEJS9b+
#pragma tililix image rocks data 5n3uZQlKEJQTmUpSla3Oc5znOY5y2+93vKTrWc6ELel6lNs2MY3df2tV3NJzpW972trVzq1ve9WOYpTU2S1qlRjGNrWs163pehCEITPL5ZfbL5zn3uYSznMpZ7JMoQz2
#pragma tililix image rocks data CO5znMpQhmUs9zLOXvm965zQhjFNfOb+9n3uZSlCEJQlmUJSlK3OYxznOctzlu9a21kvm9KEvelqoWaqNL3df3vavtrWpXOdrurWrq1de96sCxr32fZSo4VGNrWtay0v
#pragma tililix image rocks data yhBUzfmb4QnN75vt3srZ7nmZSlLOZSlIqO5zmEJEhnOe97a1pPm9b0oQViEPzN78573MpSlCEsyzKUpSlK0MchC3Oc5i297s2zVJnPvX5m1rbWaxVL3vq-ve1trWtSlN
#pragma tililix image rocks data r1dWrnVdW7tUYZM0oapWMYjGNrWtayzvghL3znNKUve+ec9tbMudTLkpQhKEJSlmCM57mUoQzKUs95aELPe970oQUqEzm97+97aEMylKWcyzmUpSlKUrWta3Oc5zHOc5
#pragma tililix image rocks data ndu2Tbvc9za1rWixVL3vf3ve169HXtbvd7vWtXVc67tXpSLVKjGl8YpGMbWtaz3vQjOZzmta1vnnPe9s20uvEmUIQhAqJSlLOcyzmUpZzKUs9ta1sznOc3velL5zS9+e
#pragma tililix image rocks data 9zaEpSlLOcyznMpQlK1s2ta1uc5z-Oc5y0N9sqFs5ta1rYiyNL3ximta169733vu++rWtXVc67nUdTFKUpilMUpSMbWtiNppQ-M5znN85vf3Nm2tbmcvTKUIShKEJQzn
#pragma tililix image rocks data Oc5lLMpSgmWc5tnM8zn2b3zm+b3pe+We5hCUpSlLOc5lnMpSlK0OcjG1sc5znOc5z+Lc53Ns7ta1rYiqNIx572ta173v7ve971rWta1c69KOdjFKUxilMUxiMY2tyKsp
#pragma tililix image rocks data fnL55nPL357mMcY53nO5zCEISlKUpSlnMsylnMpShLOc5t3ucvf2b89y96Xve-PZQhKUpSlnOZSlnMpSlLNo4xG1rc5znOc5--+c5bOc2ta0bWjGlI45j2ta173v+9e9
#pragma tililix image rocks data 61rqta1q6lL0jjFHU96jsYxGMcYxGKrTtnL82znO993HHOfhDue5TCCUphCEs5zKUpSlKUJSlKWc95zOc5e9KX5zN75vtnKoQlKUpSlnMpSznOZSla1sRjjlrc5znOc5
#pragma tililix image rocks data znOc5y3LWtaMeWxilMcxi+va1r3ve9rWq61qta1rWjqYxjFKY96jr4xjFI4jGMW2bvuc25znexZz-OShPL5TOuUIQgSEs5zKUpSlKUISzKUs5zzls9y973vznOc5taKo
#pragma tililix image rocks data SlKUpSznMsyzznM9s2zYxpHnMW5znP-5znOc5zmLWtbmOc5ilMYxi+ta1rXve97Wta1qta1rSjnXxjGMexjFL4xilIxjHGMRjjlrb5zkWKxyUoSzOb5ZGOUpSlCUpSlK
#pragma tililix image rocks data UpQlKUJSlKUpSznPOWznNrPhnNoQjG1pSlKUpSznOZQ5a0HvelL7WxTHLW5znOc5z-Oc5znOY5zmMYjGmMXxe9761rWve972ta1rVa1rS9HUxjGMRipjFUxilKRjHGMY
#pragma tililix image rocks data xSmMRjhTI--9AhkKnspSSmEISlKUpSlKUoJhKUpSlKUpSlnOc5zbPewVBSlQtCUpSlKUpSlnvIRa16UEIt77d3SmMQhznOclznOc5znOc5zEYxiqmMXve9761rWve173
#pragma tililix image rocks data ta1rVa1rS9HUxjGMRUphWOxjFKYjGmMYxjHMRxzn+YxiBHpGnspSlCEIQhCEJShKEISlKUpSlKUpSlKWc57nObWta1rWtKUpSlKUpZ5zEWttOb5pGR7W23F1OShDnOc5
#pragma tililix image rocks data yXOc5znOc5zmMRjHFMYpi9KUpS99a173ta1rWq1pS93RxGEpQgpClUo5znRjSkcYxzn+f-z-MYpiEpJTPOZQkmEIQhCEIQhCEpSlKUpQhCEpSlKWc5z3PM85KUpc5yUp
#pragma tililix image rocks data ShCUs54pTbWfOb5pINCU221lMczKXOc5zksc5znOc5zmMWhjGMYxjFKUpS97397Wta1rWtUo6mIxiqEpQhBCsYxRznOpSlKYjjGOc5znOcxjHEjl2UoQlCEIShCEIQhC
#pragma tililix image rocks data EpSlCEpSlCELWhKUpS5zMs8znMpSlKUpQhKWc2Uq03ve970pQMZUPe2McYtnkuctbnOc5znMYxGOMRjGMY4xjGMXve973vrWta1rWtUpSMIKhCEpQlyEcYxjFKUpSlKO
#pragma tililix image rocks data c6Mcc5znOc5znOZzmUJSlKUIShCEIQhCEJQhCEJSlKUJShCUpSlKUpSlKUpSlKWZQlKUpWe170rm980reQYinTazY4tLMuctbnOS5zmMYxjGMYxyUIQhjGMYxe970ve9
#pragma tililix image rocks data -a1rWtapSMIQhBMpSlaWMYxjFIxjilHOdGMYWxjGOcxjGOclKUpSlKEJWtCEIRjCEIQhCEIStaUpShCEJSlKUpSlKUpSlyUoSlKVrTel83rW9Z0pSgYxkPbdnYxCUoSl
#pragma tililix image rocks data LnOc5zGMYxjmMY5zkpQhZrcYxi973ve-vYxrWsYpSMIQhBMJShCEMYxjEYxjGNKOVC1pShKUrWxjGMctCUpSlKUrWta0aUpSMYwhCEIQlKUJSlCEIQhCEJShCUpSlKUp
#pragma tililix image rocks data SlK1pze961rS9J0pQlIxDOm2Y05yUpQlLnOc5zmMYxiXMYxiUpQg1rY4xjF8YpT3vb3zGMYxiMIQhCEJShCEI4pGKlKUpUYqhC1rWtaUpStzGMYxjHOSlKUrWtjGKUpS
#pragma tililix image rocks data kYxxGEIQhCEJSlKEIQhCEJShLlpSlCUpSha05ze9a1rfNJzpQmCBCOm07KxznJSlKUuc5yUscxyEOY5iUpSha1rYxjF-Xpf3uYxjnPYxrEIQhKEJSlKUI4xiMVISpSoQ
#pragma tililix image rocks data ha0JWta1rW5znvYxznOctjmMYxjHqUpSlMY96MYQhCEJSlKEIQhK1rb3vnOSlKUpQhbfZvStazpSdCDnQhDyiIlrbMdyUJSlKUuc5znZYxjHOYxGMIShKEIYxjF-X9--
#pragma tililix image rocks data Oc5jGOfxjEIQhCEpSla0IRxjFKRSlJUQha0ISta1uYxzn-+x73ucxzmMY973ta1qmva9rVI2tCFoQhCEIQhC1rb3vGOWlKUpNta05pStZznOciCEIQj0jEhSrNjzFoQh
#pragma tililix image rocks data CUI4xjnJcxjEpcxiMIShKEIRxj3ve9-nOc5znOYUqEIQhCEIQhK1oQximqUjBKCoLblrWta2Ocxz--4pTGPexjGMYjjHve97Xte97VKYxiOMQhK0pShCEpWtbGMYlK0r
#pragma tililix image rocks data Wtt73pStZznOciCnSRKDoCFKm2tHFpSlKUIxhCEuc5zkE8xiUpWlKUrYxz1-e9-nOc5znIqUqEIQhCEISlJMOIErWqUpFSimCaPMYta2McxjHvexSlKY9jGPUQVnte97
#pragma tililix image rocks data 2te9StKYo50cYxa1uc5znOShLGMYxjGI232zXzWc5zvSlCGpSRZCtKFDW2tGNpSlKUoQhCUrYxznOSxKUrWtK0rY971-e9-nOczzkVKVCEIQhCEIQkQSflEj2r0c5TGF
#pragma tililix image rocks data UYLI4xjFKUxSlKYxilKU1rGMX5Cnve9rVPac5zqUc51MUpHGMYxjEcYtzGMYpjGI472zXzWc5znSlKUIOc5ClaYU52tZyoSlKUISlKUpQjjGMYlKUrWtzGMYx73v--3v
#pragma tililix image rocks data LWtZqlKa+EIQhCEIQkMXBiEjVKVc5SlKjFhjBNilKUjSlKUxjF6a1e96Uv73tVrW4huc51aUpSlKUprGMYxjEaYVHFKUpjGI47t73rWc61kI9JjIIRCEEKUqXpbaLFQh
#pragma tililix image rocks data KUISlCEpQhCOMSlKUpWtjGMex73vf73e7JQhSoQfOdoQlCEIQhBWECEqOtac6lKRpRhjBCx1KUjTGKUxjF739ejnUvrVaudpQhKdWtaUpSlKaxjGMYxjEY4jGlKYpTGM
#pragma tililix image rocks data Y3Z71nOtaFzWcojFIUqDnO1SGttZrGRlKEISlCEoQhKUpSlKVuWjjGMYx7-Oc7a03pTB73ve+ed2tCEIKhjFKU+gQ1avelKUdSlHOpSlKUxj3va1i973vejqXvVzq11Q
#pragma tililix image rocks data VPa1qutUpSlKUpSlMYpSMaYpGlMapTGMR3ab1rOdJUTOQhTIOhCDkIlpUW7ZqmKhCEJQhCEIQhKUpQha1uRjHGMYxj3OctCc5pf3vUpS+drb3CEFKjijlRKIQhac6lHO
#pragma tililix image rocks data dSlKUpSlKYpr3ta1q973vSl70rV1b61W+q1rWtXOdWtKUpSlKYxRzsUpSlMYpT2KR3uc3zWhBVJWk6DFQlCDnQRaUWfOe1MjCEIQhCEIQhCEpQta1uRjjGMRxjnObtOc
#pragma tililix image rocks data 8rXPOXvz3L0v7aEY0xSjoxEIQhuc6lHOpSlKUpSmMYxr2ta1q8aKVS961rWta11qrnOdVzGMc5zqOc6MaUpijqUpSmMYpT3qR3mc3vWhT0pe96QmQtBCoQQ6UJSnPYsj
#pragma tililix image rocks data CEISlCEJSlCEJWta2OYxyMcYjjnOZnOb5zWtZMpS9KUtn3McYxi973MjDIxc696Xxi9PYxilKUpfWq1r4YhiFf1K1rWta1q5znOdVznOc5znUo6NKUpRznUpSlMYpT3s
#pragma tililix image rocks data RVafevShSUMVN6DIShZ0pOhCUpSmWYsVCEIQhCEJSlKEJWtbGMcxizbc5a3OWzl60pWs5JrQlb0pfPNsYximMa951Iqje+MXx68fXxi9HOc6uqudUQhjRF1a1rWta1c5
#pragma tililix image rocks data znVrWtauc5znOo6lKUpSlKYpSlMYxTGMONHvezShiEKY1KCoShK0nIgpSkQ99osjCCYQhKUpSlKUJWtbGMbtblrc5yHOWtZ75nmsgyHIec0pSt8M8xSlKUpRyo0ve973
#pragma tililix image rocks data 968f+jG96Xo51dXq5yBD8Yt61vSta3q6ta1rWtauc5znOo6lKUpSmPe9jGMexHGPONHe97elCFKYpqSletCVnOUpSIROeVKtFMJSlKWZSlKUrWtbGMX3vlrWty1uNbaz
#pragma tililix image rocks data 5rSQ5BCGQ50oTOb897ilKUpSlKYve97497yqfwxim3pSjnVvWtyqve9b0c5zta1rWtarWtauc5znOpSlMUdSmPe973sRhHGPeNHvbby9KlKUprSmOlaUJSUiHzm-NjRx
#pragma tililix image rocks data aUpQTKWZZzKVrWtjF8X3a1m2tzlrWtaz3pKMoxCEIZEERPuZz7ikVKpSl6Yve+MY973ot3hqkpjSjnMdWtdXpe96OdSmta97Wta1Wta1c5znOpSlMYc7GKUpTGOIRGmP
#pragma tililix image rocks data -c7u97tmzVKU1qimIlb3vmhCc5nbLGcxKUpQTKUs5zKFrWxi9MXxi2YQtblrWz173oQgpRjGMYyITOc5z7xSlRpSlKUpe9MYxrWves1rWoSpVKOdet7tjq96Uvf3vaq5
#pragma tililix image rocks data jnVrqta1rRznVc6lI4xjHsYx7lrISqPv-o697Wt2zd2a2zVFKdc5vSlL8znlRscxiUpShKUs5laXOcxi98YvjecvfbnM2t2aUpShCCoQgYypQlac961SoxjSlKUpelMY
#pragma tililix image rocks data x7Wte96jUpQlKqXve9rWv73r3ve9XUcpznMY69aupHFHVc6lI4xjHve-y1oJgVX-f0692tx1qrdtuz3lKd71rSm2czzZSucxznM5lmXOc5znObxi99vbjeIPSm3JQtZ6
#pragma tililix image rocks data UJelD0oKhBSkIRCH5ypUYxjGMXUpSlMY972ve9717bUh6aXvduPe97VLxU5jG2s9a1qYZlKOc20XVrelKcxjHve5yUoSkxn--85zW3o1rbPekpUIQ96Zve-Oe9s1seYh
#pragma tililix image rocks data znOZzznOc5zn+b5i98WahuLQ6hMrQ42z0oQl70lMZiClQgiXvexUYxiqMaUxSlMYiqLve172vXvF8G3u1vve95zbNa1trWetaznewzHOdGEKOr6lMcximPe5LOYQzgMf
#pragma tililix image rocks data -+5jd7xizUpQgpULnOc5ve+2c5tZtuRhznO9--kY85zmMb9i98bu1NsR3tMrWs3vXnQhc8qKEJilIdKXzmxUYxUqMaUpSlMYKhl-a17VdXve1rYxb3te9RTUte988vOc
#pragma tililix image rocks data 5znOdhjOdFqYu1zGsc-zFMexKUpQ5xhv--qkd93vds5e+ee5nPOZze9+bWtaNuWtzPO9-hUYWipSlRxi+MYve0LQb20rWtbvZvS963vegITFOhKZ5sxUYxjGOKUxjGMK
#pragma tililix image rocks data QplL6dr1darr1rWtj2tau1J0Je98+vOc5znOc6TGc6iYupbHsc--lMexyUpW5-7Pf--2N9zm1u973M8vfPOc5tC2bWtjHMc5yWf-wpVu5UqDVMVH2MYxjCkyhnMLQk1u
#pragma tililix image rocks data +5QhKXzzNhjFQQhHvSqMYxjGMY4xjGFFKliv-o6rq1rr3rPz7WtadZKEFOtCczWc5znOc61BZSjbepDHuZ5z-sYxzmMcx-7qf---ub3nfe9tZ755fnuc9znO87xjGKc5
#pragma tililix image rocks data CWf4Uq1rWtbObNiqOMYxbGIQlB6YQglrd9elKEvnNBSoKUY0vQqMYxjGMcYxjCkIS1Rsf3hjtVrrXuZ37WtUU16DlIg5EpechzkOc5ygZGloc4nXrThz-ve97mMYx73o
#pragma tililix image rocks data +----85ze7Wtvue9fmCc973vd2xjmL85nvcKVbuczm+WZznlTI4xZsbSk9KIQhCzVb6tKEIQhCEIQhCEqYqMYxjGNMYxhTEJO1po7t9zNVdrXvZ3rWtXtZ6DnIMhzkKs
#pragma tililix image rocks data 5zkIc5zANiyYQtjWoQhz3ve973sYxj3sR5---89jGLb3vds2haEM53vdr3vjF7+5ztlb7meXvnN75vn3LFKjjDYPzN5EwhBrWK7N6CsQhKWty9KUsZGMYxjGMaYwpiEI
#pragma tililix image rocks data O+xo733BnVdrWsW3rWtXs+yCLOQQiEIUizkGM6zBNiyYWh7Xio573va971Pexj2P4jjn+fxjnN75y1s2ta1t7tZrb3u1vr+5yyrdm+c5vnnqXzfnLWqVHGMNTB6U2hCF
#pragma tililix image rocks data lMV2b2tUptt2elKVGZGMYxjGMcYSUqCoQ-qlWt3zGOdq+sW3rWtXs+xyLOMQhjIQi1nIM5ymZ7Epcxr3C2-73va171KYxj3vf-jGOcpHHOc5a27Wta1rWtjF73vdKff5
#pragma tililix image rocks data bOZznOc5zf3KUzfOb82VGNIxSmCU2hCELNVvucze+27ba1SmMpGlKUjGOOJQMYyHIne1btvtGOdq+tc3rWq3295yHOMZBjGQ6zkIQh1sZ7FpQ1riYf973v+1r3qUxjGM
#pragma tililix image rocks data c5znOYxjGMctGMbWta1rYve971vdBD9snvZzO975pQnL0rOt71vUprYtgmCE5glMIQU6ne973e993FzHUpjFKUjGLCkGMYyHQm1kNtbrWVdq+tY3rWtbtZ6TnOlBCEGI
#pragma tililix image rocks data hCHOc55qd7GEw16EP--73v+1XXvUp7GOc5jHMYxzGMYtGOMWta2MXve971v5pxrkjve9ShCHzSl70kGdJ1vS1toKSlKUwfBKYQbVjsdt3vd3vetda1rFKYwwwRjEIhyD
#pragma tililix image rocks data O+zSts17XVdrWtexrWq-6+bznOchTkKEIxkSlCXqZ7GM817P-f5j3---73ve9rWMYxjHMY5zGIxjHGMWta173ve970v72DjIvuezfZqUJSl6UEGMhF5fazbQSiCUwelM
#pragma tililix image rocks data IQjqrmOY6lKVrWuta1rWsYMEwhjGMYxkIl6UNs9raudXVNe9rWnU61tmoKhJSJKExRle972sd72Oc9zn-Rf-7mMYxjq+-7GMYxjGMYxjGIxjjGMWtHDUXve97qQ1rcnf
#pragma tililix image rocks data 3s5zfZqUJmQhyDGMhzze96UtghCUpSlUWqjWta1rWta1rWuta17WvMMYoyEIMYxkIQh0JfNKVOc6ute9rWnO3a1moKnKRkIMxjGK+b3ud73uc-zn8Fh9gQhCZilRxjHs
#pragma tililix image rocks data Y5jGMYxiOIRji+MWthoxXve97+Ql6Xpn3s5zS2yUJmQYxjGM6zre+yUwhBKUwShSmtpWta1rWta11rVa69rWnFKUYiEGMYhEIUq0Jn1qEKc51dY9rWnO3bObKKhKCjIM
#pragma tililix image rocks data ZgmCF85tp-2sW-bOMf+wITKe9L7NUhUaYxjGMYxyCoRje+LQthqbXve973e96Xpft63zQ+b0oScZCDEIizrnayUphCEIPSmKo2pWta1rWta1rWtde1rzjGKUQhkGMQxC
#pragma tililix image rocks data KYs1lbtqEqU5zr41rWnOa-M7JehCCiGUZ5pCAs325z2sQ5znve0YzHvek6EIKVCDMYqMaYxiUIRje9LQtf3itu1KCES973ze9KXpK+a1oTNYxkEIRJznZTFWgmCXvTBt
#pragma tililix image rocks data o4pWta1dWta1rWuva15wTISUYhiGMQxCKEy1lM1rXvehjHa1rWqMa3OZ2al70IEMpkLKEz82tj-v2hj3teqZi0pSlBSlKRBUKYpqmRxi0IQjG8WtvdqS3vdqUNslD5ze
#pragma tililix image rocks data 9KEpKta1oTkghkGM51rfNrGQhCEJPhCDcXpRzq1rWta1rXXta8wxkJQgYxjEQhBGKEK3oM3LbPelDGU1rWtOY21s5nZBUPSMABkIQZbJbjHOWxz3veYxKClOhCEBKQhC
#pragma tililix image rocks data pQl72upiOJRjGMW2vcqPXre-moalL+7e+YznQND3ofMgxjGNa3vnOzFQgmELWtzGqNSl9mMrWtda1rXveYExUIQQYyDGQhBBGYa5qRa1mvS9LWMxrWNUYqNrPSkJsveg
#pragma tililix image rocks data QiEKMqHwh6lkx---qMMhJSkIRCEFKQhCIet82qdSMYRjGEbWve973ve-kFS21rNSlJzoeNKUkSghCDGIj3vf1pVWhBMLW5zVFHIQ60MZXWtarXWqOMxBSpQIQiFMQhyF
#pragma tililix image rocks data GgqEpRbuWtSmzVMpSmMYo5UW2elCWvs9AxISl75wh7yUc-yOGBMl6UnIkpSEKQhDjGtKUoVSkYxjGCoQpe973vfWr3Uy1lJO9L0neh7xkSQ5zjIQj3pt21mxhCDbb5jz
#pragma tililix image rocks data TkIQ5Dza7WtVrrTsNa9KCtQMQiFKghDlKUw0JK-tmtQidmsdSlMY1qjlNg985vtYpRofPM5ylz6bf-aDjGKlKDnSpJyDEIhDkGdaUIbSkYwjCEIQve973vfXruMa1knP
#pragma tililix image rocks data OaTrOizyEIg6RiGc67Jt3tlUjDGMc5hpzkIghEN22utV1pkWpbZBSoGMYyGKQhSlKgxkJQ96XpK+ebKVSNKYxj3qRa98+vShCEFfOc32lziUx5+hmIelJhzmlKSDGMZC
#pragma tililix image rocks data HGQh1pS2lIxjCMIQpe973vfWruYxrUnPOZznOVDylOghBkOc80vt3bWOxi9Peoo6DkGQhUvm12ta8xm2pa1BUIGIZygAQhCjOkohJe9KZtTOdstjGlMUpjGvUjOaZzSu
#pragma tililix image rocks data aUqbOc87xyEIR-QxkJSlKBHel6ULOgYyEIMh5pS9tMYjGKoQpe973vfWtUUxr0oOtZznOQpRjQhBRjOuc0vz2zVO9i9-GMch0tOciGpS11daqzdmpa1rbIGM6DACQhCH
#pragma tililix image rocks data OUwBPekqX2e9LbZapVKRZTGPec2b3zfOc0ttnud79i3--oYxUpQVL0jIlK3rIUgyEIMZ5rOt6lKVGMYQv6973vfWvUYrbyofOZ1pOs4hIehBRjOua0PtmzVMr73jBKQZ
#pragma tililix image rocks data LWQUyUpbZjtaYrbWqQ1rbEGQpghMYgyHOVBRpehCUvel77PS1VKYYrFMeop70vnPM32zvfbY17--+MYxUISl6UDEUhJvIQZBkOMQzrWdYxoKyOIxpe973vfWvOYrrzFO
#pragma tililix image rocks data 96ezSkISomsoxjItK35z3alMrrzgqIMZLWMZCUpe5jvOVazbNU1rUjGQIAGsYYxkOWbxnQVCUpSic8ve2MaUirFKY1RTbWnOc8273vd097-vMKUxUIS9JzoGIiMzTM6B
#pragma tililix image rocks data lQQYznOs4xEekrKYo6l73ve9-OMjrSlO9KbIMAARFT1AhDOlE5571qnO1rxjHGMiEIKVu0vsxmvKVa1nt2pKCDGgIQqQUYyEWlJBlKhCEvQ988vSpSqUpGNKUpSkW2tm
#pragma tililix image rocks data z7Wtvu-e973nMQUxioRZJ1nOIRU2QghCISQ5xkGMZDnS9BTMo51a1ve9-OYqbUNe95QhAAARFelAxkOhD557ZrnV1rRinIhqUpQVr02ix2qqbZtntal6CEGUKnvIMZDk
#pragma tililix image rocks data Ik5BjKgqEPe9L8vKViqRpFUaRjSlGKVGKlKUp1Ne97TmFQUxikIchDnOgYhpGMYxkIQZBjGMYyHQhCVMdR1K1v7V7sZt70ve9IRBAABjGQUSUoSlL8561rq6rqpkLOhS
#pragma tililix image rocks data UpKy1rZUyunO3uz3lU9BSCGYLznIQhCEKlKyDKVCETe1rcvKViqOphUaUpSlKUc6LqUpTWta9qikFKYyCkOQgxnOQgQkGMgxrIMYxCGMYyJQhLXtvR1KVr7WqsY173ve
#pragma tililix image rocks data 9BShAAJjDQgqUpf3du9s1ztVrqpkLSlBUILvL7NY7WnOjuyXoQ9JyiEYqznIQ50FQ1M0lKVCUze96XvQxkaRpjEIRpSjnUpj2qe972ve9RSSpKpBCEOQ5BkOQpQiGMZC
#pragma tililix image rocks data HGMYxgAIQyHSlLbWvWlKVrfXnMbvc3velKAgAEwSoOdK3v73tt7c51da1qpikIhBSob2b3qZXVWOdiyUpK9JyhC85SHOQ50Fa1qUGKndmoTN6mwUpUYxjTEVRpSlKUjS
#pragma tililix image rocks data lI41rWvUo1BUIKhJCjIQZyHOdBjBGMhUEGMZCiAIQyLS9ts2rV1L1dfXqsvve2telJQBCABkIQR73532zd4c52tIprTDPWhCG2tZ77MM71WMdaz0oSlKDACchSEIRCEp
#pragma tililix image rocks data aYKSmQmz2oTlKFWTGkYxjGMY4pSMYxjGNKY1rVHRa1BXlMhBCDGQ5yHOQ6CmKUohoIMZECAIRCJTO0O2c51L3df2qsduz2tSk4yoCECsoKmc55tZtrRc6uqDLrTmTfPN
#pragma tililix image rocks data rWta1rOZXTmMdZ70qShBghKQZCHIVE3pYYtrJQlDXpTlCCoTHEY4jGMcYxiMWKpSlMYx6jnKSlCElQ9KEIKQhDnIQh1oKUoyoGMgxiEI5yJf3uc2c6lb3rX2tOduc3pQ
#pragma tililix image rocks data chEMCxBikR3ve93a1osdXWvNbjWnKnmb7Qba2YsdrVWOvmaUMMEpgsKMZSHKy3ZsCzeXlKlLWpS1LWoQrEY4xjGMRjGlIxpSlKU15jClSl7ylQtJ0pWMhDnOchFtKUYx
#pragma tililix image rocks data jGR6BCEIi0pXa3M4dX+q3u6+vVZvb0pIQh0BMUITLfPvep3ZtmurrTGeQJmqsVndt2tbNmO1rWnOtN5SsCFBQqQhJSlMxvWAMq0ElKhqVJSlLWtQqMcYxDGMYxGMYqU5
#pragma tililix image rocks data zqUpVhjEQ+aBoQg6VrQdZznOc5DrQUoxiEN5yFKIa1rSm1u0dSmq3u7XtXY3b0nIQiAlQUqHvfPr2qaprVV1rRSxEWuquc69KXtaLq61rWtOi96lNCVCEoKmaCmYpCgh
#pragma tililix image rocks data baCElKhSlJSlLWqjGOMYwmEI4xjFIqUxjHUpVhijI96BJSlaVoIdJznIQ5yLSQhCDGMY3nQUc5rW-Pe4c52tau6vteq6zXnOcphoQm3e7fOzbKYpqna1rWtVdXVaucxj
#pragma tililix image rocks data nOc6uta1rWtac2ymMChB0oMUqEIa3bDMhJ6UlKpSkKS+dlRxjFrYtKEYxjHGMUixjHUpVjCDS1KCpShCUoIRBDnIQhBjIchEnIMQ1kKQievfbPc2c52ta1Wvta05imta
#pragma tililix image rocks data YxznSlD7bm9rWqU1sa61qta11Wta11WrnVrrWta1rWtadFrDGCU70FMgqbd2wzIqtnLGIKqKlNS+b1Y9-kElhK1sRjGMaUo5jnUpRiDkQ8pUpSh6UHQRCEJIchBjGQhz
#pragma tililix image rocks data kGMQzkIlKOvfnPc2pSmta1rXta9VzFKYVKUpSlKXvfbdmqU1tNa1V1NarWta11rWta1rWta1rWtac7DDMMhCClKlCHzaxlkptlgTILZu7WtZrce9iySDRKEOSxGMYxpR
#pragma tililix image rocks data znOpRjCDI9BUJQlKCoIhCEpQQgxjGMhCjGISDkIl6Z2fa3c2pStda17Wta1dzmMU1qUrWl857s1t2tvStdaopXqU1Wta1rrWta1rWta1rWtec7CmMMUqEIQkpUJQptkp
#pragma tililix image rocks data swxmKTu1rbztrfe5ZL0vhBUJSxjEY0xiKnUppzEEO8pSoKhCSpSgpEEOQhBjGM5RjGIYxkOl755hbOc7vrWta17Vda1qrmNs3dnznN792a2973rWtdaiqnqV1Wta6rrW
#pragma tililix image rocks data ta1rWta1rVdec5SmBMgiUpSgqEJfZ6k5sxirWa2zbbzbHv+xZ6UwSi3LYxjGMYs1JVUpRzEFOkqGFKhKUvSlCCFOcgxkGRJUlEIYhkfN885z3uc7pfWta1r1a+1rTmN3
#pragma tililix image rocks data ve8znu27NU5zqVrXWtarr2ta1quta1rWta1rWta9rVXeq5SmGYlCGpS2yENSlCFZe21u9ai282s3HvctZ8IJSm1sYxjGMJSlBW0pSjEISgxjFQlKUoRBKDkIQYhCEIQz
#pragma tililix image rocks data CEIZ0rXOc5573Oc2U6tda1r3nX9rWnOdfbbW3Zu3Oc51a61Wta1rrWta1rWtajHHta1rWtaxrWq605SlKUhJUJShKH7alKUPfa2e9spW+ts3HvYs9L3wlaEIxxhrUJSl
#pragma tililix image rocks data BWxpSjlJSkwDMQlCXoS96UEGMZBjEIQhCEMh3pTPOc97nOc2c52ta1r3tV1rWtOc51N7bejmOdWutarWta61rWta1rWtKSlCce9GmtRRTWta05ilIYxJUWQZCU77mzUv
#pragma tililix image rocks data a229221u7JS33vYe96UvhCDWtUpSEJShKEti50WpSlRmKKlKEPSkojIKQhCEIM4xlKRK3rSmfe9znOc2c51da1r3verXVdaq5znOc5znVrrVa1rWta61rWta17Wte9qK
#pragma tililix image rocks data Ux9hkfRGr2ta1pzGFYxqUqYpSX9zns7NtznbN3vbbWS3+Ocg+aUvRCLWqU1ByIQg6UtU51mtaptlJKVBjIKUpUpSlKDkINBCoSmc1vWmc89znM82i6ta61r3te1Wta1r
#pragma tililix image rocks data WrnOrWtdVrVznVrWuta1rWta1r2ta1r3rFV9SPeLH2q1rrTmMYxVmlM21s9al77Wt3m7W3u1rWQnloWS+aXpTBSEKakhEtQlKWti5zbWaprVIQUxioQpr3ve96UoIQ6U
#pragma tililix image rocks data pQ-M0vemdrSznM82pStda173r69qta1rWta1rWta1cZjq1rXWta1rWta1qnta1rWvYLCCIfjHVaudXWnMdFUMtU2z52alNrW53drR3a1tpHb8IQs9aUpgpCENaQhLNQl
#pragma tililix image rocks data KLNU5zbba2ymqQUyEITac5vek6UpWtb3pTnOXvfnvbdlnNrWpTWta1q-vX1qtXOdWtdarWta1dXWtarrWta1rWta1rEde972teihMIQ5H2quc6utOZGzX2tZ882zbNrW
#pragma tililix image rocks data 5vebKi1KcvJmyEvS9a0wQVCE2SMh3oKlCEqU5zd7baymtYq1kpTNL5vSlKUvet71phnPczz3ubWhnKX2xSmta1q6v7pqta1rWta1rWta11rWta1rWta1rWta1rzne17W
#pragma tililix image rocks data ta1EqEptjGq1ZStdaq5zW2tmc85nntuc3bfVK49aXpQ9KUpe+b4KU85EpOQqCoegpUqU5zm2tuzWsVC1pze9M8zel6UvfN6UvtbOe2n3NmoRZ6LWxSldavryrbjqta1r
#pragma tililix image rocks data Wta1rWta61rWtarrWta1rWta1rWve9rWta1r0bWVmEa1YrVa1rVzrWe9755fa1uctbcY44lKUpSlKU5el74Ia9BFkQhCEFQhKEpVSlab3uzWttBKXvS+eZze96bWfN85
#pragma tililix image rocks data zzm1svSudnve99svbe+ta1ryi23qta1rWta1rWtda1rWtarrWq1rrWta1rWve1rWtRxjEEIRDKGOqpVa1rrTqbtB885ta1t7tvsaYalaUvS-KU5KnNkoOghDpQl+XlKV
#pragma tililix image rocks data KUpbjWquxvEWtbazUwSm1pzfbOc2nPvZvfZ8MvQl73ve+2bPbe+ta1r10w3eta1vWta1rXWta1rVaudVzGOc6uta1rWva173oplAiI0pGcyKdFNK11rVXOjHFpzzbO97
#pragma tililix image rocks data pvbqRsk50vTPr0vfZ7UFekh1pfnM3pKNDUJfSmvOdSkbWjazbWs97XpS+2bWe+a0oS9L5zylaUpTa1rPbe+ta97Xmw3eta3Veta11rWtVc692qU1rWMa2jq6q51a1rrX
#pragma tililix image rocks data qIQhGPa1pVrQgkpXa1WtdVdSkbWza28O1rVcNShJzoTl6X969KUpnZ73vzaDUPQVCUvnSuveq51LWtblrWtm1mte+1rPe970pe+c3vnN6X2fm1nvbf3vXvXXvWtet73L
#pragma tililix image rocks data fVa61rWqurfb0zelSmtU27naq51a1rXWtRjj2ta1q8aatBIx6rWutarVzqYpjeK61rWvQS9KXoS9b3ve9KbWtnubWahCCpQhrX2jjWta1VzqUxznLQba1m2s1tntbbNk
#pragma tililix image rocks data pa+0Hzm977Wtm1nvb697+cy9723et73UjdL31rVa33tp0ve1qlNapTnOrWtda1rWte-7Wta1rUY1rSMCq051dVc5znOc6uta1qlMKe9L0EIRbyDGRCbNQ+eYFKUpU5ap
#pragma tililix image rocks data r7OcpWqUdSlKOdjnOWs1rbWtFtrWtaz3vfZ73znPOc5zm1rJxe973uUaUp3e943wVu8U1rVKXahCEpa1THNapVHOrW+ta1rWMRpjGtU1rWoRrWtEog51a1c6ta6q51da
#pragma tililix image rocks data pHGIoS2CSEIQ5CPSlL7WK22bFVaDbZs1KWuoU1HUpTFKYo5zoxxu1rYxizbWtvdnvtl755nPOc5ta1rK3u96UuoZEb3e96Ww1W931qrWtUhCEKYxjGMUxTnOrq+ta1TF
#pragma tililix image rocks data mtbGMYxpTWsQxR1IIgmNa1rrWta1Wtda1RscJQmD1rOc5HyhBKW2K3u+2tZ7Xwzl6M4UWlKUpSjnUxRznMY5SouUqMbWta1rPtl6Z5zPPc5ta0Y23azaXvdQxpza970b
#pragma tililix image rocks data ZVu31q7Xta9qEMMZCmFKxjHOrrXvajab2we2ELbjSmtYhbGOKVhrnOdXWta1rWta1rEbWwlLznOcaM2tZJUtSrdu7slL3ts95cpG2lKRpSjmOjGlKYcxjoxjGKlKja1r
#pragma tililix image rocks data PfZKZ5zK2c5spio2s1rW3ve9FKtu973vZqs81q7WtTtpWMMxCEIKxTbu1rXtRhab4PelCE2tzGNa1jGMYVRSnOrXWta1rWta1rVE2-ZAyJS9NsYxiyEJVa0Lby9M52el
#pragma tililix image rocks data 40FVGMYxjSlHMjGKkRi6MYxjjGIqVG3M5tZ9rWlbOYQiZWMQg1rb3velfevvd6Xve8W29dSmtU1SmMYpCEoKxjbu1rWqNhB6UpShCUtbveKU1rEeYtRTPVrrWta1rWtV
#pragma tililix image rocks data i7WlJbAhLWQlqlMUrHEvQmFmtta2d7ak5I0cpRYxjGMYqUqKhqjGMYxjGOIxjGHM2ta1rWtzkVRjiMYQg1rb3vdsdevazb3ve99t9RDbNQpqmKu1CGpKxirurqjovSlB
#pragma tililix image rocks data UIQhMEoSneI0rrSoWhaxYurrWta1qkYqsp3sJQkibNU1BUIKZilNsVCFKVGELbtY6q1Y0aKRUpSoQUxUIRgmEIxjGMYxVGMLZty1rWxiKoxjGMIQg1rb3vfam2a1trKa
#pragma tililix image rocks data 299tvRTXoQhrbt21CdpYxm90pi1nrShBSlQlCUoShMIxc7WsYxztkqrrWtUU1qWtPNqrQSckItipBEIQhClKUpKUpTCEIQggka1ogcaOcpBUQxFUYxjBCoxjGMY4jG0L
#pragma tililix image rocks data WtZtoRjGOMYjGMYQfZtL3ve-vf97290vfG92vdSkII+yqb21KWtUZX94a1SnpQmySmGhKE2elMMYo52ta1znO41rVFIQhL0kI9KEpehEY0Uo5DoOdCFIKZlrQhC1rQel
#pragma tililix image rocks data LaUoiGKY1FWFGYqMYqjGMYxjFSoxjCFoWxa0YqjjEYxjGMIQa2l73vf3ve9e+73v6+92ve7EPQh6m7s172723e8KKUpUpQ-tjDKlaBKemELYi51da1yPP61pyDoIQqCD
#pragma tililix image rocks data I9KU8tCLotQlZCHIQhEMYxmIqa1LWqTbDWpQmGMY1qNIsVGKlRjGMYxjBSlKjCClRjzmIqUqMYxhCEIQbe97uv6-veve973vf177bfzlNShCW7a3e7T31qlIQUqUIS9B
#pragma tililix image rocks data SlQtaUJhCELRbFjq61FVNa1UxUEGQgyHIlKG4x9xlbSchDnIQhEFYxjoxjZSWti2MYpQluMYo51MYxikYxjaKlQhCEFKRCClKVCWIxUqMYxhCEIQve973vf3ve9e9-Xv
#pragma tililix image rocks data e96X2qN6Nag6ENVve22ttSlFQhD0oSkqEIQs6Hyg974KbGNKaopzta0wyEIOcgxnKhKGx9p0SmehCCEIQhCEKYzFKjSkY4xFWIpg22OKdXWqUxjGMYxjGIxhCErQhCEI
#pragma tililix image rocks data KUqEYxjCMYxjCEIQje963v73ve96973ve970vRUb3upDUtU3e1NbFzWlIhKkIS8iEpQc5Eye97yohC1sa0xzta0YpBkIcgxDCVKbY85WRiSpKSlKQhCEIUqGoZTVIqxe
#pragma tililix image rocks data mlFtZTeY1qjqe1jGMYxjGMYjjGMYxCEIQhCEYxgiEYxjCEIQvetb3vf3ve9e97+97173pe7WMvdSmtbdrVMU5zClIlTFISshEEIQgxwS9MIQhC1sU1RkdecEpyEGQgxi
#pragma tililix image rocks data Gl77Y05r1oQpiklMYpyEIUqEoKqlKKVelIoUpVsYpSqmY97GPe1r3ve972OYxiMIQhCMYqUMsIxjCEIQu6973v73v-973r0v73veve-rsY693KUptN0c5TClKkpmJQma
#pragma tililix image rocks data UEIQhUSetL3vhC2MUprWtaUYpzkIM5xjJN77Uo6z0pSUxUHQUqyDIUw0JKxVNUYqNKKc50cYjTCFc97HvRYpSoxpilIxVGzVRjGMYqUxEYxhCEIQve9-e9736OYxir3v
#pragma tililix image rocks data 73r39e97+up173pe9HY9dpUFKUZUJSlKVpQh6UoIl73phC1oxprWtaUopilKUqEnPN9m0pHb7QskxjIOchCEOUIypSpSnV05VMIU5imtj6Mfe97-GqQlCGttuzWqS96m
#pragma tililix image rocks data qVGMYxipioQhCEIQve-ve97zlKUpr23vv173v6970veNL3ve96U1pqDFKQpSISgpUITCyClKMr3pS+ELUprWtaUlRggCEJUrXPOW0dHb7Nec5TFXM5DpOgoxoehSlMdr
#pragma tililix image rocks data GMRRFTVIbFVNax-lnvWla5rWshHvS9CUtUqMYxjGMYQhCEIQj73ve95TLPe+c52b73vXvf173pe9-eve9-e1q7TBMUpSlKUpUIQlJRoSISYJg+EI0xTWtUQlqmMMEyDr
#pragma tililix image rocks data RPObNZaz7JScZyhM+z0lGgoxlQQioxYzWqUiprWtUqP8M5az1rWc5yEIQYyPS9KUvapkYxjGMVQhCEIQ573veuptnvXNa+93u-ve9e973ve973ve9-e1q7UlCUhSlKUp
#pragma tililix image rocks data SlKUpRoQMZUpSmEI0jTWtRQlrWqKWE1ofnPdsZt77PecZEDGUxUlGgpSFEUhVN2Y2q1c7GMe-ZEY4-CT3rOQhyEIQgzrOUr1pS0rIxjGMWFhCEIQ573vXa983rXOfZ97
#pragma tililix image rocks data 22-e96lL+ve9KUve9-e1rbUoMU5ClKUpSlQlKEIKghUJQlKYWxGmtUYlLWqQh73ptve8Gj173vOcYzkIUISESgpSDEMhSpbRTHVq5zqYvjGP-tCU5rIQhCHOMZDpKEJi
#pragma tililix image rocks data ES8plRjGMYqKqEIQ573vKa961rWufVzn2dt3ve973ve970velL+1rdkpQRKSoQUpTFKVTFIKUpSwQl6YNtSmtac1rVKe+CUta2-nO7mdrJOcgyDIUICkQlATFKUxikKq
#pragma tililix image rocks data 9GV1VznUpT3-YhLL1rXM5CHOMYxlCAIyEO96mRjGMYxYyUYR9713be+Zzv2k81rXOa373u9-Xpe973ve97+1re2vecYylKUpSlMVDFIKUoxFRCCUwbRznOq5Sm23ZrWt
#pragma tililix image rocks data ZTWqd7PNmpOcZBjIUwQlQlQQMUoISkGVTGGrqlHOxSmI8tnL1oK9Z1rWRKSgCYxSEOh71KjGMYxiqMYx97zmNSt6UN2ghznWtZz5n3dqXve973ve97+1qlmtaUZUFKUq
#pragma tililix image rocks data FFMVDGFKhJRGhCEIQbGla1rVyt73e8Wqr7+sd73uUnWQZCDIQpgGS1gQmYoIDIKUpmMZXWqUx72Mea+1ggAExkoMZBQAY0JSkIR71RhCMYxjGMYx97zmNWtZyIOchCEI
#pragma tililix image rocks data c5znPnO7uv6970ve9731qtGtaUxUFKUqFGMYrDGQVSDGhCDbWbGmte1rWtYvejnO173t9n3qznWQhCEGMoQmIgoRGYwwAFKVjGMcymMepT3sai2xQhCAAAAAAAAACEIR
#pragma tililix image rocks data pISc2xjGMYqjGMYtve7mWmk5yHOcgyEIc5CHJPPd3d71L3ve97317VLWapSGoKgpTGKxjDGMYxTMtN7Yxa6tff9rWta1rVa6172t5fOyCHOQhCDGIQTDKRBgCYYIADKY
#pragma tililix image rocks data zGMYx2Nao6mve82yAACEAAAAAAQgCwACnIec7UopkYsVGMYtve7nNmk5zkOQhCHIQhBnOted7dT1KXve9b+97VN2a1TSsYYxjGMxhjBCEximfOdoxi5zta051fVrqta6
