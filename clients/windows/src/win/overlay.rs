//! Transparent layered click-through companion overlay matching macOS
//! `Overlay.swift` + `BuddyViews.swift`:
//! - Floating Drop companion with quadratic Bezier arc flight, tilt, glow,
//!   breathing, 12 trail dots, and expanding click ripple.
//! - Frosted LabelPill under the Drop with clickable Stop button.
//! - ConfirmPill with countdown arc ring and clickable Cancel / Now buttons
//!   (drops injected input tagged with `EXTRA_INFO` so the agent can never
//!   approve its own confirmation).
//! - SpeechBubble next to the Drop when Freefall speaks (`say`).
//! - `ink.draw` visual marks (circles, highlights, arrows, labels) rendered on a
//!   separate lightweight click-through window only when marks are active.
//! - Excluded from screen capture via `WDA_EXCLUDEFROMCAPTURE`.

use std::cell::RefCell;
use std::ptr::copy_nonoverlapping;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HGDIOBJ, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetCursorPos, GetMessageExtraInfo, GetSystemMetrics,
    GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, IDC_HAND, LoadCursorW, RegisterClassW, SM_CXSCREEN, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WM_LBUTTONDOWN, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::canvas::Canvas;
use crate::companion::{BuddyModel, BuddyState, Color, Palette, Point2, TIP_TO_CENTER_X, TIP_TO_CENTER_Y};
use crate::keys::EXTRA_INFO;
use crate::win::env::{draw_text_alpha, font_weight, measure_text};

#[derive(Debug, Clone)]
pub enum OverlayAction {
    StopTask,
    Confirm { confirm_id: String, approved: bool },
}

#[derive(Default)]
struct HitRects {
    pill: Option<RECT>,
    stop_btn: Option<RECT>,
    cancel_btn: Option<RECT>,
    now_btn: Option<RECT>,
    confirm_id: Option<String>,
}

struct OverlayInner {
    hwnd: HWND,
    ink_hwnd: HWND,
    hits: HitRects,
    actions: Vec<OverlayAction>,
    interactive: bool,
    visible: bool,
    ink_visible: bool,
    scale: f64,
}

thread_local! {
    static OVERLAY_CTX: RefCell<Option<OverlayInner>> = const { RefCell::new(None) };
}

pub struct CompanionOverlay {
    pub model: BuddyModel,
    enabled: bool,
    last_w: u32,
    last_h: u32,
}

