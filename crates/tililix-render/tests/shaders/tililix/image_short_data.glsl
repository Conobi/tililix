// expect: invalid: line 4: the image data holds 3 bytes, its size needs 4
// An image whose data stops one byte short of its size.
#pragma tililix
#pragma tililix image moss size 2x2 format r8
#pragma tililix image moss data 0a0b0c

vec4 background(vec2 fragCoord, vec4 picture) {
    return texture(moss, fragCoord / 64.0);
}
