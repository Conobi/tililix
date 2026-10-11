// The limit after a Ghostty pass: that pass's output alpha.
uniform sampler2D u_src;
layout(location = 0) out vec4 o_color;

void main() {
    o_color = vec4(texelFetch(u_src, ivec2(gl_FragCoord.xy), 0).a);
}
