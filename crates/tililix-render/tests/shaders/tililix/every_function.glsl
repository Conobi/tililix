// expect: builds
// Every Tililix function at once, reading every member of both Tililix blocks.
#pragma tililix
#pragma tililix buffer A size 4x4 precision 32
#pragma tililix buffer B size pane precision 16
#pragma tililix buffer C size 512x512
#pragma tililix buffer D

float probe() {
    float s = dot(tililixPaneRect, vec4(1.0)) + dot(tililixPaneContextColor, vec4(1.0))
        + dot(tililixTabContextColor, vec4(1.0)) + dot(tililixCursorMoved, vec4(1.0))
        + dot(tililixTabSize, vec2(1.0)) + dot(tililixCellSize, vec2(1.0))
        + float(tililixGridSize.x + tililixGridSize.y + tililixCursorCell.x + tililixCursorCell.y)
        + dot(tililixClickPosition, vec2(1.0))
        + tililixTabTime + tililixTimeDelta + tililixKeyAge + tililixOutputAge
        + float(tililixOutputRate) + tililixBellAge + tililixNotificationAge + tililixClickAge
        + float(tililixMouseButtons) + tililixSizeAge + tililixCellSizeAge
        + float(tililixMaximized + tililixScrollOffset + tililixScrollbackRows + tililixAtBottom)
        + float(tililixTitleHash & 255u) + tililixTitleAge
        + float(tililixTabNameHash & 255u) + tililixTabNameAge
        + float(tililixDirectoryHash & 255u) + tililixDirectoryAge
        + float(tililixDirectoryWorld + tililixDirectoryDepth) + float(tililixDirectoryTail & 255u)
        + float((tililixDirectoryNames[0].x ^ tililixDirectoryNames[1].w) & 255u)
        + float(tililixEdges + tililixNeighbours + tililixPaneCount + tililixPaneIndex)
        + float(tililixCursorDrawn)
        + float(tililixBufferFrame.x + tililixBufferFrame.y + tililixBufferFrame.z + tililixBufferFrame.w)
        + tililixLoadTime;
    return fract(s * 0.001);
}

vec4 bufferA(vec2 fragCoord) { return vec4(probe()); }
vec4 bufferB(vec2 fragCoord) { return texture(BufferA, vec2(0.5)) * 0.5; }
vec4 bufferC(vec2 fragCoord) { return texture(BufferB, fragCoord / tililixPassSize); }
vec4 bufferD(vec2 fragCoord) {
    vec2 uv = fragCoord / tililixPassSize;
    return texture(BufferC, uv) + texture(BufferD, uv) * 0.5;
}

vec2 moveLetter(ivec2 cell) { return vec2(float(cell.x % 2), 0.0) * probe(); }

vec2 warp(vec2 fragCoord) { return fragCoord + vec2(texture(BufferA, vec2(0.5)).x, 0.0); }

vec4 background(vec2 fragCoord, vec4 picture) {
    TililixCell cell = tililixCell(tililixCellAt(fragCoord));
    vec4 rect = tililixCellRect(ivec2(0));
    float styled = tililixCellStyled(cell, TILILIX_STYLE_BOLD) ? 0.1 : 0.0;
    vec4 d = texture(BufferD, fragCoord / iResolution.xy);
    return picture + vec4(cell.bg * 0.1 + styled, 0.0) + d * 0.01 + vec4(rect.x * 0.0);
}

vec4 cursor(vec2 fragCoord, vec4 picture) {
    return max(picture, texture(tililixCursor, fragCoord / iResolution.xy));
}

vec4 front(vec2 fragCoord, vec4 picture) {
    vec2 uv = fragCoord / iResolution.xy;
    vec4 ghostty = vec4(iTime * 0.0, iMouse.x * 0.0, iDate.w * 0.0, 0.0);
    return mix(picture, texture(tililixCursorLayer, uv), 0.5 * texture(tililixText, uv).a) + ghostty;
}
