// THE ROBOT, DRAWN: one fragment shader. It is the robot of the app's icon, in the round: a field of distances (eggs, round
// boxes and tubes, melted into each other), so each part of it can grow, bend or go away by a number and nothing is loaded.
// What the icon draws as a line is an edge here. Such an edge is a shape in the icon's plane, `plane()`: seen from the front
// it is where the icon has it, however far the head bulges. The numbers are the rig's (`rig.js`, `pose`).

/** The joints the shader reads, and the parts, each a number of its two tables. */
export const JOINTS = [
  "yaw", "pitch", "roll", "x", "y", "lean", "eyeX", "eyeY", "open", "big", "joy", "cross", "odd", "lid", "low", "tilt",
  "jaw", "horns", "splay", "pads", "shield", "eyes", "visor", "tips", "halo", "scan", "spark", "whipX", "whipZ", "clock",
];
export const PARTS = ["horn", "crest", "badge", "lamp", "brim", "rings", "brow", "guard", "pen"];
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
#define VISOR C[3]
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

float line(float d, float w) { return smoothstep(w, -w, d); }
float pill(vec2 p, vec2 b, float r) { r = min(r, min(b.x, b.y)); vec2 q = abs(p) - b + r; return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r; }

mat3 headM;
#define CAM 6.2

// a point of the world in the head's own space, which is the icon's: its middle is 0, 450 of its 1024 dots are 1
vec3 toHead(vec3 p) { p -= vec3(j_x, -0.75 + j_y, j_lean * 1.2); p = p * headM; p.y -= 0.75; return p; }
// where the icon draws that point
vec2 plane(vec3 p) { return p.xy * CAM / (CAM - p.z); }

// the shapes of the icon: under 0 inside
float cap(vec2 u) { u.y -= 0.367; float k = length(u / vec2(0.618, 0.727)), d = k * (k - 1.0) / length(u / vec2(0.382, 0.5285)); return -melt(-d, u.y + 0.367 - 0.431, 0.17); }
float visor(vec2 u) {
  float x = abs(u.x), dip = max(1.0 - x / 0.33, 0.0);
  u.y -= 0.052; u.y += u.y > 0.0 ? 0.052 * dip * dip * min(u.y * 5.0, 1.0) : 0.0;
  return pill(u, vec2(0.634, 0.29), 0.15);
}
// the forehead plate; it comes down over the visor as a mask, a little wider than it
float plate(vec2 u) {
  float k = clamp(j_shield, 0.0, 1.1), d = cap(u + vec2(0.0, 0.5 * k));
  return mix(d, pill(u - vec2(0.0, 0.35 - 0.29 * k), vec2(0.68, 0.34), 0.2), smoothstep(0.0, 1.0, k));
}
// the lower edge of the face, where the jaw plate begins
float face(vec2 u) { float t = min(abs(u.x) * 2.0, 1.0); return (-0.322 - 0.296 * pow(1.0 - t * t * sqrt(t), 1.4) - u.y) * 0.7; }
// the side of the helmet, from its widest down to the jaw
float cheek(vec2 u) { return (abs(u.x) - 0.949 + (0.231 - u.y) * 0.6) * 0.857; }

// what is nearest: x its distance, y what it is made of
// (1 shell, 1.2 the jaw plate, 2 trim, 3 neck, 4 what is under the plate, 5 the light of a horn, 6 mark, 7 lamp, 8 the plate)
vec2 near(vec2 a, float d, float m) { return d < a.x ? vec2(d, m) : a; }
float both(float a, float b, float k) { return -melt(-a, -b, k); }

