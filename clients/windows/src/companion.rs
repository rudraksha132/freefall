//! OS-neutral port of the macOS Freefall design tokens (`Theme.swift`),
//! quadratic Bezier companion flight (`Flight.swift`), and `BuddyModel` state
//! machine so the Windows floating Drop companion, pill, speech bubble, and
//! popover match macOS visually and behaviorally.

use std::f64::consts::PI;

use freefall_client_core::protocol::Mode;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
    pub const fn hex(v: u32, a: u8) -> Self {
        Self {
            r: ((v >> 16) & 0xFF) as u8,
            g: ((v >> 8) & 0xFF) as u8,
            b: (v & 0xFF) as u8,
            a,
        }
    }
    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }
    pub fn scale_alpha(self, f: f64) -> Self {
        let a = (self.a as f64 * f.clamp(0.0, 1.0)).round() as u8;
        Self { a, ..self }
    }
    pub const fn to_colorref(self) -> u32 {
        (self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16)
    }
}

/// Exact palette from `app/Sources/FreefallClient/UI/Theme.swift`.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub canopy: Color,
    pub canopy_hi: Color,
    pub canopy_deep: Color,
    pub canopy_soft: Color,
    pub sky: Color,
    pub hold: Color,
    pub hold_deep: Color,
    pub cutaway: Color,
    pub landed: Color,
    pub ink: Color,
    pub ink2: Color,
    pub ink3: Color,
    pub hairline: Color,
    pub hairline_strong: Color,
    pub surface: Color,
    pub surface_sunken: Color,
    pub pill_bg: Color,
}

impl Palette {
    pub const fn dark() -> Self {
        Self {
            canopy: Color::hex(0xFF6A35, 255),
            canopy_hi: Color::hex(0xFF9A6A, 255),
            canopy_deep: Color::hex(0xE8532B, 255),
            canopy_soft: Color::hex(0xFF6A35, 48),
            sky: Color::hex(0x7EAFFF, 255),
            hold: Color::hex(0xFFBB2E, 255),
            hold_deep: Color::hex(0xE8A010, 255),
            cutaway: Color::hex(0xFF5577, 255),
            landed: Color::hex(0x38C98B, 255),
            ink: Color::hex(0xFFFFFF, 255),
            ink2: Color::hex(0xC5CAD6, 255),
            ink3: Color::hex(0x8E95A5, 255),
            hairline: Color::hex(0xFFFFFF, 34),
            hairline_strong: Color::hex(0xFFFFFF, 64),
            surface: Color::hex(0x16181F, 255),
            surface_sunken: Color::hex(0x0F1117, 255),
            pill_bg: Color::hex(0x181A22, 242),
        }
    }

    pub const fn light() -> Self {
        Self {
            canopy: Color::hex(0xFF6A35, 255),
            canopy_hi: Color::hex(0xFF9A6A, 255),
            canopy_deep: Color::hex(0xE8532B, 255),
            canopy_soft: Color::hex(0xFF6A35, 36),
            sky: Color::hex(0x4D8DFF, 255),
            hold: Color::hex(0xF2A600, 255),
            hold_deep: Color::hex(0xD48A00, 255),
            cutaway: Color::hex(0xE3365A, 255),
            landed: Color::hex(0x199C66, 255),
            ink: Color::hex(0x111318, 255),
            ink2: Color::hex(0x434956, 255),
            ink3: Color::hex(0x687080, 255),
            hairline: Color::hex(0x111318, 32),
            hairline_strong: Color::hex(0x111318, 58),
            surface: Color::hex(0xFFFFFF, 255),
            surface_sunken: Color::hex(0xF1F3F6, 255),
            pill_bg: Color::hex(0xFFFFFF, 246),
        }
    }

    pub fn for_theme(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }

