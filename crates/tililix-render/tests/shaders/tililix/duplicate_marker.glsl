// expect: invalid: line 3: #pragma tililix appears twice
#pragma tililix
#pragma tililix

vec4 background(vec2 fragCoord, vec4 picture) { return picture; }
