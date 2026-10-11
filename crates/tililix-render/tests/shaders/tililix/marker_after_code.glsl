// expect: invalid: line 3: #pragma tililix must come before the first line of code
float gain = 0.5;
#pragma tililix

vec4 background(vec2 fragCoord, vec4 picture) { return picture * gain; }