    pub fn buddy_gradient(&self, state: BuddyState) -> (Color, Color) {
        match state {
            BuddyState::Waiting | BuddyState::Paused => (self.hold, self.hold_deep),
            BuddyState::Error => (self.cutaway, Color::hex(0xC92649, 255)),
            _ => (self.canopy_hi, self.canopy_deep),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuddyState {
    Idle,
    Listening,
    Thinking,
    Working,
    Waiting,
    Paused,
    Error,
    Done,
}

impl BuddyState {
    pub fn from_label(label: &str) -> Self {
        match label {
            "Listening" => Self::Listening,
            "Thinking" => Self::Thinking,
            "Working" => Self::Working,
            "Paused" => Self::Paused,
            "Waiting for you" => Self::Waiting,
            "Done" => Self::Done,
            "Error" => Self::Error,
            _ => Self::Idle,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Idle => "",
            Self::Listening => "Listening",
            Self::Thinking => "Thinking",
            Self::Working => "Working",
            Self::Waiting => "Waiting for you",
            Self::Paused => "Paused",
            Self::Error => "Error",
            Self::Done => "Done",
        }
    }

    pub fn dot_color(self, p: &Palette) -> Color {
        match self {
            Self::Waiting | Self::Paused => p.hold,
            Self::Error => p.cutaway,
            Self::Done => p.landed,
            _ => p.canopy,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point2 {
    pub x: f64,
    pub y: f64,
}

impl Point2 {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

pub const BUDDY_SIZE: f64 = 28.0;
pub const TIP_TO_CENTER_X: f64 = 13.0;
pub const TIP_TO_CENTER_Y: f64 = 13.0;
pub const REST_OFFSET_X: f64 = 24.0;
pub const REST_OFFSET_Y: f64 = 20.0;
pub const BREATH_PERIOD: f64 = 3.6;
pub const TRAIL_SAMPLES: usize = 12;
pub const TRAIL_STEP: f64 = 0.022;
pub const MAX_TILT_DEG: f64 = 40.0;
pub const PILL_GAP: f64 = 22.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Flight {
    pub start: Point2,
    pub control: Point2,
    pub end: Point2,
    pub duration: f64,
    pub start_time: f64,
}

impl Flight {
    pub fn plan(s: Point2, t: Point2, time: f64) -> Self {
        let dx = t.x - s.x;
        let dy = t.y - s.y;
        let d = dx.hypot(dy).max(0.001);
        let mid = Point2::new((s.x + t.x) / 2.0, (s.y + t.y) / 2.0);
        let mut nx = -dy / d;
        let mut ny = dx / d;
        if ny > 0.0 || (ny == 0.0 && nx > 0.0) {
            nx = -nx;
            ny = -ny;
        }
        let lift = (d * 0.22).min(110.0);
        let control = Point2::new(mid.x + nx * lift, mid.y + ny * lift);
        let duration = (d / 900.0).clamp(0.55, 1.2);
        Self {
            start: s,
            control,
            end: t,
            duration,
            start_time: time,
        }
    }

    pub fn ease_in_out_cubic(u: f64) -> f64 {
        if u < 0.5 {
            4.0 * u * u * u
        } else {
            1.0 - (-2.0 * u + 2.0).powi(3) / 2.0
        }
    }

    pub fn progress(&self, time: f64) -> f64 {
        ((time - self.start_time) / self.duration).clamp(0.0, 1.0)
    }

    pub fn finished(&self, time: f64) -> bool {
        time >= self.start_time + self.duration
    }

    pub fn point(&self, e: f64) -> Point2 {
        let a = (1.0 - e) * (1.0 - e);
        let b = 2.0 * (1.0 - e) * e;
        let c = e * e;
        Point2::new(
            a * self.start.x + b * self.control.x + c * self.end.x,
            a * self.start.y + b * self.control.y + c * self.end.y,
        )
    }

    pub fn tangent(&self, e: f64) -> Point2 {
        Point2::new(
            2.0 * (1.0 - e) * (self.control.x - self.start.x) + 2.0 * e * (self.end.x - self.control.x),
            2.0 * (1.0 - e) * (self.control.y - self.start.y) + 2.0 * e * (self.end.y - self.control.y),
        )
    }

    /// `(point, tilt_deg, scale)` at `time`.
    pub fn pose(&self, time: f64) -> (Point2, f64, f64) {
        let u = self.progress(time);
        let e = Self::ease_in_out_cubic(u);
        let tan = self.tangent(e);
        let mut angle = tan.y.atan2(tan.x) * 180.0 / PI + 135.0;
        while angle > 180.0 {
            angle -= 360.0;
        }
        while angle < -180.0 {
            angle += 360.0;
        }
        let w = (PI * u).sin();
        let tilt = (angle * w).clamp(-MAX_TILT_DEG, MAX_TILT_DEG);
        (self.point(e), tilt, 1.0 + 0.12 * w)
    }

    /// `(point, diameter, opacity)` trail dots, newest first.
    pub fn trail(&self, time: f64) -> Vec<(Point2, f64, f64)> {
        if self.finished(time) {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(TRAIL_SAMPLES);
        for i in 1..=TRAIL_SAMPLES {
            let t = time - i as f64 * TRAIL_STEP;
            if t <= self.start_time {
                break;
            }
            let k = (i - 1) as f64 / (TRAIL_SAMPLES - 1) as f64;
            out.push((
                self.point(Self::ease_in_out_cubic(self.progress(t))),
                7.0 - 6.0 * k,
                0.45 * (1.0 - k),
            ));
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct TrailDot {
    pub point: Point2,
    pub size: f64,
    pub alpha: f64,
}

#[derive(Debug, Clone)]
pub struct Ripple {
    pub point: Point2,
    pub time: f64,
}

#[derive(Debug, Clone)]
pub struct SpeechBubble {
    pub text: String,
    pub started: f64,
    pub expires: f64,
}

#[derive(Debug, Clone)]
pub struct ConfirmOverlay {
    pub confirm_id: String,
    pub summary: String,
    pub started: f64,
    pub total: f64,
}

impl ConfirmOverlay {
    pub fn remaining(&self, time: f64) -> f64 {
        (self.total - (time - self.started)).max(0.0)
    }
}

#[derive(Debug, Clone)]
pub struct InkMark {
    pub shape: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub x2: f64,
    pub y2: f64,
    pub text: String,
    pub color: Color,
    pub started: f64,
    pub ttl: f64,
}

impl InkMark {
    pub fn opacity(&self, time: f64) -> f64 {
        let age = time - self.started;
        if age < 0.0 || age >= self.ttl {
            return 0.0;
        }
        let fade_in = (age / 0.16).min(1.0);
        let fade_out = ((self.ttl - age) / 0.5).min(1.0);
        fade_in.min(fade_out)
    }
}

#[derive(Debug, Clone)]
pub struct Pose {
    pub tip: Point2,
    pub tilt: f64,
    pub scale: f64,
    pub breath: f64,
    pub time: f64,
    pub trail: Vec<TrailDot>,
}

/// Companion overlay simulation model (mirrors `BuddyModel.swift`).
pub struct BuddyModel {
    pub state: BuddyState,
    pub label_text: String,
    pub visible: bool,
    pub pose: Pose,
    pub flight: Option<Flight>,
    pub ripple: Option<Ripple>,
    pub bubble: Option<SpeechBubble>,
    pub confirm: Option<ConfirmOverlay>,
    pub burst_start: Option<f64>,
    pub ink: Vec<InkMark>,
    hide_at: Option<f64>,
}

impl BuddyModel {
    pub fn new(initial: Point2) -> Self {
        Self {
            state: BuddyState::Idle,
            label_text: String::new(),
            visible: false,
            pose: Pose {
                tip: initial,
                tilt: 0.0,
                scale: 1.0,
                breath: 0.0,
                time: 0.0,
                trail: Vec::new(),
            },
            flight: None,
            ripple: None,
            bubble: None,
            confirm: None,
            burst_start: None,
            ink: Vec::new(),
            hide_at: None,
        }
    }

    pub fn set_state(&mut self, state: BuddyState, text: impl Into<String>, time: f64) {
        self.state = state;
        self.label_text = text.into();
        if state == BuddyState::Idle {
            self.hide_at = Some(time + 0.6);
        } else {
            self.visible = true;
            if state == BuddyState::Done {
                self.burst_start = Some(time);
                self.hide_at = Some(time + 2.6);
            } else if state == BuddyState::Error {
                self.hide_at = Some(time + 4.0);
            } else {
                self.hide_at = None;
            }
        }
    }

    pub fn fly_to(&mut self, target: Point2, time: f64, ripple: bool) {
        self.visible = true;
        self.hide_at = None;
        let from = self.pose.tip;
        if (target.x - from.x).hypot(target.y - from.y) > 8.0 {
            self.flight = Some(Flight::plan(from, target, time));
        } else {
            self.pose.tip = target;
            self.flight = None;
        }
        if ripple {
            self.ripple = Some(Ripple { point: target, time });
        }
    }

    pub fn show_bubble(&mut self, text: String, time: f64) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        self.visible = true;
        let show_for = (trimmed.chars().count() as f64 * 0.055).clamp(4.0, 9.0);
        self.bubble = Some(SpeechBubble {
            text: trimmed.to_string(),
            started: time,
            expires: time + show_for,
        });
    }

    pub fn advance(&mut self, pointer: Point2, time: f64) {
        self.pose.time = time;
        self.pose.breath = (2.0 * PI * time / BREATH_PERIOD).sin();

        if let Some(flight) = &self.flight {
            let (pt, tilt, scale) = flight.pose(time);
            self.pose.tip = pt;
            self.pose.tilt = tilt;
            self.pose.scale = scale;
            self.pose.trail = flight
                .trail(time)
                .into_iter()
                .map(|(point, size, alpha)| TrailDot { point, size, alpha })
                .collect();
            if flight.finished(time) {
                self.flight = None;
                self.pose.tilt = 0.0;
                self.pose.scale = 1.0;
                self.pose.trail.clear();
            }
        } else {
            self.pose.tilt *= 0.85;
            self.pose.scale = 1.0;
            self.pose.trail.clear();
            // Follow pointer lazily at rest offset when thinking/listening/idle.
            if matches!(
                self.state,
                BuddyState::Listening | BuddyState::Thinking | BuddyState::Idle
            ) {
                let goal = Point2::new(pointer.x + REST_OFFSET_X, pointer.y + REST_OFFSET_Y);
                let lerp = 0.10;
                self.pose.tip.x += (goal.x - self.pose.tip.x) * lerp;
                self.pose.tip.y += (goal.y - self.pose.tip.y) * lerp;
            }
        }

        if let Some(r) = &self.ripple
            && time - r.time > 0.65
        {
            self.ripple = None;
        }
        if let Some(b) = self.burst_start
            && time - b > 0.7
        {
            self.burst_start = None;
        }
        if let Some(b) = &self.bubble
            && time >= b.expires
        {
            self.bubble = None;
        }
        self.ink.retain(|m| time - m.started < m.ttl);
        if self.confirm.is_none()
            && self.bubble.is_none()
            && (self.hide_at.is_some_and(|t| time >= t)
                || (self.state == BuddyState::Idle
                    && self.hide_at.is_none()
                    && self.ink.is_empty()
                    && self.flight.is_none()))
        {
            self.visible = false;
            self.hide_at = None;
        }
    }

    pub fn add_ink_from_json(
        &mut self,
        data: &serde_json::Value,
        region: Option<[f64; 4]>,
        frame: Option<[u32; 2]>,
        time: f64,
    ) {
        let shape = data
            .get("shape")
            .or_else(|| data.get("kind"))
            .and_then(|v| v.as_str())
            .unwrap_or("rect")
            .to_string();
        let map_pt = |px: f64, py: f64| -> (f64, f64) {
            if let (Some(r), Some(f)) = (region, frame)
                && f[0] > 0
                && f[1] > 0
            {
                (r[0] + px * (r[2] / f[0] as f64), r[1] + py * (r[3] / f[1] as f64))
            } else {
                (px, py)
            }
        };
        let scale_len = |len: f64, axis: usize| -> f64 {
            if let (Some(r), Some(f)) = (region, frame)
                && f[axis] > 0
            {
                len * (r[axis + 2] / f[axis] as f64)
            } else {
                len
            }
        };
        let x = data.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let y = data.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let w = data.get("w").and_then(|v| v.as_f64()).unwrap_or(48.0);
        let h = data.get("h").and_then(|v| v.as_f64()).unwrap_or(48.0);
        let (gx, gy) = map_pt(x, y);
        let (gx2, gy2) = match (
            data.get("x2").and_then(|v| v.as_f64()),
            data.get("y2").and_then(|v| v.as_f64()),
        ) {
            (Some(x2), Some(y2)) => map_pt(x2, y2),
            _ => (gx + scale_len(w, 0), gy + scale_len(h, 1)),
        };
        let text = data
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let ttl = data
            .get("duration")
            .and_then(|v| v.as_f64())
            .unwrap_or(4.5)
            .clamp(0.8, 12.0);
        let color = match data.get("color").and_then(|v| v.as_str()).unwrap_or("orange") {
            "green" => Color::hex(0x1FA971, 255),
            "blue" => Color::hex(0x5E9BFF, 255),
            "red" => Color::hex(0xE3365A, 255),
            "amber" | "yellow" => Color::hex(0xF2A600, 255),
            _ => Color::hex(0xFF6233, 255),
        };
        self.ink.push(InkMark {
            shape,
            x: gx,
            y: gy,
            w: scale_len(w, 0),
            h: scale_len(h, 1),
            x2: gx2,
            y2: gy2,
            text,
            color,
            started: time,
            ttl,
        });
        self.visible = true;
        if self.ink.len() > 24 {
            self.ink.remove(0);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    Todo,
    Active,
    Waiting,
    Done,
    Failed,
}

#[derive(Debug, Clone)]
pub struct TaskStep {
    pub cmd_id: String,
    pub text: String,
    pub status: StepStatus,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ActiveTask {
    pub title: String,
    pub started: f64,
    pub steps: Vec<TaskStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryItem {
    pub title: String,
    pub summary: String,
    pub landed: bool,
    pub mode: String,
    pub duration_s: u32,
}

pub fn mode_note(mode: Mode) -> &'static str {
    match mode {
        Mode::DryRun => "Plans each step and clicks nothing.",
        Mode::Guide => "Shows where it would act without clicking or typing.",
        Mode::Background => "Acts inside the chosen target app without moving your mouse.",
        Mode::Drive => "Moves your real mouse and types. Esc twice stops everything.",
    }
}

pub fn format_elapsed(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flight_arcs_upward_and_finishes_at_target() {
        let s = Point2::new(100.0, 500.0);
        let t = Point2::new(600.0, 500.0);
        let f = Flight::plan(s, t, 1.0);
        assert!(f.control.y < 500.0, "flight should arc upward (smaller Y)");
        let (mid_pt, _, mid_scale) = f.pose(1.0 + f.duration * 0.5);
        assert!(mid_pt.y < 500.0 && mid_scale > 1.0);
        let trail = f.trail(1.0 + f.duration * 0.5);
        assert!(!trail.is_empty() && trail.len() <= TRAIL_SAMPLES);
        let (end_pt, _, _) = f.pose(1.0 + f.duration);
        assert!((end_pt.x - t.x).abs() < 1e-6 && (end_pt.y - t.y).abs() < 1e-6);
        assert!(f.finished(1.0 + f.duration));
    }

    #[test]
    fn buddy_model_transitions_and_fades_idle() {
        let mut m = BuddyModel::new(Point2::new(0.0, 0.0));
        m.set_state(BuddyState::Working, "Working", 1.0);
        assert!(m.visible);
        m.fly_to(Point2::new(300.0, 200.0), 1.0, true);
        assert!(m.flight.is_some() && m.ripple.is_some());
        m.set_state(BuddyState::Idle, "", 2.0);
        m.advance(Point2::new(100.0, 100.0), 2.2);
        assert!(m.visible);
        m.advance(Point2::new(100.0, 100.0), 3.0);
        assert!(!m.visible);
    }

    #[test]
    fn ink_mark_fades_in_and_out() {
        let mut m = BuddyModel::new(Point2::new(0.0, 0.0));
        m.add_ink_from_json(
            &serde_json::json!({ "shape": "circle", "x": 100, "y": 50, "w": 40, "h": 40, "duration": 2.0 }),
            Some([0.0, 0.0, 1000.0, 500.0]),
            Some([500, 250]),
            0.0,
        );
        assert_eq!(m.ink.len(), 1);
        assert!((m.ink[0].x - 200.0).abs() < 1e-6 && (m.ink[0].y - 100.0).abs() < 1e-6);
        assert!(m.ink[0].opacity(0.5) > 0.99);
        assert!(m.ink[0].opacity(1.9) < 0.3);
        m.advance(Point2::new(0.0, 0.0), 2.1);
        assert!(m.ink.is_empty());
    }
}
