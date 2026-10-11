// expect: builds
// No marker: a Ghostty shader whose helper is called background().
vec4 background(vec2 uv) {
    return texture(iChannel0, uv);
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = background(fragCoord / iResolution.xy);
}
