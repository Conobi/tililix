// Composite of a shaded pane into its presentation texture (top-down): the last shader pass
// (premultiplied linear, y-up, the whole pane, header strip included), flipped. u_encode = 1:
// premultiplied sRGB for an RGBA8 texture (un-premultiply, encode, re-premultiply, as the final
// pass does); 0: linear for an SRGB8_ALPHA8 texture, which encodes on write.
uniform sampler2D u_pass;
uniform int u_encode;
layout(location = 0) out vec4 o_color;

void main() {
    ivec2 p = ivec2(gl_FragCoord.xy);
    ivec2 size = textureSize(u_pass, 0);
    vec4 c = texelFetch(u_pass, ivec2(p.x, size.y - 1 - p.y), 0);
    if (u_encode == 0) {
        o_color = c;
    } else if (c.a <= 0.0) {
        o_color = vec4(0.0);
    } else {
        o_color = vec4(unlinearize(min(c.rgb / c.a, vec3(1.0))) * c.a, c.a);
    }
}