impl CompanionOverlay {
    pub fn new(enabled: bool, scale: f64) -> Result<Self, String> {
        let hinst = unsafe { GetModuleHandleW(None).map_err(|e| format!("overlay module: {e}"))? };
        let cls = w!("FreefallCompanionOverlay");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(overlay_wndproc),
            hInstance: hinst.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: cls,
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let ex_style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                cls,
                w!("Freefall Companion"),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("overlay window: {e}"))?
        };
        let ink_hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                cls,
                w!("Freefall Ink"),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("ink overlay window: {e}"))?
        };
        unsafe {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            let _ = SetWindowDisplayAffinity(ink_hwnd, WDA_EXCLUDEFROMCAPTURE);
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
            let _ = SetWindowLongPtrW(ink_hwnd, GWLP_USERDATA, 2);
        }
        OVERLAY_CTX.with(|cell| {
            *cell.borrow_mut() = Some(OverlayInner {
                hwnd,
                ink_hwnd,
                hits: HitRects::default(),
                actions: Vec::new(),
                interactive: false,
                visible: false,
                ink_visible: false,
                scale: scale.max(1.0),
            });
        });

        let ptr = current_pointer();
        Ok(Self {
            model: BuddyModel::new(Point2::new(ptr.x + 24.0, ptr.y + 20.0)),
            enabled,
            last_w: 0,
            last_h: 0,
        })
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.hide();
        }
    }

    pub fn set_scale(&mut self, scale: f64) {
        OVERLAY_CTX.with(|cell| {
            if let Some(inner) = cell.borrow_mut().as_mut() {
                inner.scale = scale.max(1.0);
            }
        });
    }

    pub fn drain_actions(&self) -> Vec<OverlayAction> {
        OVERLAY_CTX.with(|cell| {
            if let Some(inner) = cell.borrow_mut().as_mut() {
                std::mem::take(&mut inner.actions)
            } else {
                Vec::new()
            }
        })
    }

    pub fn hide(&mut self) {
        let to_hide = OVERLAY_CTX.with(|cell| {
            let mut hwnds = Vec::new();
            if let Ok(mut guard) = cell.try_borrow_mut()
                && let Some(inner) = guard.as_mut()
            {
                if inner.visible {
                    hwnds.push(inner.hwnd);
                    inner.visible = false;
                }
                if inner.ink_visible {
                    hwnds.push(inner.ink_hwnd);
                    inner.ink_visible = false;
                }
                inner.hits = HitRects::default();
            }
            hwnds
        });
        for hwnd in to_hide {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn tick(&mut self, time: f64, palette: &Palette) {
        if !self.enabled {
            self.hide();
            return;
        }
        let pointer = current_pointer();
        self.model.advance(pointer, time);

        if !self.model.visible && self.model.ink.is_empty() && self.model.ripple.is_none() {
            self.hide();
            return;
        }

        let scale = OVERLAY_CTX.with(|cell| cell.borrow().as_ref().map(|i| i.scale).unwrap_or(1.0));
        self.render_buddy_window(time, pointer, palette, scale);
        self.render_ink_window(time);
    }

    fn render_buddy_window(&mut self, time: f64, pointer: Point2, palette: &Palette, scale: f64) {
        let should_show = self.model.visible || self.model.ripple.is_some();
        if !should_show {
            let hide_hwnd = OVERLAY_CTX.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut()
                    && let Some(inner) = guard.as_mut()
                    && inner.visible
                {
                    inner.visible = false;
                    return Some(inner.hwnd);
                }
                None
            });
            if let Some(hwnd) = hide_hwnd {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            return;
        }

        // Compute tight bounding box around the Drop, trail dots, ripple, bubble, and pill.
        let tip = self.model.pose.tip;
        let center_x = tip.x + TIP_TO_CENTER_X * scale;
        let center_y = tip.y + TIP_TO_CENTER_Y * scale;

        let mut min_x = center_x - 290.0 * scale;
        let mut min_y = center_y - 110.0 * scale;
        let mut max_x = center_x + 290.0 * scale;
        let mut max_y = center_y + 130.0 * scale;

        for dot in &self.model.pose.trail {
            min_x = min_x.min(dot.point.x - 16.0 * scale);
            min_y = min_y.min(dot.point.y - 16.0 * scale);
            max_x = max_x.max(dot.point.x + 16.0 * scale);
            max_y = max_y.max(dot.point.y + 16.0 * scale);
        }
        if let Some(r) = &self.model.ripple {
            min_x = min_x.min(r.point.x - 40.0 * scale);
            min_y = min_y.min(r.point.y - 40.0 * scale);
            max_x = max_x.max(r.point.x + 40.0 * scale);
            max_y = max_y.max(r.point.y + 40.0 * scale);
        }

        let ox = min_x.floor() as i32;
        let oy = min_y.floor() as i32;
        let w = (max_x - min_x).ceil().clamp(120.0, 1280.0 * scale) as u32;
        let h = (max_y - min_y).ceil().clamp(100.0, 720.0 * scale) as u32;
        self.last_w = w;
        self.last_h = h;

        let mut canvas = Canvas::new(w, h);
        let lx = |gx: f64| gx - ox as f64;
        let ly = |gy: f64| gy - oy as f64;

        // 1. Trail dots behind flying Drop.
        for dot in &self.model.pose.trail {
            let col = palette.canopy.scale_alpha(dot.alpha);
            canvas.fill_circle(lx(dot.point.x), ly(dot.point.y), (dot.size * 0.5) * scale, col);
        }

        // 2. Expanding click ripple ring.
        if let Some(r) = &self.model.ripple {
            let k = ((time - r.time) / 0.6).clamp(0.0, 1.0);
            let rad = (6.0 + 22.0 * k) * scale;
            let col = palette.canopy.scale_alpha(0.75 * (1.0 - k));
            canvas.stroke_circle(lx(r.point.x), ly(r.point.y), rad, 2.2 * scale, col);
        }

        let mut hits = HitRects::default();

        if self.model.visible {
            let breath_y = -1.5 * self.model.pose.breath * scale;
            let drop_size = 28.0 * scale * self.model.pose.scale;
            let box_x = lx(tip.x) - 3.0 * scale;
            let box_y = ly(tip.y) - 3.0 * scale + breath_y;
            let drop_cx = box_x + 16.0 * (drop_size / 28.0);
            let drop_cy = box_y + 16.0 * (drop_size / 28.0);

            // 3. Done burst ring.
            if let Some(bs) = self.model.burst_start {
                let k = ((time - bs) / 0.6).clamp(0.0, 1.0);
                let col = palette.landed.scale_alpha(0.6 * (1.0 - k));
                canvas.stroke_circle(drop_cx, drop_cy, (11.0 + 18.0 * k) * scale, 2.2 * scale, col);
            }

            // 4. The Drop body itself!
            canvas.draw_drop(
                box_x,
                box_y,
                drop_size,
                self.model.state,
                palette,
                self.model.pose.tilt,
                time,
                true,
            );

            // 5. SpeechBubble next to the Drop.
            if let Some(b) = &self.model.bubble {
                let max_text_w = (230.0 * scale) as i32;
                let (tw, th) = measure_text(&b.text, max_text_w, (14.0 * scale) as i32, font_weight("medium"), true);
                let bw = (tw as f64 + 24.0 * scale).max(64.0 * scale);
                let bh = (th as f64 + 16.0 * scale).max(34.0 * scale);
                let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) } as f64;
                let flip = center_x + 24.0 * scale + bw > screen_w;
                let bx = if flip {
                    drop_cx - 18.0 * scale - bw
                } else {
                    drop_cx + 18.0 * scale
                };
                let by = drop_cy - bh * 0.5;
                canvas.fill_round_rect(bx, by + 3.0 * scale, bw, bh, 12.0 * scale, Color::rgba(0, 0, 0, 52));
                canvas.fill_round_rect(bx, by, bw, bh, 12.0 * scale, palette.pill_bg);
                canvas.stroke_round_rect(bx, by, bw, bh, 12.0 * scale, 1.0, palette.hairline_strong);
                draw_text_alpha(
                    &mut canvas,
                    &b.text,
                    (bx + 12.0 * scale) as i32,
                    (by + 8.0 * scale) as i32,
                    tw + 4,
                    th + 4,
                    (14.0 * scale) as i32,
                    font_weight("medium"),
                    palette.ink,
                    true,
                );
            }

            // 6. ConfirmPill (replaces LabelPill when awaiting approval) or LabelPill.
            if let Some(conf) = &self.model.confirm {
                let rem = conf.remaining(time);
                let secs = rem.ceil() as u64;
                let frac = if conf.total > 0.0 { rem / conf.total } else { 0.0 };
                let summary_trunc: String = conf.summary.chars().take(36).collect();
                let (sw, sh) = measure_text(
                    &summary_trunc,
                    (220.0 * scale) as i32,
                    (12.0 * scale) as i32,
                    font_weight("semibold"),
                    false,
                );
                let cancel_w = 56.0 * scale;
                let now_w = 46.0 * scale;
                let ph = 34.0 * scale;
                let pw = 34.0 * scale + sw as f64 + 18.0 * scale + cancel_w + 6.0 * scale + now_w + 10.0 * scale;
                let px = (drop_cx - pw * 0.5).clamp(6.0, (w as f64 - pw - 6.0).max(6.0));
                let py = (drop_cy + 24.0 * scale).clamp(6.0, (h as f64 - ph - 6.0).max(6.0));

                canvas.fill_round_rect(px, py + 4.0 * scale, pw, ph, ph * 0.5, Color::rgba(0, 0, 0, 62));
                canvas.fill_round_rect(px, py, pw, ph, ph * 0.5, palette.pill_bg);
                canvas.stroke_round_rect(px, py, pw, ph, ph * 0.5, 1.0, palette.hold.with_alpha(190));

                // Countdown arc ring.
                let ring_cx = px + 17.0 * scale;
                let ring_cy = py + ph * 0.5;
                canvas.stroke_circle(ring_cx, ring_cy, 10.0 * scale, 2.2 * scale, palette.hairline_strong);
                canvas.stroke_arc(ring_cx, ring_cy, 10.0 * scale, 2.2 * scale, frac, palette.hold);
                let sec_str = secs.to_string();
                let (nw, nh) = measure_text(&sec_str, 30, (10.5 * scale) as i32, font_weight("bold"), false);
                draw_text_alpha(
                    &mut canvas,
                    &sec_str,
                    (ring_cx - nw as f64 * 0.5) as i32,
                    (ring_cy - nh as f64 * 0.5) as i32,
                    nw + 4,
                    nh + 4,
                    (10.5 * scale) as i32,
                    font_weight("bold"),
                    palette.ink,
                    false,
                );

                draw_text_alpha(
                    &mut canvas,
                    &summary_trunc,
                    (px + 34.0 * scale) as i32,
                    (py + (ph - sh as f64) * 0.5) as i32,
                    sw + 4,
                    sh + 4,
                    (12.0 * scale) as i32,
                    font_weight("semibold"),
                    palette.ink,
                    false,
                );

                let cx_btn = px + pw - 8.0 * scale - now_w - 6.0 * scale - cancel_w;
                let cy_btn = py + 5.0 * scale;
                let bh = ph - 10.0 * scale;
                canvas.fill_round_rect(cx_btn, cy_btn, cancel_w, bh, bh * 0.5, palette.ink);
                let (ctw, cth) = measure_text("Cancel", 80, (11.5 * scale) as i32, font_weight("semibold"), false);
                draw_text_alpha(
                    &mut canvas,
                    "Cancel",
                    (cx_btn + (cancel_w - ctw as f64) * 0.5) as i32,
                    (cy_btn + (bh - cth as f64) * 0.5) as i32,
                    ctw + 4,
                    cth + 4,
                    (11.5 * scale) as i32,
                    font_weight("semibold"),
                    palette.surface,
                    false,
                );

                let nx_btn = cx_btn + cancel_w + 6.0 * scale;
                canvas.fill_round_rect(nx_btn, cy_btn, now_w, bh, bh * 0.5, palette.canopy);
                let (ntw, nth) = measure_text("Now", 80, (11.5 * scale) as i32, font_weight("semibold"), false);
                draw_text_alpha(
                    &mut canvas,
                    "Now",
                    (nx_btn + (now_w - ntw as f64) * 0.5) as i32,
                    (cy_btn + (bh - nth as f64) * 0.5) as i32,
                    ntw + 4,
                    nth + 4,
                    (11.5 * scale) as i32,
                    font_weight("semibold"),
                    Color::rgba(255, 255, 255, 255),
                    false,
                );

                hits.pill = Some(RECT {
                    left: ox + px as i32,
                    top: oy + py as i32,
                    right: ox + (px + pw) as i32,
                    bottom: oy + (py + ph) as i32,
                });
                hits.cancel_btn = Some(RECT {
                    left: ox + cx_btn as i32,
                    top: oy + cy_btn as i32,
                    right: ox + (cx_btn + cancel_w) as i32,
                    bottom: oy + (cy_btn + bh) as i32,
                });
                hits.now_btn = Some(RECT {
                    left: ox + nx_btn as i32,
                    top: oy + cy_btn as i32,
                    right: ox + (nx_btn + now_w) as i32,
                    bottom: oy + (cy_btn + bh) as i32,
                });
                hits.confirm_id = Some(conf.confirm_id.clone());
            } else if self.model.state != BuddyState::Idle && !self.model.label_text.is_empty() {
                let (lw, lh) = measure_text(
                    &self.model.label_text,
                    (200.0 * scale) as i32,
                    (12.0 * scale) as i32,
                    font_weight("semibold"),
                    false,
                );
                let ph = 26.0 * scale;
                let pw = 24.0 * scale + lw as f64 + 10.0 * scale + 20.0 * scale + 6.0 * scale;
                let px = (drop_cx - pw * 0.5).clamp(6.0, (w as f64 - pw - 6.0).max(6.0));
                let py = (drop_cy + 24.0 * scale).clamp(6.0, (h as f64 - ph - 6.0).max(6.0));

                canvas.fill_round_rect(px, py + 3.0 * scale, pw, ph, ph * 0.5, Color::rgba(0, 0, 0, 54));
                canvas.fill_round_rect(px, py, pw, ph, ph * 0.5, palette.pill_bg);
                canvas.stroke_round_rect(px, py, pw, ph, ph * 0.5, 1.0, palette.hairline_strong);

                let dot_col = self.model.state.dot_color(palette);
                canvas.fill_circle(px + 12.0 * scale, py + ph * 0.5, 3.2 * scale, dot_col);
                draw_text_alpha(
                    &mut canvas,
                    &self.model.label_text,
                    (px + 22.0 * scale) as i32,
                    (py + (ph - lh as f64) * 0.5) as i32,
                    lw + 4,
                    lh + 4,
                    (12.0 * scale) as i32,
                    font_weight("semibold"),
                    palette.ink,
                    false,
                );

                // Stop button circle with square glyph.
                let stop_r = 9.0 * scale;
                let stop_cx = px + pw - 13.0 * scale;
                let stop_cy = py + ph * 0.5;
                canvas.fill_circle(stop_cx, stop_cy, stop_r, palette.ink.with_alpha(28));
                let sq = 6.4 * scale;
                canvas.fill_round_rect(stop_cx - sq * 0.5, stop_cy - sq * 0.5, sq, sq, 1.5 * scale, palette.ink);

                hits.pill = Some(RECT {
                    left: ox + px as i32,
                    top: oy + py as i32,
                    right: ox + (px + pw) as i32,
                    bottom: oy + (py + ph) as i32,
                });
                hits.stop_btn = Some(RECT {
                    left: ox + (stop_cx - stop_r - 2.0) as i32,
                    top: oy + (stop_cy - stop_r - 2.0) as i32,
                    right: ox + (stop_cx + stop_r + 2.0) as i32,
                    bottom: oy + (stop_cy + stop_r + 2.0) as i32,
                });
            }
        }

        let over_pill = hits.pill.is_some_and(|r| pt_in_rect(pointer, r));

        let pending = OVERLAY_CTX.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut()
                && let Some(inner) = guard.as_mut()
            {
                inner.hits = hits;
                let toggle_interactive = if inner.interactive != over_pill {
                    inner.interactive = over_pill;
                    Some(over_pill)
                } else {
                    None
                };
                let show = !inner.visible;
                if show {
                    inner.visible = true;
                }
                Some((inner.hwnd, toggle_interactive, show))
            } else {
                None
            }
        });
        if let Some((hwnd, toggle_interactive, show)) = pending {
            if let Some(interactive) = toggle_interactive {
                let base = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                let ex = if interactive { base } else { base | WS_EX_TRANSPARENT };
                unsafe {
                    let _ = SetWindowLongPtrW(
                        hwnd,
                        windows::Win32::UI::WindowsAndMessaging::GWL_EXSTYLE,
                        ex.0 as isize,
                    );
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE
                            | SWP_NOSIZE
                            | SWP_NOZORDER
                            | SWP_NOACTIVATE
                            | windows::Win32::UI::WindowsAndMessaging::SWP_FRAMECHANGED,
                    );
                }
            }
            present_layered(hwnd, ox, oy, &canvas);
            if show {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }
    }

    fn render_ink_window(&self, time: f64) {
        if self.model.ink.is_empty() {
            let hide_hwnd = OVERLAY_CTX.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut()
                    && let Some(inner) = guard.as_mut()
                    && inner.ink_visible
                {
                    inner.ink_visible = false;
                    return Some(inner.ink_hwnd);
                }
                None
            });
            if let Some(hwnd) = hide_hwnd {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            return;
        }
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let sw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1) as u32;
        let sh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1) as u32;
        let s = OVERLAY_CTX.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|g| g.as_ref().map(|i| i.scale.max(1.0)))
                .unwrap_or(1.0)
        });
        let mut canvas = Canvas::new(sw, sh);
        for m in &self.model.ink {
            let op = m.opacity(time);
            if op <= 0.01 {
                continue;
            }
            let mx = m.x - vx as f64;
            let my = m.y - vy as f64;
            let mx2 = m.x2 - vx as f64;
            let my2 = m.y2 - vy as f64;
            let col = m.color.scale_alpha(op);
            match m.shape.as_str() {
                "circle" => {
                    canvas.stroke_circle(mx + m.w * 0.5, my + m.h * 0.5, m.w.max(m.h) * 0.5, 3.0 * s, col);
                }
                "highlight" => {
                    canvas.fill_round_rect(
                        mx - 3.0 * s,
                        my - 3.0 * s,
                        m.w + 6.0 * s,
                        m.h + 6.0 * s,
                        6.0 * s,
                        col.scale_alpha(0.16),
                    );
                    canvas.stroke_round_rect(
                        mx - 3.0 * s,
                        my - 3.0 * s,
                        m.w + 6.0 * s,
                        m.h + 6.0 * s,
                        6.0 * s,
                        2.5 * s,
                        col,
                    );
                }
                "arrow" => {
                    canvas.draw_arrow(mx, my, mx2, my2, col);
                }
                "label" => {
                    if !m.text.is_empty() {
                        let fpx = (13.0 * s).round() as i32;
                        let (tw, th) = measure_text(&m.text, (280.0 * s) as i32, fpx, font_weight("semibold"), true);
                        let bw = tw as f64 + 20.0 * s;
                        let bh = th as f64 + 10.0 * s;
                        let bx = (mx + m.w * 0.5 - bw * 0.5).clamp(8.0 * s, (sw as f64 - bw - 8.0 * s).max(8.0 * s));
                        let by = if my + m.h + 10.0 * s + bh < sh as f64 {
                            my + m.h + 10.0 * s
                        } else {
                            (my - 10.0 * s - bh).max(8.0 * s)
                        };
                        canvas.fill_round_rect(bx, by, bw, bh, bh * 0.5, col);
                        draw_text_alpha(
                            &mut canvas,
                            &m.text,
                            (bx + 10.0 * s) as i32,
                            (by + 5.0 * s) as i32,
                            tw + 4,
                            th + 4,
                            fpx,
                            font_weight("semibold"),
                            Color::rgba(255, 255, 255, (op * 255.0) as u8),
                            true,
                        );
                    }
                }
                _ => {
                    canvas.fill_dashed_round_rect(mx, my, m.w, m.h, 2.2 * s, col);
                }
            }
        }
        let ink_target = OVERLAY_CTX.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut()
                && let Some(inner) = guard.as_mut()
            {
                let show = !inner.ink_visible;
                inner.ink_visible = true;
                Some((inner.ink_hwnd, show))
            } else {
                None
            }
        });
        if let Some((ink_hwnd, show)) = ink_target {
            present_layered(ink_hwnd, vx, vy, &canvas);
            if show {
                unsafe {
                    let _ = ShowWindow(ink_hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }
    }
}

impl Drop for CompanionOverlay {
    fn drop(&mut self) {
        let taken = OVERLAY_CTX.with(|cell| cell.try_borrow_mut().ok().and_then(|mut g| g.take()));
        if let Some(inner) = taken {
            unsafe {
                let _ = DestroyWindow(inner.hwnd);
                let _ = DestroyWindow(inner.ink_hwnd);
            }
        }
    }
}

fn present_layered(hwnd: HWND, x: i32, y: i32, canvas: &Canvas) {
    let w = canvas.width as i32;
    let h = canvas.height as i32;
    if w <= 0 || h <= 0 {
        return;
    }
    unsafe {
        let mem_dc = CreateCompatibleDC(None);
        if mem_dc.is_invalid() {
            return;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down premultiplied BGRA
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        if let Ok(hbmp) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            && !bits.is_null()
        {
            copy_nonoverlapping(canvas.data.as_ptr(), bits.cast::<u8>(), canvas.data.len());
            let old = SelectObject(mem_dc, HGDIOBJ(hbmp.0));
            let dst = POINT { x, y };
            let src = POINT { x: 0, y: 0 };
            let size = SIZE { cx: w, cy: h };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&dst),
                Some(&size),
                Some(mem_dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(mem_dc, old);
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
        }
        let _ = DeleteDC(mem_dc);
    }
}

fn current_pointer() -> Point2 {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Point2::new(pt.x as f64, pt.y as f64)
    } else {
        Point2::new(200.0, 200.0)
    }
}

fn pt_in_rect(pt: Point2, r: RECT) -> bool {
    let x = pt.x as i32;
    let y = pt.y as i32;
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

unsafe extern "system" fn overlay_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_LBUTTONDOWN {
        if unsafe { GetMessageExtraInfo().0 } == EXTRA_INFO as isize {
            return LRESULT(0);
        }
        let tag = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
        if tag == 1 {
            let pt = current_pointer();
            OVERLAY_CTX.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut()
                    && let Some(inner) = guard.as_mut()
                {
                    if inner.hits.stop_btn.is_some_and(|r| pt_in_rect(pt, r)) {
                        inner.actions.push(OverlayAction::StopTask);
                    } else if let Some(cid) = inner.hits.confirm_id.clone() {
                        if inner.hits.cancel_btn.is_some_and(|r| pt_in_rect(pt, r)) {
                            inner.actions.push(OverlayAction::Confirm {
                                confirm_id: cid,
                                approved: false,
                            });
                        } else if inner.hits.now_btn.is_some_and(|r| pt_in_rect(pt, r)) {
                            inner.actions.push(OverlayAction::Confirm {
                                confirm_id: cid,
                                approved: true,
                            });
                        }
                    }
                }
            });
            return LRESULT(0);
        }
    }
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_SETCURSOR {
        let pt = current_pointer();
        let clickable = OVERLAY_CTX.with(|cell| {
            cell.try_borrow().ok().is_some_and(|guard| {
                guard.as_ref().is_some_and(|inner| {
                    inner.hits.stop_btn.is_some_and(|r| pt_in_rect(pt, r))
                        || inner.hits.cancel_btn.is_some_and(|r| pt_in_rect(pt, r))
                        || inner.hits.now_btn.is_some_and(|r| pt_in_rect(pt, r))
                })
            })
        });
        if clickable {
            unsafe {
                if let Ok(hand) = LoadCursorW(None, IDC_HAND) {
                    windows::Win32::UI::WindowsAndMessaging::SetCursor(Some(hand));
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
