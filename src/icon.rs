/// Renders the custom AiPatch Windows 11 Fluent icon (dark glass squircle with luminous < ✦ > emblem)
/// using 4x4 supersampling for crisp edges across all sizes (16px to 256px).
pub fn render_icon_rgba(size: u32) -> Vec<u8> {
    let mut pixels = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;

    for py in 0..size {
        for px in 0..size {
            let mut acc_r = 0.0_f32;
            let mut acc_g = 0.0_f32;
            let mut acc_b = 0.0_f32;
            let mut acc_a = 0.0_f32;

            // 4x4 supersampling for smooth vector-quality anti-aliasing
            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = (px as f32 + (sx as f32 + 0.5) * 0.25) / s;
                    let fy = (py as f32 + (sy as f32 + 0.5) * 0.25) / s;
                    let u = fx * 2.0 - 1.0;
                    let v = fy * 2.0 - 1.0;

                    let (r, g, b, a) = sample_icon(u, v);
                    acc_r += r * a;
                    acc_g += g * a;
                    acc_b += b * a;
                    acc_a += a;
                }
            }

            let a = (acc_a / 16.0).clamp(0.0, 1.0);
            let idx = ((py * size + px) * 4) as usize;
            if a > 0.0001 {
                pixels[idx] = ((acc_r / acc_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                pixels[idx + 1] = ((acc_g / acc_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                pixels[idx + 2] = ((acc_b / acc_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                pixels[idx + 3] = (a * 255.0).round() as u8;
            }
        }
    }

    pixels
}

fn sample_icon(u: f32, v: f32) -> (f32, f32, f32, f32) {
    // 1. Rounded Fluent squircle background
    let box_d = sd_rounded_box(u, v, 0.88, 0.88, 0.34);
    let aa = 0.015;
    let mask = smoothstep(aa, -aa, box_d);
    if mask <= 0.0001 {
        return (0.0, 0.0, 0.0, 0.0);
    }

    // Modern dark diagonal gradient (Midnight Navy -> Deep Slate)
    let t_bg = ((u + v) * 0.25 + 0.5).clamp(0.0, 1.0);
    let mut r = lerp(0.075, 0.040, t_bg);
    let mut g = lerp(0.115, 0.062, t_bg);
    let mut b = lerp(0.200, 0.118, t_bg);

    // Subtle top-left glassmorphic specular sheen
    let sheen_d = ((u + 0.48).powi(2) + (v + 0.56).powi(2)).sqrt();
    let sheen = (-sheen_d * sheen_d * 1.8).exp() * 0.14;
    r += sheen * 0.45;
    g += sheen * 0.78;
    b += sheen * 1.00;

    // Soft ambient glow behind the central < ✦ > emblem
    let glow_left = (-((u + 0.30).powi(2) + v.powi(2)) * 4.5).exp() * 0.22;
    let glow_right = (-((u - 0.30).powi(2) + v.powi(2)) * 4.5).exp() * 0.22;
    let glow_center = (-(u * u + v * v) * 7.0).exp() * 0.24;

    r += glow_left * 0.18 + glow_right * 0.15 + glow_center * 0.55;
    g += glow_left * 0.72 + glow_right * 0.85 + glow_center * 0.90;
    b += glow_left * 1.00 + glow_right * 0.68 + glow_center * 1.00;

    // Crisp Fluent glass rim highlight along the squircle border
    let rim = smoothstep(0.036, 0.0, (box_d + 0.022).abs());
    let rim_strength = lerp(0.38, 0.12, t_bg) * rim;
    r = lerp(r, 0.45, rim_strength);
    g = lerp(g, 0.82, rim_strength);
    b = lerp(b, 0.98, rim_strength);

    // 2. Left code chevron '<' (Fluent Electric Blue)
    let d_left = sd_segment(u, v, -0.24, -0.26, -0.54, 0.0)
        .min(sd_segment(u, v, -0.54, 0.0, -0.24, 0.26))
        - 0.072;
    let left_alpha = smoothstep(0.014, -0.014, d_left);
    if left_alpha > 0.0 {
        let lt = ((v + 0.3) / 0.6).clamp(0.0, 1.0);
        let lr = lerp(0.38, 0.20, lt);
        let lg = lerp(0.84, 0.64, lt);
        let lb = lerp(1.00, 0.98, lt);
        r = lerp(r, lr, left_alpha);
        g = lerp(g, lg, left_alpha);
        b = lerp(b, lb, left_alpha);
    }

    // 3. Right code chevron '>' (Modern Emerald/Teal)
    let d_right = sd_segment(u, v, 0.24, -0.26, 0.54, 0.0)
        .min(sd_segment(u, v, 0.54, 0.0, 0.24, 0.26))
        - 0.072;
    let right_alpha = smoothstep(0.014, -0.014, d_right);
    if right_alpha > 0.0 {
        let rt = ((v + 0.3) / 0.6).clamp(0.0, 1.0);
        let rr = lerp(0.24, 0.16, rt);
        let rg = lerp(0.92, 0.78, rt);
        let rb = lerp(0.76, 0.56, rt);
        r = lerp(r, rr, right_alpha);
        g = lerp(g, rg, right_alpha);
        b = lerp(b, rb, right_alpha);
    }

    // 4. Central 4-pointed AI sparkle '✦'
    let sx = (u.abs() / 0.215).powf(0.56);
    let sy = (v.abs() / 0.315).powf(0.56);
    let star_val = sx + sy;
    let star_alpha = smoothstep(1.04, 0.94, star_val);
    if star_alpha > 0.0 {
        let dist_c = (u * u + v * v).sqrt().clamp(0.0, 0.32) / 0.32;
        let sr = lerp(1.00, 0.72, dist_c);
        let sg = lerp(1.00, 0.95, dist_c);
        let sb = 1.00;
        r = lerp(r, sr, star_alpha);
        g = lerp(g, sg, star_alpha);
        b = lerp(b, sb, star_alpha);
    }

    (
        r.clamp(0.0, 1.0),
        g.clamp(0.0, 1.0),
        b.clamp(0.0, 1.0),
        mask,
    )
}

fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    let out_x = qx.max(0.0);
    let out_y = qy.max(0.0);
    (out_x * out_x + out_y * out_y).sqrt() + qx.max(qy).min(0.0) - r
}

fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay)).clamp(0.0, 1.0);
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
