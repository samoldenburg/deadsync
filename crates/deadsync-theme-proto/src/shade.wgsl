// Proto's surfaces: one signed distance per shape, exact one-device-pixel
// coverage, then a material. `f.local` is canvas pixels from the shape's top
// left (y down); the quad drawn reaches `margin` past the shape for glows.
//
// Parameters (see shade.rs, which mirrors every function here for the
// software renderer):
//   p[0] = (w, h, lean, margin)      lean: slant, cut, radius or star ratio
//   p[1] = (shape, material, px, time)  px: canvas pixels per device pixel
//   p[2] = colour A (rgba), p[3] = colour B (rgba)
//   p[4], p[5] = material parameters
//   p[6] = (tilt x, tilt y, level, alpha)
//   p[7] = material parameters

const JUDGE = array<vec3<f32>, 7>(
    vec3<f32>(0.129, 0.800, 0.910),
    vec3<f32>(0.950, 0.960, 0.980),
    vec3<f32>(0.886, 0.612, 0.094),
    vec3<f32>(0.400, 0.788, 0.333),
    vec3<f32>(0.706, 0.361, 1.000),
    vec3<f32>(0.788, 0.522, 0.369),
    vec3<f32>(1.000, 0.188, 0.188),
);

fn hash2(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

// Distance to a parallelogram whose top edge is shifted `lean` right; `xs`
// is the position across it with the slant undone.
fn sd_para(p: vec2<f32>, w: f32, h: f32, lean: f32) -> vec2<f32> {
    let xs = p.x - lean * (h - p.y) / h;
    let k = h / sqrt(h * h + lean * lean);
    let q = vec2<f32>(max(-xs, xs - w) * k, max(-p.y, p.y - h));
    return vec2<f32>(length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0), xs);
}

// A column whose top is cut by `cut`, rising to the right.
fn sd_cut(p: vec2<f32>, w: f32, h: f32, cut: f32) -> f32 {
    let dt = (cut * (1.0 - p.x / w) - p.y) * w / sqrt(w * w + cut * cut);
    let q = vec2<f32>(max(-p.x, p.x - w), max(dt, p.y - h));
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0);
}