vec2 scene(vec3 w) {
  vec2 r = vec2(1e3, 0.0);
  // the collar goes along a little, the neck is drawn out as the head goes up
  vec3 b = w - vec3(j_x * 0.4, j_y * 0.25, j_lean * 0.4);
  b.xy = turn(-j_roll * 0.2) * b.xy;
  float ring = length(b.xz);
  float collar = tube(vec2(ring, b.y + 0.916), 0.5, 0.07, 0.069);
  collar = melt(collar, both(egg(b + vec3(0.0, 0.916, 0.0), vec3(0.46, 0.155, 0.46)), b.y + 0.916, 0.02), 0.03);
  r = near(r, collar * 0.9, 2.0);
  float up = max(j_y, 0.0);
  r = near(r, tube(vec2(length(w.xz - vec2(j_x * 0.7, j_lean * 0.7)), w.y + 0.84 - up * 0.5), 0.383 - 0.1 * up, 0.14 + up * 0.5, 0.02) * 0.9, 3.0);

  vec3 p = toHead(w);
  float bound = length(p) - 1.5;
  if (bound > 0.3) return near(r, bound, 0.0);
  vec3 q = vec3(abs(p.x), p.yz);
  vec2 u = plane(p);

  // the helmet: an egg, longer below, cut along the cheeks; the forehead plate is a skin on it and its dome
  vec3 c = p - vec3(0.0, 0.349, 0.0);
  float skull = egg(c, vec3(0.939, c.y > 0.0 ? 0.757 : 1.42, 0.9));
  float shell = both(both(skull, cheek(u), 0.07), max(p.y, u.y) - 0.905, 0.04);
  shell = both(shell, -0.7 - p.y, 0.1);
  float glass = visor(u);
  // under the jaw plate it lies deeper
  shell += 0.14 * smoothstep(0.0, 0.06, face(u)) * step(0.0, p.z);
  if (p.z > 0.0) shell += 0.035 * smoothstep(0.012, -0.012, glass) - 0.014 * smoothstep(0.035, 0.0, abs(glass - 0.012));
  if (j_shield > 0.0) shell += 0.05 * smoothstep(0.02, -0.02, cap(u)) * min(j_shield * 6.0, 1.0);
  r = near(r, shell * 0.8, 1.0);
  r = near(r, both(skull + 0.012, cap(u) + 0.02, 0.03) * 0.8, 4.0);
  r = near(r, both(both(skull - 0.03 - 0.045 * clamp(j_shield, 0.0, 1.0), plate(u), 0.035), -0.1 - p.z - 2.0 * (1.0 - clamp(j_shield, 0.0, 1.0)), 0.02) * 0.8, 8.0);

  // the jaw plate, around the face; it goes down when it talks
  vec3 j = p + vec3(0.0, 0.284 + 0.17 * j_jaw, -0.08);
  j.y += 0.03 * j_jaw * p.z;
  vec3 a = pow(abs(j / vec3(0.6, 0.588, 0.76)), vec3(2.2));
  float jaw = (pow(a.x + a.y + a.z, 0.4545) - 1.0) * 0.58;
  jaw = both(jaw, -face(u + vec2(0.0, 0.17 * j_jaw)), 0.03);
  jaw = both(jaw, p.y + 0.322 + 0.17 * j_jaw, 0.02);
  r = near(r, jaw * 0.85, 1.2);

  // the ears: a housing, and a pad on it that comes off to listen
  float out_ = 0.09 * j_pads;
  vec3 e = q - vec3(0.68, -0.215, -0.1);
  r = near(r, tube(vec2(length(e.yz), e.x), 0.24, 0.115, 0.05), 1.0);
  e = q - vec3(0.835 + out_, -0.17, -0.1);
  r = near(r, tube(vec2(length(e.yz), e.x), 0.213, 0.07, 0.035), 2.0);
  if (j_pads > 0.02) r = near(r, tube(vec2(length(e.yz), e.x + out_ * 0.5 + 0.05), 0.12, out_ * 0.5 + 0.05, 0.01), 5.0);

  // the horns: they lean out, whip after the head, and light up at the tip
  vec3 h = q - vec3(0.415, 0.74, 0.05);
  h.xy = turn(-0.487 - 0.75 * j_splay - 0.5 * j_whipX * sign(p.x)) * h.xy;
  h.yz = turn(-0.5 * j_whipZ) * h.yz;
  float tall = clamp(0.25 + 0.17 * (j_horns - 1.0) + 0.15 * (p_horn - 1.0), 0.1, 0.56), thin = 0.074 - 0.012 * clamp(p_horn - 1.0, 0.0, 2.0);
  float horn = box(h - vec3(0.0, tall * 0.5, 0.0), vec3(thin, tall * 0.5, thin * 1.7), 0.04);
  r = near(r, horn, h.y > tall - 0.085 ? 5.0 : 2.0);

  // a crest around the dome, in feathers
  if (p_crest > 0.01) {
    float an = atan(p.x, p.y - 0.367), fan = cap(u) - 0.13 * p_crest - 0.014 * cos(an * 22.0);
    fan = max(max(fan, abs(p.z + 0.12) - 0.05 - 0.014 * cos(an * 22.0)), 0.52 - p.y);
    r = near(r, (fan - 0.01) * 0.7, 6.0);
  }
  // a star on the plate, smaller when it is down, and a lamp before it
  vec3 on = p; on.y += 0.4 * j_shield;
  if (p_badge > 0.01) r = near(r, max(star(plane(on) - vec2(0.0, 0.7), (0.2 - 0.09 * clamp(j_shield, 0.0, 1.0)) * p_badge), abs(skull - 0.05 - 0.045 * clamp(j_shield, 0.0, 1.0)) - 0.035) * 0.7, 6.0);
  if (p_lamp > 0.01) {
    vec3 l = p - vec3(0.0, 0.72, 0.8);
    r = near(r, tube(vec2(length(l.xy), l.z), 0.17 * p_lamp, 0.1, 0.03), 4.0);
    r = near(r, length((l - vec3(0.0, 0.0, 0.08)) * vec3(1.0, 1.0, 2.0)) - 0.13 * p_lamp, 7.0);
  }
  // a brim under the plate
  if (p_brim > 0.01) {
    vec3 l = p - vec3(0.0, 0.385, 0.0); l.y += 0.12 * p.z * p.z - 0.05;
    r = near(r, both(egg(l, vec3(0.99, 0.5, 0.92 + 0.26 * p_brim)), abs(l.y) - 0.035 * p_brim, 0.03) * 0.75, 6.0);
  }
  // rings around the eyes
  if (p_rings > 0.01) {
    vec2 g = vec2(length(vec2(abs(u.x) - 0.3, u.y - 0.051)) - 0.25, skull + 0.0);
    r = near(r, (length(g) - 0.055 * p_rings) * 0.8, 6.0);
  }
  // a heavy brow, low in the middle
  if (p_brow > 0.01) {
    vec2 l = turn(0.2) * (vec2(abs(u.x), u.y) - vec2(0.33, 0.335));
    r = near(r, both(pill(l, vec2(0.36, 0.062 * p_brow), 0.03), abs(skull - 0.03) - 0.09, 0.03) * 0.75, 4.0);
  }
  // a guard before the chin, with slits
  if (p_guard > 0.01) {
    vec2 l = u - vec2(0.0, -0.57 - 0.17 * j_jaw);
    float g = pill(l, vec2(0.36 - 0.25 * max(-l.y, 0.0), 0.185) * p_guard, 0.07);
    g = max(g, -pill(vec2(abs(abs(l.x) - 0.13) - 0.065, l.y), vec2(0.024, 0.11), 0.02));
    r = near(r, both(g, abs(p.z - 0.82 + 0.5 * l.x * l.x) - 0.09, 0.03) * 0.8, 6.0);
  }
  // a pen behind the ear
  if (p_pen > 0.01) {
    vec3 l = p - vec3(0.93, 0.1, 0.12); l.xy = turn(-0.3) * l.xy;
    r = near(r, tube(vec2(length(l.xz), l.y - 0.1), 0.055 * p_pen, 0.42, 0.015), 6.0);
    r = near(r, tube(vec2(length(l.xz), l.y - 0.42), 0.06 * p_pen, 0.045, 0.01), 4.0);
    r = near(r, tube(vec2(length(l.xz), l.y + 0.4), max(0.05 + 0.5 * (l.y + 0.36), 0.004) * p_pen, 0.09, 0.0) * 0.8, 4.0);
  }
  return r;
}

