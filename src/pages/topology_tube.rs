//! see `NOTICE.md`): a thick bezier tube whose width follows the rate, filled with small dots that
//! run up and down in the measured split. All dots of the canvas go into one mesh.

use egui::{pos2, vec2, Color32, Mesh, Pos2, Stroke, Vec2};

/// Total rate (Mbps) at or below which a link counts as idle.
const IDLE: f32 = 0.00008;
pub const MIN_WIDTH: f32 = 6.0;
pub const MAX_WIDTH: f32 = 22.0;
const STEP: f32 = 3.0;
const BEND: f32 = 0.56;
const DOTS_PER_PX2: f32 = 0.105;
pub const MAX_DOTS: usize = 9000;

/// How much of a dot's colour is kept.
pub fn dot_alpha(dark: bool) -> f32 {
    if dark { 0.85 } else { 0.62 }
}

/// Points evenly spaced along a link, so dots keep one speed and one density all the way.
pub struct Path {
    pub points: Vec<Pos2>,
    normals: Vec<Vec2>,
    pub length: f32,
}

impl Path {
    /// A link from `a` to `b` that leaves and arrives along the direction of the tree. `tail` is
    /// where it runs on to behind the node at `b`.
    pub fn new(a: Pos2, b: Pos2, vertical: bool, tail: Option<Pos2>) -> Path {
        let d = (b - a) * BEND;
        let (c1, c2) = if vertical { (a + vec2(0.0, d.y), b - vec2(0.0, d.y)) } else { (a + vec2(d.x, 0.0), b - vec2(d.x, 0.0)) };
        let steps = (a.distance(b) / 5.0).ceil().max(12.0) as usize;
        let mut rough: Vec<Pos2> = (0..=steps).map(|i| {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            let at = a.to_vec2() * (u * u * u) + c1.to_vec2() * (3.0 * u * u * t) + c2.to_vec2() * (3.0 * u * t * t) + b.to_vec2() * (t * t * t);
            at.to_pos2()
        }).collect();
        rough.extend(tail);
        Path::sample(&rough)
    }

    fn sample(rough: &[Pos2]) -> Path {
        let mut dist = vec![0.0f32];
        for w in rough.windows(2) {
            dist.push(dist[dist.len() - 1] + w[0].distance(w[1]));
        }
        let length = dist[dist.len() - 1];
        let count = ((length / STEP).ceil() as usize + 1).max(2);
        let (mut points, mut normals) = (Vec::with_capacity(count), Vec::with_capacity(count));
        let mut seg = 1;
        for i in 0..count {
            let d = i as f32 / (count - 1) as f32 * length;
            while seg < rough.len() - 1 && dist[seg] < d {
                seg += 1;
            }
            let (a, b) = (rough[seg - 1], rough[seg]);
            let span = dist[seg] - dist[seg - 1];
            let span = if span > 0.0 { span } else { 1.0 };
            points.push(a + (b - a) * ((d - dist[seg - 1]) / span).clamp(0.0, 1.0));
            normals.push(vec2(-(b.y - a.y), b.x - a.x) / span);
        }
        Path { points, normals, length }
    }

    /// The point `t` (0 to 1) along the link, `off` to its side.
    fn at(&self, t: f32, off: f32) -> Pos2 {
        let last = self.points.len() - 1;
        let at = ((t * last as f32).round() as usize).min(last);
        let along = (t * last as f32 - at as f32) * (self.length / last as f32);
        let (p, n) = (self.points[at], self.normals[at]);
        pos2(p.x + n.y * along + n.x * off, p.y - n.x * along + n.y * off)
    }
}

/// 0 at a trickle, 1 near 30 Mbps and above: rates span six orders of magnitude.
fn intensity(mbps: f32) -> f32 {
    if mbps <= IDLE { 0.0 } else { ((mbps * 10000.0 + 1.0).log10() / 5.5).clamp(0.0, 1.0) }
}

/// Width of the tube; 0 for an idle link.
pub fn width(mbps: f32) -> f32 {
    if mbps <= IDLE { 0.0 } else { MIN_WIDTH + (MAX_WIDTH - MIN_WIDTH) * intensity(mbps) }
}

/// Share of the dots going up: the real split, but a direction with traffic stays visible.
pub fn upload_share(up: f32, down: f32) -> f32 {
    if up <= 0.0 { 0.0 } else if down <= 0.0 { 1.0 } else { (up / (up + down)).clamp(0.15, 0.85) }
}

/// Dots that fill each link at its widest, scaled down together when the tree is very large.
pub fn counts(paths: &[Path]) -> Vec<usize> {
    let want: Vec<f32> = paths.iter().map(|p| p.length * MAX_WIDTH * DOTS_PER_PX2).collect();
    let scale = (MAX_DOTS as f32 / want.iter().sum::<f32>().max(1.0)).min(1.0);
    want.iter().map(|n| (n * scale) as usize).collect()
}

/// What a measured link shows now; it follows the readings without jumps.
#[derive(Clone, Copy)]
pub struct Flow {
    pub rate: f32,
    share: f32,
    /// Seconds travelled, faster on a busier link.
    phase: f64,
}

