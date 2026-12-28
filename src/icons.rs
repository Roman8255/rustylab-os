//! Small line icons and device glyphs drawn with the painter (no image files needed).
use egui::{epaint::PathShape, pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Home, Topology, Laptop, Cpu, Clock, Globe, Shield, Gauge, Box, Disk, Gear, Search,
    Pause, Play, Theme, Grid, Wifi, Menu, Refresh, Check, Plus, Folder, File, Bolt, Cloud, Traffic, Copy, Close,
}

fn line(p: &Painter, a: Pos2, b: Pos2, s: Stroke) {
    p.line_segment([a, b], s);
}

fn poly(p: &Painter, pts: Vec<Pos2>, s: Stroke) {
    p.add(Shape::line(pts, s));
}

fn arc(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    (0..=24).map(|i| {
        let a = a0 + (a1 - a0) * i as f32 / 24.0;
        pos2(c.x + r * a.cos(), c.y + r * a.sin())
    }).collect()
}

pub fn draw(p: &Painter, icon: Icon, rect: Rect, color: Color32) {
    let c = rect.center();
    let u = rect.width().min(rect.height()) / 20.0; // design grid is 20x20
    let s = Stroke::new(1.5 * u.max(0.8), color);
    let q = |x: f32, y: f32| pos2(c.x + x * u, c.y + y * u);
    match icon {
        Icon::Home => {
            poly(p, vec![q(-8.0, 0.0), q(0.0, -7.5), q(8.0, 0.0)], s);
            poly(p, vec![q(-6.0, -1.5), q(-6.0, 7.0), q(-2.0, 7.0), q(-2.0, 2.0), q(2.0, 2.0), q(2.0, 7.0), q(6.0, 7.0), q(6.0, -1.5)], s);
        }
        Icon::Topology => {
            p.circle_stroke(q(0.0, -5.5), 2.4 * u, s);
            p.circle_stroke(q(-6.0, 5.0), 2.4 * u, s);
            p.circle_stroke(q(6.0, 5.0), 2.4 * u, s);
            line(p, q(-1.0, -3.4), q(-5.0, 3.0), s);
            line(p, q(1.0, -3.4), q(5.0, 3.0), s);
        }
        Icon::Laptop => {
            p.rect_stroke(Rect::from_center_size(q(0.0, -1.0), vec2(14.0 * u, 9.0 * u)), 1.5 * u, s, egui::StrokeKind::Middle);
            line(p, q(-9.0, 6.0), q(9.0, 6.0), s);
        }
        Icon::Cpu => {
            p.rect_stroke(Rect::from_center_size(c, vec2(11.0 * u, 11.0 * u)), 2.0 * u, s, egui::StrokeKind::Middle);
            p.rect_stroke(Rect::from_center_size(c, vec2(5.0 * u, 5.0 * u)), 1.0 * u, s, egui::StrokeKind::Middle);
            for k in [-3.0, 3.0] {
                line(p, q(k, -8.5), q(k, -5.5), s);
                line(p, q(k, 5.5), q(k, 8.5), s);
                line(p, q(-8.5, k), q(-5.5, k), s);
                line(p, q(5.5, k), q(8.5, k), s);
            }
        }
        Icon::Clock => {
            p.circle_stroke(c, 7.5 * u, s);
            poly(p, vec![q(0.0, -4.0), q(0.0, 0.0), q(3.5, 2.0)], s);
        }
        Icon::Globe => {
            p.circle_stroke(c, 7.5 * u, s);
            line(p, q(-7.5, 0.0), q(7.5, 0.0), s);
            poly(p, (0..=20).map(|i| { let a = std::f32::consts::TAU * i as f32 / 20.0; q(3.6 * a.cos(), 7.5 * a.sin()) }).collect(), s);
        }
        Icon::Shield => {
            poly(p, vec![q(0.0, -8.0), q(7.0, -5.5), q(7.0, 1.0), q(0.0, 8.0), q(-7.0, 1.0), q(-7.0, -5.5), q(0.0, -8.0)], s);
            poly(p, vec![q(-3.0, 0.0), q(-0.8, 2.4), q(3.2, -2.4)], s);
        }
        Icon::Gauge => {
            poly(p, arc(q(0.0, 2.0), 8.0 * u, std::f32::consts::PI * 0.85, std::f32::consts::PI * 2.15).iter().map(|pt| *pt).collect(), s);
            line(p, q(0.0, 2.0), q(4.0, -3.5), s);
        }
        Icon::Box => {
            poly(p, vec![q(0.0, -8.0), q(7.5, -4.0), q(7.5, 4.0), q(0.0, 8.0), q(-7.5, 4.0), q(-7.5, -4.0), q(0.0, -8.0)], s);
            poly(p, vec![q(-7.5, -4.0), q(0.0, 0.0), q(7.5, -4.0)], s);
            line(p, q(0.0, 0.0), q(0.0, 8.0), s);
        }
        Icon::Disk => {
            p.rect_stroke(Rect::from_center_size(c, vec2(17.0 * u, 8.0 * u)), 2.5 * u, s, egui::StrokeKind::Middle);
            p.circle_filled(q(5.5, 0.0), 1.0 * u, color);
            line(p, q(-6.5, 0.0), q(-1.5, 0.0), s);
        }
        Icon::Gear => {
            p.circle_stroke(c, 2.6 * u, s);
            p.circle_stroke(c, 6.0 * u, s);
            for i in 0..8 {
                let a = std::f32::consts::TAU * i as f32 / 8.0;
                line(p, q(6.0 * a.cos(), 6.0 * a.sin()), q(8.2 * a.cos(), 8.2 * a.sin()), Stroke::new(2.4 * u.max(0.8), color));
            }
        }
        Icon::Copy => {
            p.rect_stroke(Rect::from_min_max(q(-3.0, -3.0), q(7.0, 8.0)), 2.0 * u, s, egui::StrokeKind::Middle);
            poly(p, vec![q(-6.0, 4.0), q(-6.0, -8.0), q(4.0, -8.0)], s);
        }
        Icon::Close => {
            line(p, q(-6.0, -6.0), q(6.0, 6.0), s);
            line(p, q(6.0, -6.0), q(-6.0, 6.0), s);
        }
        Icon::Search => {
            p.circle_stroke(q(-1.5, -1.5), 5.5 * u, s);
            line(p, q(2.6, 2.6), q(8.0, 8.0), s);
        }
        Icon::Pause => {
            p.rect_filled(Rect::from_center_size(q(-3.0, 0.0), vec2(3.0 * u, 11.0 * u)), 1.0, color);
            p.rect_filled(Rect::from_center_size(q(3.0, 0.0), vec2(3.0 * u, 11.0 * u)), 1.0, color);
        }
        Icon::Play => {
            p.add(Shape::convex_polygon(vec![q(-3.5, -6.0), q(6.0, 0.0), q(-3.5, 6.0)], color, Stroke::NONE));
        }
        Icon::Theme => {
            p.circle_stroke(c, 7.5 * u, s);
            let pts: Vec<Pos2> = arc(c, 7.5 * u, -std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
            p.add(Shape::Path(PathShape::convex_polygon(pts, color, Stroke::NONE)));
        }
        Icon::Grid => {
            for (x, y) in [(-4.5, -4.5), (4.5, -4.5), (-4.5, 4.5), (4.5, 4.5)] {
                p.rect_stroke(Rect::from_center_size(q(x, y), vec2(6.0 * u, 6.0 * u)), 1.5 * u, s, egui::StrokeKind::Middle);
            }
        }
        Icon::Menu => {
            for y in [-5.5f32, 0.0, 5.5] { line(p, q(-7.0, y), q(7.0, y), s); }
        }
        Icon::Wifi => {
            for (i, r) in [3.0f32, 6.0, 9.0].iter().enumerate() {
                let _ = i;
                poly(p, arc(q(0.0, 5.0), r * u, std::f32::consts::PI * 1.22, std::f32::consts::PI * 1.78), s);
            }
            p.circle_filled(q(0.0, 5.0), 1.2 * u, color);
        }
        Icon::Refresh => {
            poly(p, arc(c, 7.0 * u, -0.3, std::f32::consts::PI * 1.6), s);
            poly(p, vec![q(5.0, -8.0), q(7.5, -4.5), q(3.0, -3.5)], s);
        }
        Icon::Check => {
            poly(p, vec![q(-6.0, 0.5), q(-2.0, 5.0), q(6.5, -5.0)], Stroke::new(2.0 * u.max(0.8), color));
        }
        Icon::Plus => {
            line(p, q(-6.0, 0.0), q(6.0, 0.0), s);
            line(p, q(0.0, -6.0), q(0.0, 6.0), s);
        }
        Icon::Folder => {
            poly(p, vec![q(-8.0, -5.0), q(-3.0, -5.0), q(-1.0, -3.0), q(8.0, -3.0), q(8.0, 6.0), q(-8.0, 6.0), q(-8.0, -5.0)], s);
        }
        Icon::File => {
            poly(p, vec![q(-5.0, -8.0), q(2.0, -8.0), q(6.0, -4.0), q(6.0, 8.0), q(-5.0, 8.0), q(-5.0, -8.0)], s);
            poly(p, vec![q(2.0, -8.0), q(2.0, -4.0), q(6.0, -4.0)], s);
        }
        Icon::Bolt => {
            poly(p, vec![q(2.0, -8.0), q(-5.0, 1.0), q(0.0, 1.0), q(-2.0, 8.0), q(5.0, -1.5), q(0.0, -1.5), q(2.0, -8.0)], s);
        }
        Icon::Traffic => {
            // a signal trace: what the wire is doing
            poly(p, vec![q(-8.5, 1.0), q(-5.0, 1.0), q(-2.5, -6.5), q(1.5, 7.0), q(4.0, -2.0), q(5.5, 1.0), q(8.5, 1.0)], s);
        }
        Icon::Cloud => {
            poly(p, arc(q(-3.0, 2.0), 4.0 * u, std::f32::consts::PI * 0.5, std::f32::consts::PI * 1.5), s);
            poly(p, arc(q(1.0, -1.0), 5.0 * u, std::f32::consts::PI * 1.05, std::f32::consts::PI * 2.0), s);
            poly(p, arc(q(4.0, 3.0), 3.4 * u, -std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2), s);
            line(p, q(-3.0, 6.0), q(4.0, 6.0), s);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { Ap, Desktop, Laptop, Phone, Tablet, Tv, Console, Nas, Camera, Appliance, Light, Watch, Speaker }

/// A rounded tile with a simple device silhouette, used instead of product photos.
pub fn device_glyph(p: &Painter, rect: Rect, kind: Kind, dark: bool) {
    let tile = if dark { Color32::from_rgb(0x2a, 0x2d, 0x35) } else { Color32::from_rgb(0xee, 0xf1, 0xf6) };
    p.rect_filled(rect, rect.width() * 0.26, tile);
    let c = rect.center();
    let u = rect.width() / 44.0;
    let body = if dark { Color32::from_rgb(0xb8, 0xbf, 0xcc) } else { Color32::from_rgb(0x2b, 0x30, 0x3b) };
    let screen = Color32::from_rgb(0x4d, 0x7c, 0xff);
    let r = |w: f32, h: f32, dx: f32, dy: f32| Rect::from_center_size(pos2(c.x + dx * u, c.y + dy * u), vec2(w * u, h * u));
    match kind {
        Kind::Ap => {
            p.rect_filled(r(24.0, 6.0, 0.0, 1.0), 3.0 * u, body);
            p.circle_filled(pos2(c.x + 8.0 * u, c.y + 1.0 * u), 1.2 * u, screen);
        }
        Kind::Desktop => {
            p.rect_filled(r(26.0, 15.0, 0.0, -3.0), 2.5 * u, body);
            p.rect_filled(r(22.0, 11.0, 0.0, -3.0), 1.5 * u, screen);
            p.rect_filled(r(8.0, 4.0, 0.0, 8.0), 1.0, body);
        }
        Kind::Laptop => {
            p.rect_filled(r(24.0, 15.0, 0.0, -3.0), 2.0 * u, body);
            p.rect_filled(r(20.0, 11.0, 0.0, -3.0), 1.0 * u, screen);
            p.rect_filled(r(30.0, 2.5, 0.0, 6.5), 1.2 * u, body);
        }
        Kind::Phone | Kind::Watch => {
            let (w, h) = if kind == Kind::Phone { (12.0, 24.0) } else { (14.0, 16.0) };
            p.rect_filled(r(w, h, 0.0, 0.0), 3.0 * u, body);
            p.rect_filled(r(w - 3.0, h - 4.0, 0.0, 0.0), 2.0 * u, screen);
        }
        Kind::Tablet => {
            p.rect_filled(r(22.0, 28.0, 0.0, 0.0), 3.0 * u, body);
            p.rect_filled(r(18.0, 24.0, 0.0, 0.0), 1.5 * u, screen);
        }
        Kind::Tv => {
            p.rect_filled(r(30.0, 18.0, 0.0, -2.0), 2.0 * u, body);
            p.rect_filled(r(26.0, 14.0, 0.0, -2.0), 1.0 * u, screen);
            p.rect_filled(r(10.0, 2.0, 0.0, 9.0), 1.0, body);
        }
        Kind::Console => {
            p.rect_filled(r(11.0, 28.0, 0.0, 0.0), 4.0 * u, Color32::from_rgb(0xf3, 0xf4, 0xf6));
            p.rect_stroke(r(11.0, 28.0, 0.0, 0.0), 4.0 * u, Stroke::new(1.5 * u, body), egui::StrokeKind::Middle);
            p.rect_filled(r(3.0, 22.0, 0.0, 0.0), 1.5 * u, screen);
        }
        Kind::Nas => {
            p.rect_filled(r(18.0, 26.0, 0.0, 0.0), 3.0 * u, body);
            for i in 0..3 {
                p.rect_filled(r(12.0, 3.0, 0.0, -7.0 + 6.5 * i as f32), 1.0, screen);
            }
        }
        Kind::Camera => {
            p.circle_filled(pos2(c.x, c.y), 11.0 * u, body);
            p.circle_filled(pos2(c.x, c.y), 5.0 * u, screen);
        }
        Kind::Appliance => {
            p.rect_filled(r(20.0, 26.0, 0.0, 0.0), 3.0 * u, body);
            p.circle_filled(pos2(c.x, c.y + 3.0 * u), 6.0 * u, screen);
        }
        Kind::Light => {
            p.circle_filled(pos2(c.x, c.y), 9.0 * u, Color32::from_rgb(0xf5, 0xc5, 0x42));
            p.rect_filled(r(10.0, 4.0, 0.0, 10.0), 1.0, body);
        }
        Kind::Speaker => {
            p.rect_filled(r(18.0, 20.0, 0.0, 1.0), 8.0 * u, body);
            p.circle_filled(pos2(c.x, c.y - 4.0 * u), 3.0 * u, screen);
        }
    }
}

/// The RustyLab mark: a white lab flask on an orange tile (the same drawing as `logo.svg`).
pub fn logo(p: &Painter, rect: Rect) {
    let u = rect.width() / 64.0; // design grid is 64x64
    let q = |x: f32, y: f32| pos2(rect.left() + x * u, rect.top() + y * u);
    let white = Color32::WHITE;
    p.rect_filled(rect, 15.0 * u, Color32::from_rgb(0xff, 0x7a, 0x1a));
    let liquid = vec![q(19.8, 39.0), q(44.2, 39.0), q(49.0, 47.0), q(45.0, 53.0), q(19.0, 53.0), q(15.0, 47.0)];
    p.add(Shape::convex_polygon(liquid, white, Stroke::NONE));
    let s = Stroke::new(3.5 * u, white);
    let flask = [(27.0, 14.0), (27.0, 27.0), (15.0, 47.0), (19.0, 53.0), (45.0, 53.0), (49.0, 47.0), (37.0, 27.0), (37.0, 14.0)];
    poly(p, flask.iter().map(|&(x, y)| q(x, y)).collect(), s);
    line(p, q(23.0, 14.0), q(41.0, 14.0), s);
    p.circle_filled(q(29.0, 33.0), 2.4 * u, white);
    p.circle_filled(q(34.0, 23.0), 1.8 * u, white);
}
