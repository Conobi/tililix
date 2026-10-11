// expect: invalid: line 3: buffer B is declared but bufferB() is not defined
#pragma tililix
#pragma tililix buffer B size 8x8
vec4 background(vec2 fragCoord, vec4 picture) { return picture; }
