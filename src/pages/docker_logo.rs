use crate::theme::Pal;
use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};

fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Paints the tile of the container into `rect`, which is square.
pub fn draw(p: &Painter, rect: Rect, name: &str, image: &str, pal: &Pal) {
    let key = format!("{name} {image}").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| key.contains(w));
    let c = rect.center();
    // the pictures are laid out on a grid of 32, filling about two thirds of the tile
    let u = rect.width() * 0.64 / 32.0;
    let q = |x: f32, y: f32| pos2(c.x + (x - 16.0) * u, c.y + (y - 16.0) * u);
    let tile = |fill: Color32| {
        p.rect_filled(rect, 8.0, fill);
    };
    let line = |pts: &[Pos2], w: f32, color: Color32| {
        p.add(Shape::line(pts.to_vec(), Stroke::new(w * u, color)));
    };
    let fill = |pts: &[Pos2], color: Color32| {
        p.add(Shape::convex_polygon(pts.to_vec(), color, Stroke::NONE));
    };
    let block = |x: f32, y: f32, w: f32, h: f32, round: f32, color: Color32| {
        p.rect_filled(Rect::from_min_size(q(x, y), vec2(w * u, h * u)), round * u, color);
    };
    let arc = |center: Pos2, radius: f32, from: f32, to: f32| -> Vec<Pos2> {
        (0..=16).map(|i| {
            let a = from + (to - from) * i as f32 / 16.0;
            pos2(center.x + radius * u * a.cos(), center.y + radius * u * a.sin())
        }).collect()
    };
    let white = Color32::WHITE;
    use std::f32::consts::PI;

    if has(&["openlist", "alist"]) {
        tile(pal.blue);
        line(&[q(5.0, 9.0), q(13.0, 9.0), q(16.0, 12.0), q(27.0, 12.0), q(27.0, 25.0), q(5.0, 25.0), q(5.0, 9.0)], 2.2, white);
        line(&[q(10.0, 17.0), q(22.0, 17.0)], 2.2, white);
        line(&[q(10.0, 21.0), q(18.0, 21.0)], 2.2, white);
    } else if has(&["speedtest", "openspeed"]) {
        tile(pal.blue_soft);
        line(&arc(q(16.0, 18.0), 11.0, PI * 0.85, PI * 2.15), 3.0, pal.blue);
        line(&[q(16.0, 19.0), q(22.0, 12.0)], 2.6, pal.blue);
        p.circle_filled(q(16.0, 19.0), 2.4 * u, pal.blue);
    } else if has(&["home-assistant", "homeassistant", "hass"]) {
        tile(rgb(0x0ea5e9));
        line(&[q(5.0, 15.0), q(16.0, 5.0), q(27.0, 15.0)], 2.2, white);
        line(&[q(8.0, 14.0), q(8.0, 27.0), q(24.0, 27.0), q(24.0, 14.0)], 2.2, white);
        line(&[q(16.0, 27.0), q(16.0, 13.0)], 2.0, white);
        line(&[q(16.0, 22.0), q(12.0, 18.0)], 2.0, white);
        line(&[q(16.0, 20.0), q(20.0, 16.5)], 2.0, white);
        for (x, y) in [(16.0, 13.0), (11.8, 17.6), (20.2, 16.2)] {
            p.circle_filled(q(x, y), 1.8 * u, white);
        }
    } else if has(&["immich"]) && !has(&["postgres", "redis", "valkey"]) {
        tile(pal.subtle);
        let petals = [0xffb400u32, 0x18c249, 0x4250af, 0x7c3aed, 0xed79b5, 0x0ea5e9, 0xfb923c, 0xfa2921];
        for (i, color) in petals.into_iter().enumerate() {
            let a = -PI / 2.0 + i as f32 * PI / 4.0;
            let at = |turn: f32, r: f32| q(16.0 + r * (a + turn).cos(), 16.0 + r * (a + turn).sin());
            fill(&[at(0.0, 2.0), at(-0.38, 9.0), at(0.0, 13.0), at(0.38, 9.0)], rgb(color));
        }
        p.circle_filled(c, 3.0 * u, pal.subtle);
    } else if has(&["postgres", "pgvecto"]) {
        tile(pal.blue_soft);
        let blue = rgb(0x336791);
        p.circle_filled(q(15.0, 14.0), 9.0 * u, blue);
        block(12.0, 18.0, 6.0, 10.0, 3.0, blue);
        p.circle_filled(q(23.0, 15.0), 5.0 * u, blue);
        line(&arc(q(14.0, 14.0), 5.0, PI * 0.55, PI * 1.35), 1.6, white);
        for x in [13.5, 20.0] {
            p.circle_filled(q(x, 12.5), 1.3 * u, white);
        }
    } else if has(&["redis", "valkey"]) {
        tile(pal.bad_soft);
        for (y, color) in [(20.0, 0xa41e11u32), (15.0, 0xc62828), (10.0, 0xdc382d)] {
            fill(&[q(5.0, y), q(16.0, y - 4.5), q(27.0, y), q(16.0, y + 4.5)], rgb(color));
            fill(&[q(5.0, y), q(16.0, y + 4.5), q(16.0, y + 7.5), q(5.0, y + 3.0)], rgb(color));
            fill(&[q(27.0, y), q(16.0, y + 4.5), q(16.0, y + 7.5), q(27.0, y + 3.0)], rgb(color));
        }
        block(13.5, 9.2, 5.0, 1.8, 0.9, white);
    } else if has(&["caddy"]) {
        tile(pal.ok_soft);
        line(&[q(11.0, 15.0), q(11.0, 11.0)], 2.8, rgb(0x0284c7));
        line(&arc(q(16.0, 11.0), 5.0, PI, PI * 2.0), 2.8, rgb(0x0284c7));
        line(&[q(21.0, 11.0), q(21.0, 15.0)], 2.8, rgb(0x0284c7));
        block(7.5, 14.0, 17.0, 13.0, 3.5, rgb(0x10b981));
        p.circle_filled(q(16.0, 19.5), 2.0 * u, white);
        line(&[q(16.0, 20.0), q(16.0, 23.5)], 1.8, white);
    } else if has(&["hl-home", "rustylab", "agent"]) {
        tile(pal.blue);
        line(&[q(16.0, 4.0), q(27.0, 10.0), q(27.0, 22.0), q(16.0, 28.0), q(5.0, 22.0), q(5.0, 10.0), q(16.0, 4.0)], 2.2, white);
        line(&[q(5.0, 10.0), q(16.0, 16.0), q(27.0, 10.0)], 2.0, white);
        line(&[q(16.0, 16.0), q(16.0, 28.0)], 2.0, white);
    } else if has(&["tailscale"]) {
        tile(rgb(0x1e293b));
        for (row, y) in [6.0, 16.0, 26.0].into_iter().enumerate() {
            for (col, x) in [6.0, 16.0, 26.0].into_iter().enumerate() {
                let lit = row == 1 || (row == 2 && col == 1);
                p.circle_filled(q(x, y), 3.2 * u, if lit { white } else { white.gamma_multiply(0.28) });
            }
        }
    } else if has(&["mihomo", "clash", "nikki"]) {
        tile(pal.blue_soft);
        fill(&[q(16.0, 4.0), q(27.0, 9.0), q(27.0, 18.0), q(16.0, 29.0), q(5.0, 18.0), q(5.0, 9.0)], rgb(0x4f46e5));
        line(&[q(11.0, 16.0), q(14.5, 20.0), q(21.5, 12.5)], 2.6, white);
    } else {
        // any other: the Docker whale
        tile(pal.blue_soft);
        for (x, y) in [(7.0, 12.5), (11.7, 12.5), (16.4, 12.5), (11.7, 8.0), (16.4, 8.0)] {
            block(x, y, 4.0, 3.6, 0.5, rgb(0x0ea5e9));
        }
        fill(&[q(3.0, 17.0), q(25.0, 17.0), q(23.0, 22.0), q(17.0, 26.0), q(9.0, 25.0), q(5.0, 22.0)], rgb(0x0284c7));
        fill(&[q(23.0, 17.0), q(26.0, 13.0), q(27.5, 16.0), q(31.0, 16.0), q(28.0, 19.5), q(24.0, 19.5)], rgb(0x0284c7));
    }
    p.rect_stroke(rect, 8.0, Stroke::new(1.0, pal.hairline), StrokeKind::Inside);
}