fn sd_round(p: vec2<f32>, w: f32, h: f32, r: f32) -> f32 {
    let q = abs(p - vec2<f32>(w, h) * 0.5) - vec2<f32>(w, h) * 0.5 + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// Inigo Quilez's five-pointed star, point up (y up).
fn sd_star(p_in: vec2<f32>, r: f32, rf: f32) -> f32 {
    let k1 = vec2<f32>(0.809016994375, -0.587785252292);
    let k2 = vec2<f32>(-k1.x, k1.y);
    var p = vec2<f32>(abs(p_in.x), p_in.y);
    p = p - 2.0 * max(dot(k1, p), 0.0) * k1;
    p = p - 2.0 * max(dot(k2, p), 0.0) * k2;
    p = vec2<f32>(abs(p.x), p.y - r);
    let ba = rf * vec2<f32>(-k1.y, k1.x) - vec2<f32>(0.0, 1.0);
    let hh = clamp(dot(p, ba) / dot(ba, ba), 0.0, r);
    return length(p - ba * hh) * sign(p.y * ba.x - p.x * ba.y);
}

fn band(x: f32, a: f32, w: f32, px: f32) -> f32 {
    return clamp(min(x - a, a + w - x) / px + 0.5, 0.0, 1.0);
}

fn gauss(x: f32) -> f32 {
    return exp(-x * x);
}

fn shade(f: Frag) -> vec4<f32> {
    let w = params.p[0].x;
    let h = params.p[0].y;
    let lean = params.p[0].z;
    let margin = params.p[0].w;
    let shape = i32(params.p[1].x);
    let material = i32(params.p[1].y);
    let px = params.p[1].z;
    let time = params.p[1].w;
    let ca = params.p[2];
    let cb = params.p[3];
    let m0 = params.p[4];
    let m1 = params.p[5];
    let tilt = params.p[6].xy;
    let level = params.p[6].z;
    let alpha = params.p[6].w;
    let m2 = params.p[7];
    let p = f.local;

    var d: f32;
    var xs = p.x;
    if shape == 0 {
        let r = sd_para(p, w, h, lean);
        d = r.x;
        xs = r.y;
    } else if shape == 1 {
        d = sd_cut(p, w, h, lean);
    } else if shape == 2 {
        d = sd_round(p, w, h, lean);
    } else {
        let c = p - vec2<f32>(w, h) * 0.5;
        d = sd_star(vec2<f32>(c.x, -c.y), w * 0.5, lean);
    }
    let cov = clamp(0.5 - d / px, 0.0, 1.0);
    let v = clamp(p.y / h, 0.0, 1.0);
    let u = clamp(xs / w, 0.0, 1.0);
    let dout = max(d, 0.0);
    let outside = step(0.0, d);
    var col = vec3<f32>(0.0);
    var a = cov;
    var glow = vec3<f32>(0.0);

    if material == 0 {
        // Flat colour.
        col = ca.rgb;
        a = cov * ca.a;
    } else if material == 3 {
        // The difficulty slab: lit acrylic. m0 = (light centre, reach,
        // openness, skew), m1.x = pointer across the slab.
        let c = m0.x;
        let reach = m0.y;
        let k = m0.z;
        let skew = m0.w;
        let dd = max(abs(xs - c) - reach * 0.75, 0.0) / (reach * 0.9 + 18.0);
        let s = exp(-dd * dd * 2.2) * k;
        let lit = ca.rgb * mix(1.2, 0.78, v);
        let base = cb.rgb * mix(1.3, 0.8, v);
        col = mix(base, lit, s);
        col += vec3<f32>(1.0) * gauss((xs - c) / (reach * 0.85)) * (1.0 - v) * k * 0.12;
        col += vec3<f32>(0.09) * (1.0 - smoothstep(0.44, 0.5, v));
        col += vec3<f32>(0.14) * gauss((xs - m1.x) / 48.0) * (1.0 - smoothstep(0.0, 0.55, v));
        let x2 = xs - skew * (h - p.y) / h;
        let lead = c - reach;
        col = mix(col, vec3<f32>(1.0), band(x2, lead + 6.0, 3.5, px) * 0.8 * k);
        col = mix(col, vec3<f32>(1.0), band(x2, lead + 12.5, 1.8, px) * 0.5 * k);
        col += vec3<f32>(0.22) * clamp(1.0 - p.y / (2.5 * px + 0.5), 0.0, 1.0);
        col *= 1.0 - 0.3 * clamp(1.0 - (h - p.y) / 1.3, 0.0, 1.0);
        col = mix(col, mix(ca.rgb, vec3<f32>(1.0), 0.55), clamp(1.0 - abs(d + 0.45) / 0.55, 0.0, 1.0) * 0.5);
        a = cov * ca.a;
        let near = gauss((xs - c) / (reach * 1.5));
        glow = ca.rgb * exp(-dout / 9.0) * 0.5 * k * near * (0.75 + 0.5 * level) * outside;
    } else if material == 4 {
        // A chart column lit from its cut top. m0 = (emission, body alpha).
        let top = lean * (1.0 - p.x / w);
        let t = p.y - top;
        col = mix(ca.rgb, cb.rgb, smoothstep(0.0, 10.0, t));
        col = mix(col, vec3<f32>(1.0), clamp(1.0 - t / (1.6 * px + 0.2), 0.0, 1.0) * 0.6 * step(-0.25, t));
        col *= 0.9 + 0.1 * smoothstep(0.0, 1.8, p.x) * smoothstep(0.0, 1.8, w - p.x);
        let e = m0.x;
        col *= 1.0 + e * 0.35;
        a = cov * m0.y;
        glow = cb.rgb * exp(-dout / 5.0) * e * 0.55 * outside;
    } else if material == 5 {
        // A perfect grade's foil. m0 = (flash, glow strength).
        let t = u * 0.9 - v * 0.45 + tilt.x * 0.7 + tilt.y * 0.4 + time * 0.012;
        let ir = 0.5 + 0.5 * cos(6.2831853 * (t * 1.4 + vec3<f32>(0.0, 0.33, 0.67)));
        let base = mix(cb.rgb, ca.rgb, smoothstep(0.0, 0.6, v)) * mix(1.0, 0.72, smoothstep(0.5, 1.0, v));
        col = mix(base, base * 0.55 + ir * 0.6, 0.3);
        col *= 0.95 + 0.09 * hash2(vec2<f32>(floor(p.y * 1.8), 3.0));
        let sp = vec2<f32>((0.5 + tilt.x * 0.45) * w, (0.28 - tilt.y * 0.22) * h);
        let sq = (vec2<f32>(xs, p.y) - sp) / vec2<f32>(w * 0.24, h * 0.55);
        col += vec3<f32>(0.42) * exp(-dot(sq, sq));
        col += vec3<f32>(0.15) * (1.0 - smoothstep(0.44, 0.5, v));
        col = mix(col, vec3<f32>(1.0), band(xs, w * 0.15, w * 0.055, px) * 0.55);
        col = mix(col, vec3<f32>(1.0), band(xs, w * 0.235, w * 0.022, px) * 0.35);
        col = mix(col, vec3<f32>(1.0), clamp(1.0 - abs(d + 0.45) / 0.6, 0.0, 1.0) * 0.5);
        col += vec3<f32>(m0.x * 0.55);
        glow = ca.rgb * exp(-dout / (6.5 + 4.5 * level)) * (m0.y * (0.5 + 0.5 * level) + m0.x * 1.6) * outside;
    } else if material == 6 {
        // A dark plate with a rim. m0 = (gold, flash, glow).
        let rimw = 0.75;
        let rm = clamp((d + rimw) / px + 0.5, 0.0, 1.0);
        let inside = cb.rgb * mix(1.45, 0.75, v) + vec3<f32>(0.045) * (1.0 - smoothstep(0.44, 0.5, v));
        var rc = ca.rgb;
        if m0.x > 0.5 {
            rc = rc * mix(1.25, 0.72, v) + vec3<f32>(0.45) * gauss((xs - (0.5 + tilt.x * 0.45) * w) / (w * 0.16));
        }
        col = mix(inside, rc, rm * ca.a);
        col += vec3<f32>(m0.y * 0.4);
        glow = ca.rgb * exp(-dout / 4.0) * (m0.y + m0.z) * outside;
    } else if material == 7 {
        // A star. m0.x = glow.
        col = mix(ca.rgb, cb.rgb, v);
        col += vec3<f32>(0.4) * gauss((p.x / w - (0.5 + tilt.x * 0.4)) / 0.25) * (1.0 - v);
        col *= 0.82 + 0.18 * clamp(-d / 0.9, 0.0, 1.0);
        a = cov * ca.a;
        glow = cb.rgb * exp(-dout / 2.2) * m0.x * outside;
    } else if material == 8 {
        // The judgment tube. m0 = (filled to, glow, leading light);
        // segment ends m1.xyzw, m2.xyz (the seventh runs to the end).
        var ends = array<f32, 7>(m1.x, m1.y, m1.z, m1.w, m2.x, m2.y, m2.z);
        var judge = JUDGE;
        var sc = judge[6];
        for (var i = 0; i < 7; i++) {
            if xs < ends[i] {
                sc = judge[i];
                break;
            }
        }
        let shade_v = 0.7 + 0.5 * gauss((v - 0.36) / 0.24);
        let filled = sc * shade_v + vec3<f32>(0.2) * gauss((v - 0.3) / 0.12);
        let fm = clamp((m0.x - xs) / px + 0.5, 0.0, 1.0);
        col = mix(vec3<f32>(0.075), filled, fm);
        a = cov * mix(0.7, 1.0, fm);
        col += vec3<f32>(0.7) * gauss((xs - m0.x) / 3.0) * m0.z * fm;
        glow = sc * exp(-dout / 3.5) * m0.y * fm * outside;
    }

    // Glows reach nothing before the quad's edge.
    glow *= 1.0 - smoothstep(0.35 * margin, 0.92 * margin, dout);
    a *= alpha;
    return vec4<f32>(col * a + glow * alpha * (1.0 - a), a);
}
