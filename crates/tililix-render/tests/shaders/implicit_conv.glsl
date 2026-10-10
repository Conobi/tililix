// Implicit int-to-float conversions, common in Shadertoy ports: desktop GLSL accepts them,
// GLSL ES needs GL_EXT_shader_implicit_conversions (ES 3.1 and later).
#define STRENGTH 2

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec4 scene = texture(iChannel0, fragCoord / iResolution.xy);
    float dim = 0.25 * STRENGTH;
    float band = mod(fragCoord.y, 4);
    fragColor = vec4(scene.rgb * (1.0 - dim * step(2.0, band)), scene.a);
}
