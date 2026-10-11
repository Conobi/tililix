// expect: builds
// Tints the letters warm and leaves the rest alone.
#pragma tililix

vec4 front(vec2 fragCoord, vec4 picture) {
    vec4 text = texture(tililixText, fragCoord / iResolution.xy);
    vec3 warm = picture.rgb * vec3(1.0, 0.85, 0.6);
    return vec4(mix(picture.rgb, warm, text.a), picture.a);
}
