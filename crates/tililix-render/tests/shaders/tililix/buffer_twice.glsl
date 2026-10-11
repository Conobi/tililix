// expect: invalid: line 4: this buffer is declared twice
#pragma tililix
#pragma tililix buffer A
#pragma tililix buffer A size 8x8
vec4 bufferA(vec2 fragCoord) { return vec4(0.0); }
vec4 background(vec2 fragCoord, vec4 picture) { return picture; }
