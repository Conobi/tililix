// expect: invalid: line 3: unknown #pragma tililix `bufer`
#pragma tililix
#pragma tililix bufer A
vec4 bufferA(vec2 fragCoord) { return vec4(0.0); }
vec4 background(vec2 fragCoord, vec4 picture) { return picture; }
