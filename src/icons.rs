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

/// A rounded rectangle whose colour runs from the top left to the bottom right corner.
fn shaded(p: &Painter, r: Rect, radius: f32, from: Color32, to: Color32) {
    let radius = radius.min(r.width() / 2.0).min(r.height() / 2.0);
    let mix = |at: Pos2| {
        let t = (((at.x - r.left()) / r.width() + (at.y - r.top()) / r.height()) / 2.0).clamp(0.0, 1.0);
        let c = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t) as u8;
        Color32::from_rgb(c(from.r(), to.r()), c(from.g(), to.g()), c(from.b(), to.b()))
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(r.center(), mix(r.center()));
    let corners = [(r.right() - radius, r.top() + radius, -0.25), (r.right() - radius, r.bottom() - radius, 0.0), (r.left() + radius, r.bottom() - radius, 0.25), (r.left() + radius, r.top() + radius, 0.5)];
    for (x, y, turn) in corners {
        for i in 0..=4 {
            let a = std::f32::consts::TAU * (turn + 0.25 * i as f32 / 4.0);
            let at = pos2(x + radius * a.cos(), y + radius * a.sin());
            mesh.colored_vertex(at, mix(at));
        }
    }
    let n = mesh.vertices.len() as u32 - 1;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    p.add(Shape::mesh(mesh));
}

/// A rounded tile with the picture of a device.
pub fn device_glyph(p: &Painter, rect: Rect, kind: Kind, dark: bool) {
    let tile = if dark { Color32::from_rgb(0x23, 0x25, 0x2b) } else { Color32::from_rgb(0xf2, 0xf4, 0xf7) };
    p.rect_filled(rect, rect.width() * 0.2, tile);
    device_art(p, rect.shrink(rect.width() * 0.06), kind);
}

pub fn device_art(p: &Painter, rect: Rect, kind: Kind) {
    let c = rect.center();
    let u = rect.width().min(rect.height()) / 40.0; // design grid is 40x40
    let rgb = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    let r = |w: f32, h: f32, dx: f32, dy: f32| Rect::from_center_size(pos2(c.x + dx * u, c.y + dy * u), vec2(w * u, h * u));
    let at = |dx: f32, dy: f32| pos2(c.x + dx * u, c.y + dy * u);
    let metal = |a: Rect, rad: f32| shaded(p, a, rad * u, rgb(0xf4f6f9), rgb(0x9aa3b2));
    let black = |a: Rect, rad: f32| shaded(p, a, rad * u, rgb(0x3a3f4b), rgb(0x12141a));
    let screen = |a: Rect, rad: f32| shaded(p, a, rad * u, rgb(0x38bdf8), rgb(0x6d4cf0));
    let blue = rgb(0x4d8dff);
    let edge = Stroke::new(1.0 * u, rgb(0x6b7280));
    let outlined = |a: Rect, rad: f32| {
        p.rect_stroke(a, rad * u, edge, egui::StrokeKind::Outside);
    };
    match kind {
        Kind::Ap => {
            black(r(15.0, 32.0, 0.0, 0.0), 3.0);
            outlined(r(15.0, 32.0, 0.0, 0.0), 3.0);
            p.line_segment([at(-3.5, -13.0), at(-3.5, 13.0)], Stroke::new(1.0 * u, rgb(0x4b5162)));
            p.circle_filled(at(1.5, 11.0), 1.2 * u, rgb(0xcbd5e1));
        }
        Kind::Desktop => {
            metal(r(34.0, 13.0, 0.0, 1.0), 4.0);
            p.rect_filled(r(8.0, 2.0, -7.0, 3.0), u, rgb(0x4b5162));
            p.circle_filled(at(10.0, 3.0), 1.2 * u, rgb(0x34d399));
        }
        Kind::Laptop => {
            metal(r(30.0, 20.0, 0.0, -4.0), 2.5);
            black(r(27.0, 17.0, 0.0, -4.0), 1.5);
            screen(r(25.0, 15.0, 0.0, -4.0), 1.0);
            metal(r(38.0, 3.5, 0.0, 9.0), 1.7);
        }
        Kind::Phone => {
            black(r(18.0, 34.0, 0.0, 0.0), 4.5);
            outlined(r(18.0, 34.0, 0.0, 0.0), 4.5);
            screen(r(15.0, 31.0, 0.0, 0.0), 3.0);
            p.rect_filled(r(6.0, 2.2, 0.0, -12.5), 1.1 * u, rgb(0x0b0d12));
        }
        Kind::Watch => {
            black(r(9.0, 34.0, 0.0, 0.0), 3.0);
            metal(r(18.0, 21.0, 0.0, 0.0), 6.0);
            screen(r(14.0, 17.0, 0.0, 0.0), 4.0);
        }
        Kind::Tablet => {
            black(r(34.0, 27.0, 0.0, 0.0), 4.0);
            outlined(r(34.0, 27.0, 0.0, 0.0), 4.0);
            screen(r(30.0, 23.0, 0.0, 0.0), 2.0);
        }
        Kind::Tv => {
            black(r(36.0, 23.0, 0.0, -3.0), 2.0);
            outlined(r(36.0, 23.0, 0.0, -3.0), 2.0);
            screen(r(33.0, 20.0, 0.0, -3.0), 1.0);
            metal(r(14.0, 2.5, 0.0, 12.0), 1.0);
        }
        Kind::Console => {
            black(r(36.0, 20.0, 0.0, 0.0), 9.0);
            outlined(r(36.0, 20.0, 0.0, 0.0), 9.0);
            p.rect_filled(r(9.0, 3.0, -8.0, 0.0), u, blue);
            p.rect_filled(r(3.0, 9.0, -8.0, 0.0), u, blue);
            p.circle_filled(at(7.0, 2.0), 2.0 * u, blue);
            p.circle_filled(at(11.5, -2.5), 2.0 * u, rgb(0xe2e8f0));
        }
        Kind::Nas => {
            shaded(p, r(25.0, 33.0, 0.0, 0.0), 4.0 * u, rgb(0x33558a), rgb(0x111a2e));
            outlined(r(25.0, 33.0, 0.0, 0.0), 4.0);
            p.circle_stroke(at(0.0, -4.0), 5.5 * u, Stroke::new(2.0 * u, blue));
            p.circle_filled(at(0.0, 10.0), 1.3 * u, rgb(0x34d399));
        }
        Kind::Camera => {
            metal(r(12.0, 8.0, 0.0, 13.0), 3.0);
            p.circle_filled(at(0.0, -3.0), 14.0 * u, rgb(0xe8ebf0));
            p.circle_filled(at(0.0, -3.0), 8.0 * u, rgb(0x171a21));
            p.circle_filled(at(0.0, -3.0), 3.6 * u, blue);
        }
        Kind::Appliance => {
            metal(r(28.0, 34.0, 0.0, 0.0), 4.0);
            p.circle_filled(at(0.0, 4.0), 9.5 * u, rgb(0x4b5162));
            p.circle_filled(at(0.0, 4.0), 7.0 * u, rgb(0x38bdf8));
            p.circle_filled(at(8.0, -11.0), 1.8 * u, rgb(0x2563eb));
        }
        Kind::Light => {
            p.circle_filled(at(0.0, -4.0), 11.0 * u, rgb(0xfbd24e));
            metal(r(11.0, 9.0, 0.0, 10.0), 2.0);
        }
        Kind::Speaker => {
            black(r(22.0, 30.0, 0.0, 0.0), 10.0);
            outlined(r(22.0, 30.0, 0.0, 0.0), 10.0);
            p.circle_filled(at(0.0, -9.0), 4.0 * u, blue);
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
