// Bloom-like glow whose sample table uses a C-style initialiser: GLSL 4.20 and
// GL_ARB_shading_language_420pack accept it, OpenGL ES does not.
const vec3[4] TAPS = {
    vec3(1.5, 0.0, 0.5),
    vec3(-1.5, 0.0, 0.5),
    vec3(0.0, 1.5, 0.5),
    vec3(0.0, -1.5, 0.5)
};

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 uv = fragCoord / iResolution.xy;
    vec4 scene = texture(iChannel0, uv);
    vec3 glow = vec3(0.0);
    for (int i = 0; i < 4; i++) {
        vec4 s = texture(iChannel0, uv + TAPS[i].xy / iResolution.xy);
        float luma = dot(s.rgb, vec3(0.299, 0.587, 0.114));
        if (luma > 0.2) {
            glow += s.rgb * TAPS[i].z;
        }
    }
    fragColor = vec4(scene.rgb + glow * 0.25, scene.a);
}
