// expect: builds
// A vertical blue gradient behind the text.
#pragma tililix

vec4 background(vec2 fragCoord, vec4 picture) {
    float t = fragCoord.y / iResolution.y;
    return vec4(mix(vec3(0.02, 0.05, 0.10), vec3(0.05, 0.20, 0.35), t), 1.0);
}
