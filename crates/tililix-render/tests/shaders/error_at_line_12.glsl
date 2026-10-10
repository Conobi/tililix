// One deliberate type error, on line 12: the compile log must name this file's line 12.

float luma(vec3 c) {
    return dot(c, vec3(0.299, 0.587, 0.114));
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 uv = fragCoord / iResolution.xy;
    vec4 scene = texture(iChannel0, uv);
    float l = luma(scene.rgb);
    // The next line assigns a vec2 to a vec3.
    vec3 wrong = vec2(l, l);
    fragColor = vec4(scene.rgb * wrong, scene.a);
}
