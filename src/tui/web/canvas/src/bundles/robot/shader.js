// THE ROBOT, DRAWN: one fragment shader. The robot is a field of distances (round boxes, tubes and balls, melted into each
// other), so each part of it can grow, bend or go away by a number and nothing is loaded. The eyes and the mouth are light
// on a pane of dark glass. The numbers are the rig's (`rig.js`, `pose`).

/** The joints the shader reads, and the parts, each a number of its two tables. */
export const JOINTS = [
  "yaw", "pitch", "roll", "x", "y", "lean", "eyeX", "eyeY", "open", "big", "joy", "tilt", "cross", "odd",
  "mouthW", "mouthH", "curve", "dots", "shield", "antenna", "eyes", "ball", "halo", "talk", "spark", "gear", "whipX", "whipZ", "clock",
];
export const PARTS = ["headW", "headH", "headR", "jaw", "ears", "antenna", "twins", "crest", "hat", "lamp", "goggles", "brow", "badge", "pads", "eyeW", "eyeH", "eyeR"];
/** The colours: the skin's paints (`skins.js`, `PAINTS`), then the light of the mood. */
export const COLOURS = 6;

const names = (list, prefix) => list.map((n, i) => `#define ${prefix}${n} ${prefix === "j_" ? "J" : "P"}[${i}]`).join("\n");

export const VERTEX = `#version 300 es
void main() { vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2); gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0); }`;

