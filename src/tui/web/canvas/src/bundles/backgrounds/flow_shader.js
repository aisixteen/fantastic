// THE MOVING LIGHT'S DRAWINGS: one triangle over the page. Four colours of the skin travel on roads that never
// repeat, through a cloth that folds into itself, and the whole turns slowly about a point that wanders. No picture, no
// noise file: sines alone. By night the cloth is dark and only its threads are lit: fine lines along its folds, and
// a brightness that runs down them.

export const VERTEX = `#version 300 es
void main() { gl_Position = vec4(vec2[3](vec2(-1, -1), vec2(3, -1), vec2(-1, 3))[gl_VertexID], 0, 1); }`;

const CLOTH = `#version 300 es
precision highp float;
uniform vec2 size;
uniform float t;
uniform vec3 C[5];
out vec4 ink;

float hash(vec2 p) { return fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715)))); }
mat2 turn(float a) { return mat2(cos(a), -sin(a), sin(a), cos(a)); }

void main() {
  vec2 p = (gl_FragCoord.xy * 2.0 - size) / size.y;
  // the slow whirl: nearer its middle it turns further, and it breathes
  vec2 eye = vec2(0.55 * sin(t * 0.071), 0.35 * cos(t * 0.053));
  vec2 q = p - eye;
  float r = length(q);
  q = turn(0.9 * sin(t * 0.045) * exp(-r * 0.7) + t * 0.021 + 0.35 * sin(r * 2.6 - t * 0.16)) * q;
  // the cloth: each pass folds the last one
  vec2 w = q * 0.85;
  float a = 1.0;
  for (int i = 0; i < 5; i++) {
    w += a * vec2(sin(w.y * 1.7 + t * 0.090 + float(i) * 1.3), cos(w.x * 1.5 - t * 0.073 + float(i) * 2.1)) * 0.52;
    w = turn(0.55) * w * 1.18;
    a *= 0.82;
  }
`;

export const FRAGMENT = `${CLOTH}
  // the four lights, each where the cloth carries it
  vec4 k = vec4(
    sin(w.x * 0.55 + t * 0.050),
    sin(w.y * 0.60 - t * 0.041 + 2.1),
    sin((w.x + w.y) * 0.42 + t * 0.033 + 4.0),
    sin((w.x - w.y) * 0.47 - t * 0.029 + 1.2));
  k = pow(0.5 + 0.5 * k, vec4(2.6));
  vec3 c = C[0];
  c = mix(c, C[4], 0.70 * k.w);
  c = mix(c, C[2], 0.85 * k.y);
  c = mix(c, C[3], 0.80 * k.z);
  c = mix(c, C[1], 0.90 * k.x);
  // the folds: a soft edge of light that runs along them
  float f = w.x * 0.9 + w.y * 0.6;
  float fold = pow(0.5 + 0.5 * sin(f * 1.6 + 2.0 * k.x), 7.0);
  float deep = smoothstep(0.0, 1.0, 0.5 + 0.5 * sin(f * 0.8 - 1.1));
  c = mix(c, C[0], 0.38 * deep);
  // and rings that leave the middle of the whirl, hardly seen
  float ring = pow(0.5 + 0.5 * sin(r * 7.0 - t * 0.32 + 1.6 * sin(f * 0.5)), 5.0) * exp(-r * 0.9);
  c += (c - C[0]) * (0.48 * fold + 0.16 * ring);
  // no steps between the colours
  ink = vec4(c + (hash(gl_FragCoord.xy) - 0.5) / 255.0, 1);
}`;

const NIGHT = `${CLOTH}
  // the height of the cloth, and its threads: where the height passes a whole number
  float f = w.x * 0.62 + w.y * 0.48 + 0.35 * sin(w.x * 0.7 - t * 0.04);
  float g = f * 3.2;
  float off = abs(fract(g) - 0.5);
  float px = max(fwidth(g), 1e-4);
  float thread = smoothstep(1.5, 0.3, (0.5 - off) / px);
  float glow = exp(-(0.5 - off) * 9.0);
  // where the threads crowd they would be one bright sheet: there they go out
  float room = smoothstep(0.55, 0.12, px);
  // the brightness that runs, a wide slow one and a short quick one
  float wide = pow(0.5 + 0.5 * sin(w.x * 0.45 - w.y * 0.38 - t * 0.11), 3.0);
  float quick = pow(0.5 + 0.5 * sin(w.x * 1.1 + w.y * 0.9 - t * 0.34 + floor(g + 0.5) * 2.4), 14.0);
  float lit = 0.08 + 0.30 * wide + 0.42 * quick;
  // its colour goes over from one light to the next along the cloth
  vec3 hue = mix(C[1], C[3], smoothstep(0.25, 0.75, 0.5 + 0.5 * sin(w.y * 0.5 + t * 0.045)));
  hue = mix(hue, C[4], 0.8 * smoothstep(0.55, 0.95, 0.5 + 0.5 * sin(w.x * 0.4 - t * 0.037 + 2.0)));
  // the ground keeps the page's own dark, with one deep pool that wanders
  vec3 c = mix(C[0], C[2], 0.34 * exp(-r * 1.1) * (0.6 + 0.4 * sin(t * 0.09)));
  c += hue * room * lit * (0.80 * thread + 0.12 * glow);
  ink = vec4(c + (hash(gl_FragCoord.xy) - 0.5) / 255.0, 1);
}`;

/** The drawing of the skin `name`: the night skin has its own. */
export const fragmentOf = (name) => (name === "night" ? NIGHT : FRAGMENT);
