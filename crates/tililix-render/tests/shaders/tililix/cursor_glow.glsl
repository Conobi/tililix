// expect: builds
// A soft glow around the cursor.
#pragma tililix

vec4 cursor(vec2 fragCoord, vec4 picture) {
    vec4 quad = tililixCursorMoved;
    vec2 centre = vec2(quad.x + quad.z * 0.5, quad.y - quad.w * 0.5);
    float d = length(fragCoord - centre);
    float glow = exp(-d * d / 400.0) * 0.4 * float(tililixCursorDrawn);
    vec4 light = vec4(vec3(1.0, 0.9, 0.6) * glow, glow);
    return picture + light * (1.0 - picture.a);
}
