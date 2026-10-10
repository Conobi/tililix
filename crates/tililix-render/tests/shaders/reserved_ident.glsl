// Uses the identifier prefix the shader prefix keeps for its helpers.
float _tl_gain = 0.5;
void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = texture(iChannel0, fragCoord / iResolution.xy) * _tl_gain;
}
