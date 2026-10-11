// Lays a premultiplied picture over the bound target (blend ONE, ONE_MINUS_SRC_ALPHA), clamped
// to the opacity limit at the pixel: alpha above the limit scales the whole colour down.
uniform sampler2D u_src;
uniform sampler2D u_limit;
layout(location = 0) out vec4 o_color;

void main() {
    ivec2 p = ivec2(gl_FragCoord.xy);
    vec4 c = texelFetch(u_src, p, 0);
    float l = texelFetch(u_limit, p, 0).r;
    o_color = c.a > l ? c * (l / c.a) : c;
}
