// Shows the uniform block as eight vertical bands, left to right, so an image catches a
// member read at the wrong offset. Every member of the block is referenced.
void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    int band = int(floor(fragCoord.x / iResolution.x * 8.0));
    vec3 c;
    if (band == 0) {
        c = vec3(iResolution.xy / 1024.0, iResolution.z);
    } else if (band == 1) {
        c = vec3(fract(iTime), fract(iTimeDelta), iFrameRate / 120.0);
    } else if (band == 2) {
        c = vec3(float(iFrame) / 255.0, iChannelResolution[0].xy / 1024.0);
    } else if (band == 3) {
        c = iCurrentCursorColor.rgb;
    } else if (band == 4) {
        c = iPalette[1];
    } else if (band == 5) {
        c = iBackgroundColor;
    } else if (band == 6) {
        c = iForegroundColor;
    } else {
        c = vec3(float(iFocus), float(iCursorVisible), float(iCurrentCursorStyle) / 4.0);
    }
    float rest = iChannelTime[0] + iMouse.x + iDate.x + iSampleRate + iCurrentCursor.x
        + iPreviousCursor.x + iPreviousCursorColor.x + float(iPreviousCursorStyle)
        + iTimeCursorChange + iTimeFocus + iCursorColor.x + iCursorText.x
        + iSelectionForegroundColor.x + iSelectionBackgroundColor.x;
    fragColor = vec4(c + 0.0 * rest, 1.0);
}
