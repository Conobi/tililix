// Paints the current cursor rectangle magenta and the previous one green over the scene, so
// an image shows where the cursor uniforms point (y up; xy is the top-left corner).
bool inside(vec4 rect, vec2 p) {
    return p.x >= rect.x && p.x < rect.x + rect.z && p.y <= rect.y && p.y > rect.y - rect.w;
}

void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    fragColor = texture(iChannel0, fragCoord / iResolution.xy);
    if (inside(iPreviousCursor, fragCoord)) {
        fragColor = vec4(0.0, 1.0, 0.0, 1.0);
    }
    if (inside(iCurrentCursor, fragCoord)) {
        fragColor = vec4(1.0, 0.0, 1.0, 1.0);
    }
}
