// expect: invalid: line 3: a fixed buffer is at most 512×512
#pragma tililix
#pragma tililix buffer A size 513x32
vec4 bufferA(vec2 fragCoord) { return vec4(0.0); }
vec4 background(vec2 fragCoord, vec4 picture) { return picture; }
