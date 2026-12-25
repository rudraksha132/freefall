//! Crisp premultiplied 32-bit BGRA software canvas with anti-aliased SDF
//! primitives matching Freefall macOS visuals (`DropShape`, rounded cards,
//! pills, countdown arcs, shimmer, arrows, click ripples, and tray icons).
//! OS-neutral so rendering logic is testable on any platform.

use std::f64::consts::PI;

use crate::companion::{BuddyState, Color, Palette};

pub struct Canvas {
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA bytes (4 bytes per pixel), top-down rows.
    pub data: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0u8; (width as usize) * (height as usize) * 4],
        }
    }

    pub fn clear(&mut self, color: Color) {
        let (b, g, r, a) = premul(color);
        for px in self.data.chunks_exact_mut(4) {
            px[0] = b;
            px[1] = g;
            px[2] = r;
            px[3] = a;
        }
    }

    #[inline]
    pub fn blend_px(&mut self, x: i32, y: i32, c: Color, coverage: f64) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || coverage <= 0.001 {
            return;
        }
        let sa = (c.a as f64 / 255.0) * coverage.clamp(0.0, 1.0);
        if sa <= 0.001 {
            return;
        }
        let sr = (c.r as f64 / 255.0) * sa;
        let sg = (c.g as f64 / 255.0) * sa;
        let sb = (c.b as f64 / 255.0) * sa;
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let inv = 1.0 - sa;
        let db = self.data[idx] as f64 / 255.0;
        let dg = self.data[idx + 1] as f64 / 255.0;
        let dr = self.data[idx + 2] as f64 / 255.0;
        let da = self.data[idx + 3] as f64 / 255.0;
        self.data[idx] = ((sb + db * inv).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        self.data[idx + 1] = ((sg + dg * inv).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        self.data[idx + 2] = ((sr + dr * inv).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        self.data[idx + 3] = ((sa + da * inv).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    }

    pub fn fill_round_rect(&mut self, x: f64, y: f64, w: f64, h: f64, radius: f64, color: Color) {
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        let x0 = (x - 1.5).floor().max(0.0) as i32;
        let y0 = (y - 1.5).floor().max(0.0) as i32;
        let x1 = (x + w + 1.5).ceil().min(self.width as f64 - 1.0) as i32;
        let y1 = (y + h + 1.5).ceil().min(self.height as f64 - 1.0) as i32;
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hw = w * 0.5;
        let hh = h * 0.5;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let d = sd_round_rect(px as f64 + 0.5 - cx, py as f64 + 0.5 - cy, hw, hh, r);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, color, cov);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stroke_round_rect(&mut self, x: f64, y: f64, w: f64, h: f64, radius: f64, thickness: f64, color: Color) {
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        let half = thickness * 0.5;
        let pad = half + 1.5;
        let x0 = (x - pad).floor().max(0.0) as i32;
        let y0 = (y - pad).floor().max(0.0) as i32;
        let x1 = (x + w + pad).ceil().min(self.width as f64 - 1.0) as i32;
        let y1 = (y + h + pad).ceil().min(self.height as f64 - 1.0) as i32;
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hw = w * 0.5;
        let hh = h * 0.5;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let d = sd_round_rect(px as f64 + 0.5 - cx, py as f64 + 0.5 - cy, hw, hh, r);
                let cov = (half + 0.5 - d.abs()).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, color, cov);
                }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: f64, cy: f64, radius: f64, color: Color) {
        let x0 = (cx - radius - 1.5).floor().max(0.0) as i32;
        let y0 = (cy - radius - 1.5).floor().max(0.0) as i32;
        let x1 = (cx + radius + 1.5).ceil().min(self.width as f64 - 1.0) as i32;
        let y1 = (cy + radius + 1.5).ceil().min(self.height as f64 - 1.0) as i32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let d = (px as f64 + 0.5 - cx).hypot(py as f64 + 0.5 - cy) - radius;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, color, cov);
                }
            }
        }
    }

    pub fn stroke_circle(&mut self, cx: f64, cy: f64, radius: f64, thickness: f64, color: Color) {
        let half = thickness * 0.5;
        let pad = radius + half + 1.5;
        let x0 = (cx - pad).floor().max(0.0) as i32;
        let y0 = (cy - pad).floor().max(0.0) as i32;
        let x1 = (cx + pad).ceil().min(self.width as f64 - 1.0) as i32;
        let y1 = (cy + pad).ceil().min(self.height as f64 - 1.0) as i32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let d = (px as f64 + 0.5 - cx).hypot(py as f64 + 0.5 - cy) - radius;
                let cov = (half + 0.5 - d.abs()).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, color, cov);
                }
            }
        }
    }

    /// Countdown ring arc starting at 12 o'clock going clockwise for `fraction` (0..=1).
    pub fn stroke_arc(&mut self, cx: f64, cy: f64, radius: f64, thickness: f64, fraction: f64, color: Color) {
        let frac = fraction.clamp(0.0, 1.0);
        if frac <= 0.001 {
            return;
        }
        let half = thickness * 0.5;
        let pad = radius + half + 1.5;
        let x0 = (cx - pad).floor().max(0.0) as i32;
        let y0 = (cy - pad).floor().max(0.0) as i32;
        let x1 = (cx + pad).ceil().min(self.width as f64 - 1.0) as i32;
        let y1 = (cy + pad).ceil().min(self.height as f64 - 1.0) as i32;
        let max_angle = frac * 2.0 * PI;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let dx = px as f64 + 0.5 - cx;
                let dy = py as f64 + 0.5 - cy;
                let d = dx.hypot(dy) - radius;
                let cov = (half + 0.5 - d.abs()).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let mut angle = dy.atan2(dx) + PI * 0.5;
                if angle < 0.0 {
                    angle += 2.0 * PI;
                }
                if angle <= max_angle {
                    self.blend_px(px, py, color, cov);
                }
            }
        }
    }

    pub fn draw_line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, thickness: f64, color: Color) {
        let half = thickness * 0.5;
        let pad = half + 1.5;
        let min_x = (x1.min(x2) - pad).floor().max(0.0) as i32;
        let min_y = (y1.min(y2) - pad).floor().max(0.0) as i32;
        let max_x = (x1.max(x2) + pad).ceil().min(self.width as f64 - 1.0) as i32;
        let max_y = (y1.max(y2) + pad).ceil().min(self.height as f64 - 1.0) as i32;
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let d = dist_to_segment(px as f64 + 0.5, py as f64 + 0.5, x1, y1, x2, y2);
                let cov = (half + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, color, cov);
                }
            }
        }
    }

    pub fn draw_arrow(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, color: Color) {
        let angle = (y2 - y1).atan2(x2 - x1);
        let head = 14.0;
        let bx = x2 - angle.cos() * head * 0.6;
        let by = y2 - angle.sin() * head * 0.6;
        self.draw_line(x1, y1, bx, by, 3.0, color);
        let l = (
            x2 - (angle - PI / 7.0).cos() * head,
            y2 - (angle - PI / 7.0).sin() * head,
        );
        let r = (
            x2 - (angle + PI / 7.0).cos() * head,
            y2 - (angle + PI / 7.0).sin() * head,
        );
        self.fill_triangle((x2, y2), l, r, color);
    }

    pub fn fill_triangle(&mut self, a: (f64, f64), b: (f64, f64), c: (f64, f64), color: Color) {
        let min_x = a.0.min(b.0).min(c.0).floor().max(0.0) as i32;
        let min_y = a.1.min(b.1).min(c.1).floor().max(0.0) as i32;
        let max_x = a.0.max(b.0).max(c.0).ceil().min(self.width as f64 - 1.0) as i32;
        let max_y = a.1.max(b.1).max(c.1).ceil().min(self.height as f64 - 1.0) as i32;
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let d = sd_triangle((px as f64 + 0.5, py as f64 + 0.5), a, b, c);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(px, py, color, cov);
                }
            }
        }
    }

    pub fn draw_checkmark(&mut self, cx: f64, cy: f64, size: f64, thickness: f64, color: Color) {
        let p0 = (cx - size * 0.42, cy + size * 0.02);
        let p1 = (cx - size * 0.10, cy + size * 0.36);
        let p2 = (cx + size * 0.46, cy - size * 0.34);
        self.draw_line(p0.0, p0.1, p1.0, p1.1, thickness, color);
        self.draw_line(p1.0, p1.1, p2.0, p2.1, thickness, color);
    }

    pub fn draw_gear(&mut self, cx: f64, cy: f64, radius: f64, color: Color) {
        self.stroke_circle(cx, cy, radius * 0.62, 1.6, color);
        self.fill_circle(cx, cy, radius * 0.22, Color::rgba(0, 0, 0, 0));
        for i in 0..8 {
            let a = i as f64 * (PI / 4.0);
            let x1 = cx + a.cos() * radius * 0.72;
            let y1 = cy + a.sin() * radius * 0.72;
            let x2 = cx + a.cos() * radius;
            let y2 = cy + a.sin() * radius;
            self.draw_line(x1, y1, x2, y2, 1.8, color);
        }
    }

    /// Exact port of macOS `DropShape` + `BuddyView` rendered at `(tip_x, tip_y)`
    /// inside a `size` box (logical 28x28 scaled up cleanly).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_drop(
        &mut self,
        box_x: f64,
        box_y: f64,
        size: f64,
        state: BuddyState,
        palette: &Palette,
        tilt_deg: f64,
        time: f64,
        with_glow: bool,
    ) {
        let k = size / 28.0;
        let cx = box_x + 16.0 * k;
        let cy = box_y + 16.0 * k;
        let (c0, c1) = palette.buddy_gradient(state);

        if with_glow {
            let glow_col = match state {
                BuddyState::Waiting | BuddyState::Paused => palette.hold.with_alpha(52),
                BuddyState::Error => palette.cutaway.with_alpha(48),
                BuddyState::Working => palette.canopy.with_alpha(68),
                _ => palette.canopy.with_alpha(48),
            };
            self.fill_circle(cx, cy + 2.0 * k, 13.5 * k, glow_col);
        }

        let rad = -tilt_deg * PI / 180.0;
        let cos_a = rad.cos();
        let sin_a = rad.sin();
        let pad = size * 0.55;
        let x0 = (cx - pad).floor().max(0.0) as i32;
        let y0 = (cy - pad).floor().max(0.0) as i32;
        let x1 = (cx + pad).ceil().min(self.width as f64 - 1.0) as i32;
        let y1 = (cy + pad).ceil().min(self.height as f64 - 1.0) as i32;
        let shimmer_phase = (time % 1.1) / 1.1;

        for py in y0..=y1 {
            for px in x0..=x1 {
                let lx = (px as f64 + 0.5 - cx) / k;
                let ly = (py as f64 + 0.5 - cy) / k;
                let rx = lx * cos_a - ly * sin_a + 16.0;
                let ry = lx * sin_a + ly * cos_a + 16.0;

                let d = sd_drop(rx, ry);
                let fill_cov = (0.5 / k - d).clamp(0.0, 1.0);
                if fill_cov > 0.0 {
                    let t = ((rx + ry - 6.0) / 36.0).clamp(0.0, 1.0);
                    let mut col = lerp_color(c0, c1, t);
                    if state == BuddyState::Thinking {
                        let band = ((rx - (-10.0 + 48.0 * shimmer_phase)) + (ry - 16.0) * 0.45).abs();
                        if band < 5.0 {
                            let s = (1.0 - band / 5.0) * 0.55;
                            col = lerp_color(col, Color::rgba(255, 255, 255, 255), s);
                        }
                    }
                    // Specular highlight near upper-left of circle body.
                    let hx = (rx - 12.5) * 0.707 + (ry - 12.5) * 0.707;
                    let hy = -(rx - 12.5) * 0.707 + (ry - 12.5) * 0.707;
                    let hd = (hx / 4.4).powi(2) + (hy / 2.9).powi(2);
                    if hd < 1.0 {
                        col = lerp_color(col, Color::rgba(255, 255, 255, 255), (1.0 - hd) * 0.36);
                    }
                    self.blend_px(px, py, col, fill_cov);
                }

                // Crisp white outline only on the floating screen-space companion so it pops over any window.
                if with_glow {
                    let rim = (0.8 + 0.4 / k - d.abs()).clamp(0.0, 1.0);
                    if rim > 0.0 {
                        self.blend_px(px, py, Color::rgba(255, 255, 255, 240), rim);
                    }
                }
            }
        }

        // Inner state glyph (pause bars, checkmark, or "!").
        let white = Color::rgba(255, 255, 255, 255);
        match state {
            BuddyState::Paused | BuddyState::Waiting => {
                self.fill_round_rect(cx - 3.3 * k, cy - 3.5 * k, 2.2 * k, 7.0 * k, 0.9 * k, white);
                self.fill_round_rect(cx + 1.1 * k, cy - 3.5 * k, 2.2 * k, 7.0 * k, 0.9 * k, white);
            }
            BuddyState::Done => {
                self.draw_checkmark(cx, cy, 8.2 * k, 1.8 * k, white);
            }
            BuddyState::Error => {
                self.fill_round_rect(cx - 1.1 * k, cy - 4.5 * k, 2.2 * k, 5.4 * k, 0.9 * k, white);
                self.fill_circle(cx, cy + 3.2 * k, 1.2 * k, white);
            }
            _ => {}
        }
    }

    pub fn fill_dashed_round_rect(&mut self, x: f64, y: f64, w: f64, h: f64, thickness: f64, color: Color) {
        let mut draw_edge = |x1: f64, y1: f64, x2: f64, y2: f64| {
            let len = (x2 - x1).hypot(y2 - y1);
            if len < 1.0 {
                return;
            }
            let dash = 8.0;
            let gap = 6.0;
            let mut d = 0.0;
            while d < len {
                let d_end = (d + dash).min(len);
                let t0 = d / len;
                let t1 = d_end / len;
                self.draw_line(
                    x1 + (x2 - x1) * t0,
                    y1 + (y2 - y1) * t0,
                    x1 + (x2 - x1) * t1,
                    y1 + (y2 - y1) * t1,
                    thickness,
                    color,
                );
                d += dash + gap;
            }
        };
        draw_edge(x, y, x + w, y);
        draw_edge(x + w, y, x + w, y + h);
        draw_edge(x + w, y + h, x, y + h);
        draw_edge(x, y + h, x, y);
    }

    /// Generate a crisp 32-bit BGRA bitmap matching `docs/favicon.svg`
    /// (`#ff9a6a` -> `#ff6a35` -> `#e8532b` + specular highlight) for tray & window icons.
    pub fn tray_icon_bgra(size: u32) -> Vec<u8> {
        let mut data = vec![0u8; (size as usize) * (size as usize) * 4];
        let scale = 64.0 / size.max(1) as f64;
        let ang = 40.0 * PI / 180.0;
        let ca = ang.cos();
        let sa = ang.sin();
        let c0 = Color::hex(0xFF9A6A, 255);
        let c1 = Color::hex(0xFF6A35, 255);
        let c2 = Color::hex(0xE8532B, 255);
        for py in 0..size {
            for px in 0..size {
                let mut r_acc = 0.0;
                let mut g_acc = 0.0;
                let mut b_acc = 0.0;
                let mut a_acc = 0.0;
                for sy in 0..2 {
                    for sx in 0..2 {
                        let x = (px as f64 + (sx as f64 + 0.5) * 0.5) * scale;
                        let y = (py as f64 + (sy as f64 + 0.5) * 0.5) * scale;
                        let dc = (x - 38.0).hypot(y - 38.0) - 24.0;
                        let dt = sd_triangle((x, y), (6.0, 4.0), (44.0, 15.0), (15.0, 45.0));
                        let d = dc.min(dt);
                        let cov = (0.5 - d / scale).clamp(0.0, 1.0);
                        if cov > 0.0 {
                            let t = ((x + y) / 128.0).clamp(0.0, 1.0);
                            let mut col = if t < 0.55 {
                                lerp_color(c0, c1, t / 0.55)
                            } else {
                                lerp_color(c1, c2, (t - 0.55) / 0.45)
                            };
                            let dx = x - 33.0;
                            let dy = y - 27.0;
                            let ex = dx * ca - dy * sa;
                            let ey = dx * sa + dy * ca;
                            let ed = (ex / 9.0).powi(2) + (ey / 5.5).powi(2);
                            if ed < 1.0 {
                                let hl = 0.35 * ((1.0 - ed) * 2.2).clamp(0.0, 1.0);
                                col = lerp_color(col, Color::rgba(255, 255, 255, 255), hl);
                            }
                            r_acc += col.r as f64 * cov;
                            g_acc += col.g as f64 * cov;
                            b_acc += col.b as f64 * cov;
                            a_acc += cov;
                        }
                    }
                }
                if a_acc > 0.001 {
                    let inv = 1.0 / a_acc;
                    let idx = ((py as usize) * (size as usize) + (px as usize)) * 4;
                    data[idx] = (b_acc * inv).clamp(0.0, 255.0).round() as u8;
                    data[idx + 1] = (g_acc * inv).clamp(0.0, 255.0).round() as u8;
                    data[idx + 2] = (r_acc * inv).clamp(0.0, 255.0).round() as u8;
                    data[idx + 3] = ((a_acc * 0.25) * 255.0).clamp(0.0, 255.0).round() as u8;
                }
            }
        }
        data
    }
}

