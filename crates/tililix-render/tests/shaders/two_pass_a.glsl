// First pass of a two-pass chain: inverts the premultiplied colour, keeps alpha.
void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec4 c = texture(iChannel0, fragCoord / iResolution.xy);
    fragColor = vec4(c.a - c.rgb, c.a);
}
