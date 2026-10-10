// Second pass of a two-pass chain: halves the colour of the left half, so the image shows
// the order of the passes (invert then halve differs from halve then invert).
void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec4 c = texture(iChannel0, fragCoord / iResolution.xy);
    float k = fragCoord.x < iResolution.x * 0.5 ? 0.5 : 1.0;
    fragColor = vec4(c.rgb * k, c.a);
}
