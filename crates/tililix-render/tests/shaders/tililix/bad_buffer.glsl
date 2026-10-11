// expect: invalid: line 3: expected #pragma tililix buffer A–D [size pane|WxH] [precision 16|32]
#pragma tililix
#pragma tililix buffer E
vec4 background(vec2 fragCoord, vec4 picture) { return picture; }