fn premul(c: Color) -> (u8, u8, u8, u8) {
    let f = c.a as f64 / 255.0;
    (
        (c.b as f64 * f + 0.5) as u8,
        (c.g as f64 * f + 0.5) as u8,
        (c.r as f64 * f + 0.5) as u8,
        c.a,
    )
}

fn lerp_color(a: Color, b: Color, t: f64) -> Color {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t + 0.5) as u8;
    Color::rgba(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b), mix(a.a, b.a))
}

fn sd_round_rect(px: f64, py: f64, hw: f64, hh: f64, r: f64) -> f64 {
    let qx = px.abs() - hw + r;
    let qy = py.abs() - hh + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

fn dist_to_segment(px: f64, py: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len_sq = dx * dx + dy * dy;
    if len_sq < 1e-6 {
        return (px - x1).hypot(py - y1);
    }
    let t = (((px - x1) * dx + (py - y1) * dy) / len_sq).clamp(0.0, 1.0);
    (px - (x1 + t * dx)).hypot(py - (y1 + t * dy))
}

fn sd_triangle(p: (f64, f64), a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> f64 {
    let d1 = dist_to_segment(p.0, p.1, a.0, a.1, b.0, b.1);
    let d2 = dist_to_segment(p.0, p.1, b.0, b.1, c.0, c.1);
    let d3 = dist_to_segment(p.0, p.1, c.0, c.1, a.0, a.1);
    let min_d = d1.min(d2).min(d3);
    let s1 = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let s2 = (c.0 - b.0) * (p.1 - b.1) - (c.1 - b.1) * (p.0 - b.0);
    let s3 = (a.0 - c.0) * (p.1 - c.1) - (a.1 - c.1) * (p.0 - c.0);
    let inside = (s1 >= 0.0 && s2 >= 0.0 && s3 >= 0.0) || (s1 <= 0.0 && s2 <= 0.0 && s3 <= 0.0);
    if inside { -min_d } else { min_d }
}

/// Exact union SDF of the macOS `DropShape`: circle (16, 16, r=9) + tangent cone tip (3, 3).
fn sd_drop(x: f64, y: f64) -> f64 {
    let d_circle = (x - 16.0).hypot(y - 16.0) - 9.0;
    let d_tip = sd_triangle((x, y), (3.0, 3.0), (18.43, 7.34), (7.34, 18.43));
    d_circle.min(d_tip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_drop_icon_and_primitives_with_alpha() {
        let icon = Canvas::tray_icon_bgra(32);
        assert_eq!(icon.len(), 32 * 32 * 4);
        let opaque = icon.chunks_exact(4).filter(|p| p[3] > 200).count();
        assert!(opaque > 150, "expected visible Drop icon pixels, got {opaque}");

        let mut c = Canvas::new(120, 80);
        let p = Palette::dark();
        c.fill_round_rect(8.0, 8.0, 100.0, 40.0, 10.0, p.surface);
        c.stroke_arc(30.0, 30.0, 10.0, 2.5, 0.75, p.hold);
        c.draw_drop(40.0, 12.0, 28.0, BuddyState::Working, &p, 15.0, 0.4, true);
        let center_idx = (30 * 120 + 56) * 4;
        assert!(c.data[center_idx + 3] > 200);
    }
}
