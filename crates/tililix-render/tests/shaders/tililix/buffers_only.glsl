// expect: invalid: a Tililix shader needs background(), moveLetter(), warp(), cursor() or front()
#pragma tililix
#pragma tililix buffer A size 2x2

vec4 bufferA(vec2 fragCoord) { return vec4(1.0); }
