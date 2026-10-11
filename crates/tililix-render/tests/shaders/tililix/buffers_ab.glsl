// expect: builds
// Buffer A keeps a counter in one 32-bit texel; buffer B fades a trail of the pointer.
#pragma tililix
#pragma tililix buffer A size 1x1 precision 32
#pragma tililix buffer B

vec4 bufferA(vec2 fragCoord) {
    vec4 last = texelFetch(BufferA, ivec2(0), 0);
    float count = tililixBufferFrame.x == 0 ? 0.0 : last.x + tililixTimeDelta;
    return vec4(count, float(tililixBufferFrame.x), 0.0, 1.0);
}

vec4 bufferB(vec2 fragCoord) {
    vec4 last = texture(BufferB, fragCoord / tililixPassSize);
    float near = 1.0 - smoothstep(0.0, 24.0, length(fragCoord - iMouse.xy));
    return max(last * 0.95, vec4(near));
}

vec4 background(vec2 fragCoord, vec4 picture) {
    float pulse = fract(texelFetch(BufferA, ivec2(0), 0).x);
    vec4 trail = texture(BufferB, fragCoord / iResolution.xy);
    return vec4(mix(picture.rgb, vec3(0.1, 0.3, 0.5), 0.5 * pulse) + trail.rgb * 0.2, 1.0);
}
