// expect: invalid: line 4: a Tililix shader cannot define mainImage
#pragma tililix

void mainImage(out vec4 fragColor, in vec2 fragCoord) { fragColor = vec4(0.0); }
vec4 front(vec2 fragCoord, vec4 picture) { return picture; }
