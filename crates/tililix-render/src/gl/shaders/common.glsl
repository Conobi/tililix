// sRGB transfer functions and luminance shared by every stage (Ghostty common.glsl).
// Colours are linear unless named otherwise; alpha is premultiplied throughout.

float linearize1(float v) {
    return v <= 0.04045 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4);
}

vec3 linearize(vec3 srgb) {
    bvec3 cutoff = lessThanEqual(srgb, vec3(0.04045));
    vec3 higher = pow((srgb + vec3(0.055)) / vec3(1.055), vec3(2.4));
    vec3 lower = srgb / vec3(12.92);
    return mix(higher, lower, cutoff);
}

float unlinearize1(float v) {
    return v <= 0.0031308 ? v * 12.92 : pow(v, 1.0 / 2.4) * 1.055 - 0.055;
}

vec3 unlinearize(vec3 lin) {
    bvec3 cutoff = lessThanEqual(lin, vec3(0.0031308));
    vec3 higher = pow(lin, vec3(1.0 / 2.4)) * vec3(1.055) - vec3(0.055);
    vec3 lower = lin * vec3(12.92);
    return mix(higher, lower, cutoff);
}

float luminance(vec3 lin) {
    return dot(lin, vec3(0.2126, 0.7152, 0.0722));
}

// Straight sRGB colour with alpha, 0..1, to premultiplied linear.
vec4 load_color(vec4 srgb) {
    return vec4(linearize(srgb.rgb) * srgb.a, srgb.a);
}