export const FRAGMENT = `#version 300 es
precision highp float;
uniform float size;
uniform float J[${JOINTS.length}];
uniform float P[${PARTS.length}];
uniform vec3 C[${COLOURS}];
out vec4 frag;
${names(JOINTS, "j_")}
${names(PARTS, "p_")}
#define SHELL C[0]
#define TRIM C[1]
#define MARK C[2]
#define GLASS C[3]
#define BACK C[4]
#define GLOW C[5]

mat2 turn(float a) { float c = cos(a), s = sin(a); return mat2(c, -s, s, c); }
float box(vec3 p, vec3 b, float r) { r = min(r, min(b.x, min(b.y, b.z))); vec3 q = abs(p) - b + r; return length(max(q, 0.0)) + min(max(q.x, max(q.y, q.z)), 0.0) - r; }
float rod(vec3 p, vec3 a, vec3 b, float r) { vec3 pa = p - a, ba = b - a; return length(pa - ba * clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0)) - r; }
float tube(vec2 rz, float r, float h, float e) { vec2 d = vec2(rz.x - r, abs(rz.y) - h) + e; return min(max(d.x, d.y), 0.0) + length(max(d, 0.0)) - e; }
float egg(vec3 p, vec3 r) { float k = length(p / r); return k * (k - 1.0) / length(p / (r * r)); }
float melt(float a, float b, float k) { float h = max(k - abs(a - b), 0.0) / k; return min(a, b) - h * h * k * 0.25; }

float star(vec2 p, float r) {
  const vec2 k = vec2(0.809017, -0.587785), l = vec2(-0.809017, -0.587785);
  p.x = abs(p.x); p -= 2.0 * max(dot(k, p), 0.0) * k; p -= 2.0 * max(dot(l, p), 0.0) * l;
  p.x = abs(p.x); p.y -= r;
  vec2 ba = 0.5 * vec2(-l.y, l.x) - vec2(0.0, 1.0); float h = clamp(dot(p, ba) / dot(ba, ba), 0.0, r);
  return length(p - ba * h) * sign(p.y * ba.x - p.x * ba.y);
}

mat3 headM;
vec3 ballAt, twinAt;
float FACE;

vec3 toHead(vec3 p) { p -= vec3(j_x, -0.62 + j_y, j_lean * 1.2); p = p * headM; p.y -= 0.72; return p; }

// what is nearest: x its distance, y what it is made of (1 shell, 2 trim, 3 rubber, 4 glass, 5 the ball, 6 mark, 7 lamp, 8 shield, 9 chest light)
vec2 near(vec2 a, float d, float m) { return d < a.x ? vec2(d, m) : a; }

vec2 scene(vec3 w) {
  vec2 r = vec2(1e3, 0.0);
  // the bust: it goes along a little
  vec3 b = w - vec3(j_x * 0.4, -1.42 + j_y * 0.35, -0.08 + j_lean * 0.4);
  b.xz = turn(j_yaw * 0.22) * b.xz;
  b.xy = turn(-j_roll * 0.25) * b.xy;
  vec3 m = vec3(abs(b.x), b.yz);
  float chest = box(b, vec3(0.62, 0.42, 0.36), 0.24);
  r = near(r, chest, 1.0);
  float pad = egg(m - vec3(0.8, 0.06, 0.0), vec3(0.34, 0.3, 0.34) * (0.72 + 0.38 * p_pads));
  r = near(r, melt(pad, chest, 0.05), pad < chest ? 2.0 : 1.0);
  r = near(r, box(m - vec3(0.8, 0.06 + 0.17 * p_pads, 0.0), vec3(0.2, 0.05, 0.42) * (0.55 + 0.4 * p_pads), 0.04), 6.0);
  r = near(r, length((b - vec3(0.0, 0.12, 0.36)) * vec3(1.0, 1.0, 1.6)) - 0.095, 9.0);
  r = near(r, tube(vec2(length(b.xy - vec2(0.0, 0.12)), b.z - 0.34), 0.15, 0.04, 0.02), 2.0);
  // the neck: rubber rings, drawn out as the head goes up
  float up = max(j_y, 0.0), ny = (w.y + 1.16) / (1.0 + up * 1.7);
  float neck = tube(vec2(length(w.xz - vec2(j_x * 0.7, -0.04 + j_lean * 0.7)), w.y + 0.86 - up * 0.5), 0.24 - 0.12 * up + 0.022 * sin(ny * 52.0), 0.3 + up * 0.5, 0.02);
  r = near(r, neck * 0.8, 3.0);

  // the head
  vec3 p = toHead(w);
  vec3 q = vec3(abs(p.x), p.yz);
  float bound = length(p) - 1.9;
  if (bound > 0.4) return near(r, bound, 0.0);
  float round_ = p_headR;
  vec3 hs = vec3(p_headW, p_headH, 0.62);
  // a little narrower below
  vec3 t = p; t.x *= 1.0 + 0.1 * smoothstep(0.2, -0.7, p.y);
  float shell = box(t, hs, round_);
  if (p_jaw > 0.01) shell = melt(shell, box(p - vec3(0.0, -p_headH * 0.86, 0.16), vec3(0.5, 0.2, 0.5) * p_jaw, 0.1), 0.16);
  // the pane of its face, let into a rim
  vec3 fs = vec3(p_headW - 0.17, p_headH - 0.17, 0.16);
  float rim = box(p - vec3(0.0, -0.03, 0.56), fs + vec3(0.06, 0.06, -0.03), round_ * 0.8 + 0.04);
  float pane = box(p - vec3(0.0, -0.03, 0.57), fs, round_ * 0.78);
  shell = melt(shell, rim, 0.05);
  r = near(r, shell, 1.0);
  if (rim < shell + 0.012 && p.z > 0.5) r.y = 2.0;
  r = near(r, pane - 0.004, 4.0);
  // the ears: wheels with teeth
  vec3 e = q - vec3(p_headW + 0.03, 0.0, -0.04);
  float a = atan(e.y, e.z) + j_gear * sign(p.x), l = length(e.yz);
  float teeth = 0.018 * smoothstep(-0.35, 0.35, sin(a * 9.0));
  float ear = tube(vec2(l, e.x), 0.25 * p_ears + teeth, 0.085, 0.025);
  ear = max(ear, -tube(vec2(l, e.x - 0.09), 0.155 * p_ears, 0.045, 0.01));
  r = near(r, ear * 0.9, 2.0);
  r = near(r, tube(vec2(l, e.x), 0.1 * p_ears, 0.1, 0.03), 6.0);
  // the antenna: it bends as it whips
  if (p_antenna > 0.01) {
    vec3 foot = vec3(0.0, p_headH - 0.03, -0.05), mid = mix(foot, ballAt, 0.5) - vec3(j_whipX, 0.0, j_whipZ) * 0.12;
    float k = smoothstep(0.0, 0.12, p_antenna);
    r = near(r, min(rod(p, foot, mid, 0.032 * k), rod(p, mid, ballAt, 0.026 * k)), 3.0);
    r = near(r, tube(vec2(length(p.xz - foot.xz), p.y - foot.y - 0.02), 0.13 * k, 0.05, 0.03), 2.0);
    r = near(r, length(p - ballAt) - 0.105 * k, 5.0);
  }
  if (p_twins > 0.01) {
    vec3 foot = vec3(p_headW + 0.04, 0.12, -0.08);
    float k = smoothstep(0.0, 0.2, p_twins);
    vec3 tip = twinAt + vec3(j_whipX * sign(p.x), 0.0, j_whipZ) * 0.5 * p_twins;
    r = near(r, rod(q, foot, tip, 0.03 * k), 3.0);
    r = near(r, length(q - tip) - 0.075 * k, 5.0);
  }
  // a crest from ear to ear, in feathers
  if (p_crest > 0.01) {
    vec3 c = p - vec3(0.0, p_headH - 0.16, -0.1);
    float an = atan(c.x, c.y), ra = length(c.xy * vec2(0.92, 1.0));
    float edge = 0.62 * p_crest + 0.022 * cos(an * 16.0);
    float fan = max(max(ra - edge, abs(c.z) - 0.055 - 0.016 * cos(an * 16.0)), -c.y + 0.02) - 0.014;
    r = near(r, fan * 0.75, 6.0);
    r = near(r, max(max(abs(ra - 0.42 * p_crest) - 0.045, abs(c.z) - 0.1), -c.y) - 0.012, 2.0);
  }
  // a hard hat: a dome, its ridge and its brim
  if (p_hat > 0.01) {
    vec3 c = p - vec3(0.0, p_headH - 0.2 + 0.4 * (1.0 - p_hat), -0.02);
    float dome = egg(c, vec3(p_headW + 0.1, 0.56, 0.78) * p_hat);
    dome = max(dome, -c.y);
    dome = melt(dome, max(max(egg(c, vec3(0.6, 0.63, 0.86) * p_hat), abs(c.x) - 0.1), -c.y), 0.05);
    float brim = max(egg(c - vec3(0.0, 0.0, 0.1), vec3(p_headW + 0.16, 0.3, 1.0) * p_hat), abs(c.y - 0.02) - 0.03) - 0.012;
    r = near(r, min(dome, brim) * 0.8, 6.0);
    r = near(r, tube(vec2(length(c.xy - vec2(0.0, 0.26)), c.z - 0.74 * p_hat), 0.155 * p_lamp, 0.09, 0.03), 2.0);
    r = near(r, length((c - vec3(0.0, 0.26, 0.82 * p_hat)) * vec3(1.0, 1.0, 2.2)) - 0.115 * p_lamp, 7.0);
  }
  // goggles: two rings before the glass
  if (p_goggles > 0.01) {
    vec2 g = vec2(length(q.xy - vec2(0.27, 0.06)) - 0.235, p.z - 0.75);
    r = near(r, length(g) - 0.048 * p_goggles, 6.0);
    r = near(r, box(p - vec3(0.0, 0.08, 0.76), vec3(0.06, 0.03, 0.03) * p_goggles, 0.02), 6.0);
  }
  // a brow over the glass
  if (p_brow > 0.01) r = near(r, box(q - vec3(0.24, p_headH - 0.16 + 0.03 * q.x, 0.68 - 0.12 * clamp(j_shield, 0.0, 1.0)), vec3(0.3 + 0.1 * p_brow, 0.075 * p_brow, 0.13), 0.05), 2.0);
  // a star on the brow
  if (p_badge > 0.01) {
    vec2 s = p.xy - vec2(0.0, p_headH - 0.06);
    r = near(r, max(star(s, 0.15 * p_badge), abs(p.z - 0.8) - 0.07) * 0.7, 5.0);
  }
  // the shield it works behind: it comes down from the brow
  float drop = clamp(j_shield, 0.0, 1.1);
  if (drop > 0.02) {
    float h = 0.24 * drop, top = p_headH - 0.06;
    r = near(r, box(p - vec3(0.0, top - h, 0.72 - 0.1 * p.x * p.x), vec3(p_headW - 0.03, h, 0.1), 0.09) * 0.9, 8.0);
    r = near(r, tube(vec2(length(vec2(p.y - 0.12, p.z - 0.5)), q.x - p_headW - 0.02), 0.09, 0.07, 0.02), 6.0);
  }
  return r;
}

vec3 normal(vec3 p) {
  vec2 e = vec2(0.0035, -0.0035);
  return normalize(e.xyy * scene(p + e.xyy).x + e.yyx * scene(p + e.yyx).x + e.yxy * scene(p + e.yxy).x + e.xxx * scene(p + e.xxx).x);
}

float line(float d, float w) { return smoothstep(w, -w, d); }
float pill(vec2 p, vec2 b, float r) { r = min(r, min(b.x, b.y)); vec2 q = abs(p) - b + r; return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r; }

// the light on the glass at p (heads): the eyes and the mouth; y its soft glow
vec2 face(vec2 p) {
  float px = 3.0 / size, d = 1e3;
  for (int i = 0; i < 2; i++) {
    float s = i == 0 ? -1.0 : 1.0;
    // one eye wider than the other when it asks
    float w = j_big * (1.0 + 0.1 * j_odd * s);
    vec2 c = p - vec2(s * 0.27 * mix(1.0, p_headW / 0.8, 0.5) + j_eyeX * 0.12, 0.06 + j_eyeY * 0.1 + 0.03 * j_odd * s);
    c = turn(-j_tilt * s) * c;
    vec2 b = vec2(0.115 * p_eyeW, 0.155 * p_eyeH * max(j_open, 0.0) + 0.012) * w;
    // shut it is a line, as wide as the eye
    float eye = pill(c, b, 0.09 * p_eyeR);
    // joy: an arc, the eye with a round cut from below
    float arc = max(length(c + vec2(0.0, 0.05)) - 0.16 * w, -(length(c + vec2(0.0, 0.135)) - 0.165 * w));
    arc = mix(pill(c, vec2(b.x, 0.014), 0.014), arc, clamp(j_open, 0.0, 1.0));
    eye = mix(eye, arc, clamp(j_joy, 0.0, 1.0));
    vec2 x = abs(turn(0.7854) * c);
    float cross_ = min(pill(x, vec2(0.15, 0.036), 0.03), pill(x, vec2(0.036, 0.15), 0.03));
    eye = mix(eye, cross_, clamp(j_cross, 0.0, 1.0));
    d = min(d, eye);
  }
  // the shield covers them
  d += 0.4 * clamp(j_shield, 0.0, 1.0);
  // the mouth: a line that smiles, and swings when it talks
  vec2 c = p - vec2(j_eyeX * 0.05, -0.235 + j_eyeY * 0.03);
  float u = c.x / 0.3;
  float wave = sin(u * 9.0 + j_clock * 17.0) * sin(j_clock * 6.1 + u * 2.0) + 0.6 * sin(u * 15.0 - j_clock * 23.0) * sin(j_clock * 9.7);
  float hush = 1.0 - smoothstep(0.5, 1.0, abs(c.x) / (0.3 * j_mouthW + 0.001));
  c.y -= j_curve * 0.14 * (u * u - 0.12) + j_talk * 0.05 * wave * hush;
  float mouth = pill(c, vec2(0.3 * j_mouthW, 0.12 * j_mouthH + 0.012 * j_talk), 0.1);
  mouth *= 1.0 - 0.35 * j_talk;
  float dots = 1e3, beat = 0.0;
  for (int i = 0; i < 3; i++) {
    float k = float(i) - 1.0, on = 0.5 + 0.5 * sin(j_clock * 5.2 - k * 1.1);
    dots = min(dots, length(p - vec2(k * 0.13 + j_eyeX * 0.05, -0.235 + 0.02 * on)) - 0.026 - 0.018 * on);
  }
  mouth = mix(mouth, dots, clamp(j_dots, 0.0, 1.0));
  d = min(d, mouth);
  return vec2(line(d, px), exp(-max(d, 0.0) * 17.0));
}

vec3 sky(vec3 r) {
  // a lamp high on the left, a pane of light on the right, the floor dark
  float soft = smoothstep(0.55, 0.95, dot(r, normalize(vec3(-0.5, 0.75, 0.5))));
  float strip = smoothstep(0.75, 0.9, r.x) * smoothstep(-0.5, 0.2, r.y);
  return mix(BACK * 0.35, vec3(1.0), 0.16 + 0.24 * smoothstep(-0.3, 0.9, r.y)) + soft * 1.1 + strip * 0.4;
}

void main() {
  vec2 uv = (gl_FragCoord.xy * 2.0 - size) / size;
  headM = mat3(1.0);
  float cy = cos(j_yaw), sy = sin(j_yaw), cp = cos(j_pitch), sp = sin(j_pitch), cr = cos(j_roll), sr = sin(j_roll);
  headM = mat3(cr, sr, 0.0, -sr, cr, 0.0, 0.0, 0.0, 1.0) * mat3(cy, 0.0, -sy, 0.0, 1.0, 0.0, sy, 0.0, cy) * mat3(1.0, 0.0, 0.0, 0.0, cp, sp, 0.0, -sp, cp);
  ballAt = vec3(j_whipX * 0.8, p_headH + 0.05 + p_antenna * j_antenna, -0.05 + j_whipZ * 0.8);
  twinAt = vec3(p_headW + 0.04 + 0.16 * p_twins, 0.12 + (0.46 + 0.4 * p_twins) * j_antenna, -0.12);

  vec3 ro = vec3(0.0, 0.17, 6.2), rd = normalize(vec3(uv * 0.205, -1.0));
  // the back: a dark hall, lit behind the head in the colour of the mood
  float g = length(uv - vec2(0.0, 0.1));
  vec3 back = mix(BACK, BACK * 0.45, smoothstep(0.1, 1.35, g));
  back += GLOW * j_halo * (0.5 * exp(-g * g * 2.2));
  back *= 0.93 + 0.07 * sin(gl_FragCoord.y * 6.2832 * 24.0 / size);
  vec3 col = back;

  float t = 4.2, hit = 0.0, shine = 0.0, tip = 1e3;
  vec2 s = vec2(0.0);
  for (int i = 0; i < 64; i++) {
    vec3 p = ro + rd * t;
    s = scene(p);
    vec3 h = toHead(p);
    float bd = p_antenna > 0.01 ? length(h - ballAt) : 1e3;
    if (p_twins > 0.01) bd = min(bd, length(vec3(abs(h.x), h.yz) - twinAt));
    tip = min(tip, bd);
    if (s.x < 0.0015 * t) { hit = 1.0; break; }
    t += s.x * 0.92;
    if (t > 8.6) break;
  }
  if (hit > 0.5) {
    vec3 p = ro + rd * t, n = normal(p), h = toHead(p), hn = n * headM;
    float m = s.y;
    vec3 key = normalize(vec3(-0.55, 0.8, 0.75));
    float dif = max(dot(n, key), 0.0), up = 0.5 + 0.5 * n.y;
    // the shade of what stands between it and the lamp
    float sh = 1.0, st = 0.05;
    for (int i = 0; i < 14; i++) { float d = scene(p + key * st).x; sh = min(sh, 9.0 * d / st); st += clamp(d, 0.04, 0.22); if (sh < 0.02 || st > 2.4) break; }
    sh = clamp(sh, 0.0, 1.0);
    float ao = clamp(1.0 - 1.5 * (0.09 - scene(p + n * 0.09).x) - 1.0 * (0.24 - scene(p + n * 0.24).x), 0.15, 1.0);
    float fres = pow(1.0 - max(dot(n, -rd), 0.0), 4.0);
    vec3 refl = sky(reflect(rd, n));
    vec3 base = SHELL; float gloss = 0.22, metal = 0.0;
    if (m > 1.5) { base = TRIM; gloss = 0.35; metal = 0.35; }
    if (m > 2.5) { base = mix(GLASS, vec3(0.16), 0.45); gloss = 0.08; metal = 0.0; }
    if (m > 3.5) { base = GLASS * 0.32; gloss = 0.2; }
    if (m > 5.5) { base = MARK; gloss = 0.35; metal = 0.25; }
    if (m > 7.5) { base = mix(TRIM, GLASS, 0.35); gloss = 0.3; metal = 0.3; }
    // the panels of the shell: a seam round the head and one down its middle
    if (m > 0.5 && m < 1.5 && h.y > -0.7) base *= 1.0 - 0.35 * line(abs(h.z + 0.12) - 0.008, 0.012);
    vec3 lit_ = base * (dif * sh * vec3(1.12, 1.06, 1.0) * 1.05 + up * ao * mix(vec3(0.46), BACK + 0.25, 0.45) + 0.05);
    lit_ = mix(lit_, base * refl * 1.25 * ao, metal);
    lit_ += refl * mix(0.35, 1.0, fres) * gloss * mix(0.35, 1.0, ao) * (0.35 + 0.65 * sh);
    // the light behind it draws its edge
    float edge = pow(1.0 - max(dot(n, -rd), 0.0), 2.6) * smoothstep(-0.5, 0.8, n.y + abs(n.x) * 0.7);
    lit_ += GLOW * edge * (0.25 + 0.75 * j_halo) * 0.8 * ao;
    // what its face lights in front of it
    if (m > 3.5 && m < 4.5 && hn.z > 0.3) {
      vec2 f = face(h.xy - vec2(0.0, -0.03));
      vec3 white = mix(GLOW, vec3(1.0), 0.4);
      lit_ += (white * f.x * 1.25 + GLOW * f.y * 0.42) * j_eyes * (0.94 + 0.06 * sin(h.y * 130.0));
      lit_ += GLOW * 0.05 * j_eyes;
    }
    // the slit of the shield, the light of the work behind it
    if (m > 7.5 && m < 8.5) {
      float slit = pill(h.xy - vec2(0.0, p_headH - 0.06 - 0.3 * j_shield), vec2(p_headW - 0.2, 0.085), 0.06);
      lit_ = mix(lit_, GLASS * 0.3 + refl * 0.15, line(slit, 0.012));
      vec2 look = h.xy - vec2(j_eyeX * 0.16, p_headH - 0.06 - 0.3 * j_shield);
      float eyes = pill(vec2(abs(look.x) - 0.25, look.y), vec2(0.12, 0.045 * clamp(j_open, 0.08, 1.0)), 0.035);
      lit_ += (mix(GLOW, vec3(1.0), 0.5) * line(eyes, 0.014) + GLOW * 0.4 * exp(-max(eyes, 0.0) * 22.0) * line(slit, 0.012)) * j_eyes;
    }
    if (m > 4.5 && m < 5.5) lit_ = mix(TRIM * 0.5, mix(GLOW, vec3(1.0), 0.45), clamp(j_ball, 0.0, 1.0)) * (0.65 + 0.35 * up) + refl * 0.12 + GLOW * max(j_ball - 1.0, 0.0);
    if (m > 6.5 && m < 7.5) lit_ = mix(lit_, vec3(1.0, 0.98, 0.9), 0.25 + 0.75 * clamp(j_eyes, 0.0, 1.0));
    if (m > 8.5) lit_ = mix(GLASS, mix(GLOW, vec3(1.0), 0.35), 0.35 + 0.65 * clamp(j_halo + 0.2, 0.0, 1.0));
    // sparks from below: a hard light that flickers
    vec3 to = vec3(0.45, -1.15, 1.7) - p;
    float fl = max(dot(n, normalize(to)), 0.0) / (0.35 + dot(to, to) * 0.45);
    lit_ += (base + 0.06) * mix(GLOW, vec3(1.0), 0.65) * fl * j_spark * 1.9;
    col = lit_;
  }
  // the ball's own shine in the air
  col += GLOW * clamp(j_ball, 0.0, 1.6) * (0.5 * exp(-max(tip - 0.09, 0.0) * 9.0)) * (hit > 0.5 ? 0.35 : 1.0);
  // the sparks themselves
  if (j_spark > 0.01) {
    vec2 o = uv - vec2(0.42, -1.02);
    for (int i = 0; i < 9; i++) {
      float k = float(i), life = fract(j_clock * (1.3 + 0.13 * k) + k * 0.37), an = 1.57 + (fract(k * 0.618 + floor(j_clock * (1.3 + 0.13 * k) + k * 0.37) * 0.377) - 0.5) * 2.4;
      vec2 at = vec2(cos(an), sin(an)) * life * 0.95 - vec2(0.0, life * life * 0.75);
      float dd = length(o - at);
      col += mix(GLOW, vec3(1.0), 0.6) * j_spark * (1.0 - life) * (0.00035 / (dd * dd + 0.0004));
    }
    col += mix(GLOW, vec3(1.0), 0.5) * j_spark * 0.45 * exp(-dot(o, o) * 11.0);
  }
  col *= 1.0 - 0.28 * smoothstep(0.75, 1.42, length(uv));
  col = col / (1.0 + max(max(col.r, max(col.g, col.b)) - 0.8, 0.0) * 0.55);
  frag = vec4(clamp(col, 0.0, 1.0), 1.0);
}`;
