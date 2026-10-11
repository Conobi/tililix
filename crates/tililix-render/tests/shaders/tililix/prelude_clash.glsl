// expect: compile error
// Declares a name the prelude owns: the driver refuses it.
#pragma tililix

float tililixTabTime = 1.0;

vec4 background(vec2 fragCoord, vec4 picture) {
    return picture * tililixTabTime;
}