vec3 normal(vec3 p) {
  vec2 e = vec2(0.0035, -0.0035);
  return normalize(e.xyy * scene(p + e.xyy).x + e.yyx * scene(p + e.yyx).x + e.yxy * scene(p + e.yxy).x + e.xxx * scene(p + e.xxx).x);
}

// the eyes at p of the icon's plane: how much of the light is there; y its soft glow
vec2 eyes(vec2 p) {
  float px = 2.6 / size, d = 1e3;
  for (int i = 0; i < 2; i++) {
    float s = i == 0 ? -1.0 : 1.0;
    // one eye wider than the other when it wonders
    float w = 0.204 * j_big * (1.0 + 0.13 * j_odd * s);
    vec2 c = p - vec2(s * 0.3 + j_eyeX * 0.12, 0.051 + j_eyeY * 0.09);
    // shut it is a line, as wide as the eye
    float eye = pill(c, vec2(w, mix(0.016, w, max(j_open, 0.0))), w);
    // the lids: straight edges that come down and up over it
    eye = max(eye, (turn(j_tilt * s) * c).y - w * (1.12 - 2.12 * j_lid));
    eye = max(eye, -c.y - w * (1.12 - 2.12 * j_low));
    // joy: an arc, the eye with a round cut from below
    float arc = max(length(c) - w, -(length(c + vec2(0.0, 0.1)) - w * 0.93));
    arc = mix(pill(c, vec2(w, 0.018), 0.018), arc, clamp(j_open, 0.0, 1.0));
    eye = mix(eye, arc, clamp(j_joy, 0.0, 1.0));
    vec2 x = abs(turn(0.7854) * c);
    eye = mix(eye, min(pill(x, vec2(0.2, 0.05), 0.03), pill(x, vec2(0.05, 0.2), 0.03)), clamp(j_cross, 0.0, 1.0));
    d = min(d, eye);
  }
  return vec2(line(d, px), exp(-max(d, 0.0) * 15.0));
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

  vec3 ro = vec3(0.0, 0.0, CAM), rd = normalize(vec3(uv * 0.205, -1.0));
  // the back: a dark hall, lit behind the head in the colour of the mood
  float g = length(uv - vec2(0.0, 0.1));
  vec3 back = mix(BACK, BACK * 0.7, smoothstep(0.2, 1.4, g));
  back += GLOW * j_halo * (0.5 * exp(-g * g * 2.2));
  back *= 0.97 + 0.03 * sin(gl_FragCoord.y * 6.2832 * 24.0 / size);
  vec3 col = back;

  float t = 4.2, hit = 0.0;
  vec2 s = vec2(0.0);
  for (int i = 0; i < 72; i++) {
    vec3 p = ro + rd * t;
    s = scene(p);
    if (s.x < 0.0006 * t) { hit = 1.0; break; }
    t += s.x * 0.92;
    if (t > 8.6) break;
  }
  if (hit > 0.5) {
    vec3 p = ro + rd * t, n = normal(p), h = toHead(p);
    float m = s.y;
    vec3 key = normalize(vec3(-0.55, 0.8, 0.75));
    float dif = max(dot(n, key), 0.0), up = 0.6 + 0.4 * n.y;
    // the shade of what stands between it and the lamp
    float sh = 1.0, st = 0.05;
    for (int i = 0; i < 14; i++) { float d = scene(p + key * st).x; sh = min(sh, 9.0 * d / st); st += clamp(d, 0.04, 0.22); if (sh < 0.02 || st > 2.4) break; }
    float ao = clamp(1.0 - 1.5 * (0.09 - scene(p + n * 0.09).x) - 1.0 * (0.24 - scene(p + n * 0.24).x), 0.15, 1.0);
    float fres = pow(1.0 - max(dot(n, -rd), 0.0), 4.0);
    vec3 refl = sky(reflect(rd, n));
    vec2 u = plane(h);
    float glass = m < 1.5 && h.z > 0.0 ? line(visor(u), 2.2 / size) : 0.0;
    sh = max(clamp(sh, 0.0, 1.0), 0.75 * glass);
    float px = 2.2 / size, front = smoothstep(0.1, 0.3, h.z), seam = 1e3, gloss = 0.24, metal = 0.0;
    vec3 base = SHELL;
    if (m > 1.5) base = TRIM;
    if (m > 2.5) base = TRIM * 0.8;
    if (m > 3.5) base = TRIM * 0.55;
    if (m > 5.5) { base = MARK; gloss = 0.35; metal = 0.25; }
    if (m > 7.5) { base = TRIM; gloss = 0.3; }
    // what the jaw uncovers when it goes down
    if (m < 1.1 && u.y < 0.0) base *= 1.0 - 0.8 * line(-face(u), px) * front * clamp(j_jaw * 4.0, 0.0, 1.0);
    // the icon's lines: around the plate, down the cheeks, along the jaw
    if (m < 1.5) seam = min(abs(face(u + vec2(0.0, 0.17 * j_jaw))) + step(0.615, abs(u.x)), abs(cheek(u) + 0.012) + step(0.26, u.y) + step(u.y, -0.32));
    if (m < 1.5 || m > 7.5) seam = min(seam, abs(plate(u)));
    float drawn = line(seam - 0.004, px) * front;
    // it gets darker below, as the icon does
    base *= mix(0.62, 1.0, smoothstep(-1.1, -0.05, p.y));
    base = mix(base, VISOR, glass);
    vec3 lit_ = base * (dif * sh * vec3(1.1, 1.06, 1.0) * 0.82 + up * ao * mix(vec3(0.5), BACK + 0.25, 0.35) + 0.24 * ao + 0.06);
    lit_ = mix(lit_, base * refl * 1.25 * ao, metal);
    lit_ += refl * mix(0.35, 1.0, fres) * gloss * mix(0.35, 1.0, ao) * (0.35 + 0.65 * sh);
    lit_ = mix(lit_, mix(base, vec3(1.0), 0.75), drawn * 0.6 * (1.0 - glass));
    // the light behind it draws its edge
    float edge = pow(1.0 - max(dot(n, -rd), 0.0), 2.6) * smoothstep(-0.5, 0.8, n.y + abs(n.x) * 0.7);
    lit_ += GLOW * edge * (0.25 + 0.75 * j_halo) * 0.7 * ao;
    vec3 white = mix(GLOW, vec3(1.0), 0.72);
    // the visor: it glows from its rim, a light runs along it, and the eyes shine in it
    if (glass > 0.0) {
      vec2 f = eyes(u);
      float rim = exp(visor(u) * 16.0), at = 0.62 * sin(j_clock * 2.3);
      vec3 g = lit_ + GLOW * (rim * 0.5 + 0.1) * j_visor;
      g += white * 0.5 * clamp(j_scan, 0.0, 1.0) * exp(-pow((u.x - at) * 9.0, 2.0));
      g += GLOW * f.y * 0.16 * j_eyes;
      g = mix(g, white * (0.35 + 0.95 * j_eyes), f.x * clamp(j_eyes * 1.6, 0.0, 1.0));
      lit_ = mix(lit_, g, glass);
    }
    // the slit of the plate when it is down, the eyes behind it
    float down = clamp(j_shield * 1.6 - 0.6, 0.0, 1.0);
    if (m > 7.5 && down > 0.0) {
      float slit = pill(u - vec2(0.0, 0.07), vec2(0.5, 0.1), 0.07);
      vec2 look = u - vec2(j_eyeX * 0.16, 0.07);
      float eye = pill(vec2(abs(look.x) - 0.26, look.y), vec2(0.15, 0.055 * clamp(j_open, 0.1, 1.0)), 0.05);
      vec3 g = VISOR * 0.22 + refl * 0.08 + GLOW * 0.35 * exp(-max(eye, 0.0) * 18.0);
      lit_ = mix(lit_, mix(g, white * 1.1, line(eye, px)), line(slit, px) * down);
    }
    if (m > 4.5 && m < 5.5) lit_ = mix(lit_, mix(GLOW, vec3(1.0), 0.45) * (0.75 + 0.35 * up), clamp(j_tips, 0.0, 1.0));
    if (m > 6.5 && m < 7.5) lit_ = mix(lit_, vec3(1.0, 0.98, 0.9), 0.25 + 0.75 * clamp(j_eyes, 0.0, 1.0));
    // sparks from below: a hard light that flickers
    vec3 to = vec3(0.45, -1.15, 1.7) - p;
    float fl = max(dot(n, normalize(to)), 0.0) / (0.35 + dot(to, to) * 0.45);
    lit_ += (base + 0.06) * mix(GLOW, vec3(1.0), 0.65) * fl * j_spark * 1.9;
    col = lit_;
  }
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
  col *= 1.0 - 0.18 * smoothstep(0.75, 1.42, length(uv));
  col = col / (1.0 + max(max(col.r, max(col.g, col.b)) - 0.8, 0.0) * 0.55);
  frag = vec4(clamp(col, 0.0, 1.0), 1.0);
}`;
