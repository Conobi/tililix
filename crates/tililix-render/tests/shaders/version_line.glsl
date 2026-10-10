// Sets its own #version: refused, the prefix owns that line.
#version 330 core
void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = texture(iChannel0, fragCoord / iResolution.xy);
}
