// The opacity limit: the profile's opacity where neither the text picture nor the cursor
// picture covers the pixel, rising to 1 where either is opaque.
uniform sampler2D u_text;
uniform sampler2D u_cursor;
uniform float u_opacity;
layout(location = 0) out vec4 o_color;

void main() {
    ivec2 p = ivec2(gl_FragCoord.xy);
    float a = max(texelFetch(u_text, p, 0).a, texelFetch(u_cursor, p, 0).a);
    o_color = vec4(mix(u_opacity, 1.0, a));
}