impl Flow {
    /// As `next`, from readings of which one may be missing: then nothing of the last split stays,
    /// so that no dot moves for a direction nobody measured.
    pub fn of(before: Option<Flow>, (up, down): (Option<f32>, Option<f32>), dt: f32) -> Flow {
        let both = up.is_some() && down.is_some();
        let (up, down) = (up.unwrap_or(0.0), down.unwrap_or(0.0));
        let before = before.map(|f| if both { f } else { Flow { rate: up + down, share: upload_share(up, down), ..f } });
        Flow::next(before, up, down, dt)
    }

    /// `before` is the link in the last frame, `dt` the seconds since.
    pub fn next(before: Option<Flow>, up: f32, down: f32, dt: f32) -> Flow {
        let (rate, share) = (up + down, upload_share(up, down));
        let mut f = before.unwrap_or(Flow { rate, share, phase: 0.0 });
        let follow = 1.0 - 0.9f32.powf(dt * 60.0);
        f.rate += (rate - f.rate) * follow;
        if rate <= IDLE && f.rate <= IDLE * 2.0 {
            f.rate = 0.0;
        }
        // the last split is kept while a link fades out
        if rate > 0.0 {
            f.share += (share - f.share) * follow;
        }
        f.phase += f64::from((1.0 + intensity(f.rate) * 1.6) * dt);
        f
    }
}

/// Halo and tube of a busy link, a thin line for an idle one.
pub fn tube(painter: &egui::Painter, path: &Path, rate: f32, color: Color32, dark: bool, fade: f32) {
    let line = |w: f32, alpha: f32| painter.add(egui::Shape::line(path.points.clone(), Stroke::new(w, color.gamma_multiply(alpha * fade))));
    let w = width(rate);
    if w > 0.0 {
        line(w + 7.0, if dark { 0.08 } else { 0.055 });
        line(w, if dark { 0.15 } else { 0.10 });
    } else {
        line(2.5, if dark { 0.24 } else { 0.13 });
    }
}

/// A number in 0..1 that is always the same for the same dot.
fn noise(seed: u64, i: usize, k: u64) -> f32 {
    crate::sim::hash(seed.wrapping_mul(31).wrapping_add(i as u64 * 5 + k))
}

/// The dots of one link: down ones run from the parent to the child, up ones back. `count` fills
/// the widest tube; `min` is the smallest side a square can have and still be seen.
#[allow(clippy::too_many_arguments)]
pub fn dots(mesh: &mut Mesh, path: &Path, flow: Flow, count: usize, seed: u64, up: Color32, down: Color32, min: f32) {
    let w = width(flow.rate);
    if w <= 0.0 || path.length <= 0.0 {
        return;
    }
    let shown = (count as f32 * w / MAX_WIDTH).round() as usize;
    for i in 0..shown {
        let upward = noise(seed, i, 0) < flow.share;
        let start = (i as f64 * 0.618034 + f64::from(noise(seed, i, 1)) * 0.02).fract();
        let speed = 16.0 + noise(seed, i, 2) * 18.0;
        let moved = f64::from(speed) * flow.phase / f64::from(path.length);
        let t = (if upward { start - moved } else { start + moved }).rem_euclid(1.0) as f32;
        let lane = noise(seed, i, 3) * 2.0 - 1.0;
        let size = (1.1 + noise(seed, i, 4) * 0.7).max(min);
        let c = path.at(t, lane * (w / 2.0 - 0.8));
        mesh.add_colored_rect(egui::Rect::from_center_size(c, Vec2::splat(size)), if upward { up } else { down });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_follows_the_rate_between_its_limits() {
        assert_eq!(width(0.0), 0.0);
        assert!(width(0.001) > MIN_WIDTH && width(0.001) < width(1.0));
        assert_eq!(width(5000.0), MAX_WIDTH);
    }

    #[test]
    fn a_direction_with_traffic_stays_visible() {
        assert_eq!(upload_share(0.01, 100.0), 0.15);
        assert_eq!(upload_share(100.0, 0.01), 0.85);
        assert_eq!((upload_share(0.0, 5.0), upload_share(5.0, 0.0)), (0.0, 1.0));
    }

    #[test]
    fn a_direction_that_stops_being_measured_has_no_dots_at_once() {
        let both = Flow::of(None, (Some(5.0), Some(5.0)), 0.0);
        assert_eq!(Flow::of(Some(both), (Some(5.0), None), 0.03).share, 1.0);
        assert_eq!(Flow::of(Some(both), (None, Some(5.0)), 0.03).share, 0.0);
    }

    #[test]
    fn a_large_tree_stays_under_the_dot_limit() {
        let paths: Vec<Path> = (0..100).map(|i| Path::new(pos2(0.0, 0.0), pos2(300.0, i as f32 * 90.0), false, None)).collect();
        let all: usize = counts(&paths).iter().sum();
        assert!(all <= MAX_DOTS && all > MAX_DOTS - paths.len(), "{all}");
    }

    #[test]
    fn a_link_starts_and_ends_where_it_is_told() {
        let p = Path::new(pos2(0.0, 0.0), pos2(200.0, 80.0), false, Some(pos2(250.0, 80.0)));
        assert!(p.points[0].distance(pos2(0.0, 0.0)) < 0.1 && p.points[p.points.len() - 1].distance(pos2(250.0, 80.0)) < 0.1);
    }
}
