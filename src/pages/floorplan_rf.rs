//! The signal estimate of the floor plan: distance and walls, corrected near the places that

use crate::floorplan::{inside, Layout, Point, Wall};

const SIGMA: f32 = 1600.0;
const CUTOFF: f32 = 4800.0;
const PRIOR_W: f32 = 0.25;
const GRID: usize = 90;

#[derive(Clone, Debug, PartialEq)]
pub struct Survey {
    pub id: String,
    pub at: Point,
    /// `5g`, `2.4g`, …
    pub band: String,
    pub ap: String,
    pub rssi: f32,
    /// `None`: the radio did not say.
    pub tx_power: Option<f32>,
    pub ap_at: Option<Point>,
    pub stale: bool,
    pub name: String,
}

/// What the phone hears, from what the access point heard of the phone. Unknown transmit power
/// adds nothing.
pub fn downlink(rssi: f32, tx_power: Option<f32>, five: bool) -> f32 {
    let offset = tx_power.map_or(0.0, |tx| (tx - if five { 25.0 } else { 23.0 }).round().clamp(0.0, 8.0));
    (rssi + offset).clamp(-95.0, -28.0)
}

/// Do the segments `a`-`b` and `c`-`d` cross?
fn cross(a: Point, b: Point, c: Point, d: Point) -> bool {
    let ccw = |p: Point, q: Point, r: Point| (r.1 - p.1) * (q.0 - p.0) > (q.1 - p.1) * (r.0 - p.0);
    ccw(a, c, d) != ccw(b, c, d) && ccw(a, b, c) != ccw(a, b, d)
}

#[derive(Clone, Copy, Default)]
pub struct Walls {
    pub load: u32,
    pub other: u32,
}

fn prior(p: Point, ap: Point, five: bool, walls: &[(Point, Point, Wall)]) -> (f32, Walls) {
    let metres = ((p.0 - ap.0).hypot(p.1 - ap.1) / 1000.0).max(0.45);
    let (reference, exponent) = if five { (-35.0, 2.35) } else { (-30.0, 2.05) };
    let mut loss = 10.0 * exponent * metres.log10();
    let mut through = Walls::default();
    for &(a, b, kind) in walls {
        if !cross(ap, p, a, b) {
            continue;
        }
        let (high, low) = match kind {
            Wall::LoadBearing => (14.0, 6.0),
            Wall::Exterior => (10.0, 4.5),
            Wall::Partition => (6.0, 2.5),
            Wall::Glass => (2.5, 1.0),
        };
        loss += if five { high } else { low };
        if kind == Wall::LoadBearing { through.load += 1 } else if kind != Wall::Glass { through.other += 1 }
    }
    (reference - loss, through)
}

fn room_at(layout: &Layout, p: Point) -> Option<usize> {
    layout.rooms.iter().position(|r| inside(p, &r.poly))
}

fn coupling(layout: &Layout, a: Option<usize>, b: Option<usize>) -> f32 {
    let (Some(a), Some(b)) = (a, b) else { return 0.35 };
    let (ra, rb) = (&layout.rooms[a], &layout.rooms[b]);
    if a == b { 1.0 } else if ra.adjacent.contains(&rb.id) || rb.adjacent.contains(&ra.id) { 0.45 } else { 0.15 }
}

struct Measured {
    at: Point,
    room: Option<usize>,
    weight: f32,
    residual: f32,
}

struct Model {
    id: String,
    at: Point,
    /// Correction common to all places.
    reference: f32,
    /// Local correction and how well it is supported, on a grid over the plan.
    grid: Vec<(f32, f32)>,
    points: usize,
}

#[derive(Clone, Copy)]
pub struct Sample {
    pub rssi: f32,
    pub walls: Walls,
    pub calibrated: bool,
    /// Which access point, by place in the list given to `Field::new`.
    pub ap: usize,
}

pub struct Field<'a> {
    layout: &'a Layout,
    five: bool,
    models: Vec<Model>,
    step: f32,
    size: (usize, usize),
    /// Measurements used.
    pub used: usize,
    /// Per room: sum of what was measured there and how often.
    rooms: Vec<(f32, u32)>,
}

impl<'a> Field<'a> {
    pub fn new(layout: &'a Layout, five: bool, aps: &[(String, Point)], surveys: &[Survey]) -> Self {
        let step = (layout.width.max(layout.height).max(1000.0) / GRID as f32).max(200.0);
        let size = ((layout.width / step).ceil() as usize + 2, (layout.height / step).ceil() as usize + 2);
        let band = if five { "5g" } else { "2.4g" };
        let mut rooms = vec![(0.0, 0); layout.rooms.len()];
        let mut used = 0;
        let models = aps.iter().map(|(id, at)| {
            let mut measured = Vec::new();
            let mut raw = Vec::new();
            for s in surveys.iter().filter(|s| s.band == band && &s.ap == id && !s.stale && (-98.0..=-15.0).contains(&s.rssi)) {
                let actual = downlink(s.rssi, s.tx_power, five);
                // measured while the access point stood elsewhere: counts for less
                let moved = s.ap_at.is_some_and(|p| (p.0 - at.0).hypot(p.1 - at.1) > 1000.0);
                let room = room_at(layout, s.at);
                measured.push(Measured { at: s.at, room, weight: if moved { 0.35 } else { 1.0 }, residual: 0.0 });
                raw.push(actual - prior(s.at, *at, five, &layout.walls).0);
                if let Some(r) = room {
                    rooms[r].0 += actual;
                    rooms[r].1 += 1;
                }
                used += 1;
            }
            let num: f32 = measured.iter().zip(&raw).map(|(m, d)| m.weight * d).sum();
            let den: f32 = 0.5 + measured.iter().map(|m| m.weight).sum::<f32>();
            let reference = (num / den).clamp(-8.0, 8.0);
            for (m, d) in measured.iter_mut().zip(&raw) {
                m.residual = (d - reference).clamp(-12.0, 22.0);
            }
            let mut grid = Vec::new();
            if !measured.is_empty() {
                for y in 0..size.1 {
                    for x in 0..size.0 {
                        let p = (x as f32 * step, y as f32 * step);
                        let room = room_at(layout, p);
                        let (mut w_sum, mut v_sum) = (0.0, 0.0);
                        for m in &measured {
                            let d2 = (p.0 - m.at.0).powi(2) + (p.1 - m.at.1).powi(2);
                            if d2 > CUTOFF * CUTOFF {
                                continue;
                            }
                            let w = m.weight * coupling(layout, room, m.room) * (-d2 / (2.0 * SIGMA * SIGMA)).exp();
                            if w >= 1e-4 {
                                w_sum += w;
                                v_sum += w * m.residual;
                            }
                        }
                        grid.push(if w_sum > 0.0 { (v_sum / (PRIOR_W + w_sum), w_sum) } else { (0.0, 0.0) });
                    }
                }
            }
            Model { id: id.clone(), at: *at, reference, grid, points: measured.len() }
        }).collect();
        Field { layout, five, models, step, size, used, rooms }
    }

    fn lookup(&self, grid: &[(f32, f32)], p: Point) -> (f32, f32) {
        let fx = (p.0 / self.step).clamp(0.0, self.size.0 as f32 - 1.001);
        let fy = (p.1 / self.step).clamp(0.0, self.size.1 as f32 - 1.001);
        let (x, y) = (fx as usize, fy as usize);
        let (tx, ty) = (fx - x as f32, fy - y as f32);
        let at = |dx: usize, dy: usize| grid[(y + dy) * self.size.0 + x + dx];
        let mix = |a: (f32, f32), b: (f32, f32), t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        mix(mix(at(0, 0), at(1, 0), tx), mix(at(0, 1), at(1, 1), tx), ty)
    }

    /// The strongest access point at a place; `None` without any.
    pub fn at(&self, p: Point) -> Option<Sample> {
        self.models.iter().enumerate().map(|(i, m)| {
            let (mut rssi, walls) = prior(p, m.at, self.five, &self.layout.walls);
            let mut support = 0.0;
            if !m.grid.is_empty() {
                let (delta, s) = self.lookup(&m.grid, p);
                rssi += m.reference + delta;
                support = s;
            }
            Sample { rssi: rssi.clamp(-95.0, -28.0), walls, calibrated: m.points > 0 && (support >= 0.08 || m.points >= 3), ap: i }
        }).max_by(|a, b| a.rssi.total_cmp(&b.rssi))
    }

    /// A room's value: the mean of what was measured in it, else the estimate at its probe point.
    pub fn room(&self, i: usize) -> (Option<Sample>, u32) {
        let (sum, n) = self.rooms[i];
        let mut sample = self.at(self.layout.rooms[i].probe);
        if let Some(s) = sample.as_mut().filter(|_| n > 0) {
            (s.rssi, s.calibrated) = (sum / n as f32, true);
        }
        (sample, n)
    }

    pub fn ap_id(&self, i: usize) -> &str {
        &self.models[i].id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        crate::floorplan::parse(&serde_json::from_str(super::super::SAMPLE).unwrap()).unwrap()
    }

    #[test]
    fn walls_and_distance_weaken_and_measurements_correct() {
        let l = layout();
        let aps = [("router".to_string(), (1500.0, 1500.0))];
        let plain = Field::new(&l, true, &aps, &[]);
        let near = plain.at((2000.0, 1500.0)).unwrap();
        let far = plain.at((8500.0, 6500.0)).unwrap();
        assert!(near.rssi > far.rssi && !near.calibrated && far.walls.load + far.walls.other > 0);
        assert!(plain.at((100.0, 100.0)).is_some() && Field::new(&l, true, &[], &[]).at((0.0, 0.0)).is_none());
        let s = Survey { id: "a".into(), at: (2000.0, 1500.0), band: "5g".into(), ap: "router".into(), rssi: near.rssi - 10.0, tx_power: None, ap_at: None, stale: false, name: String::new() };
        let measured = Field::new(&l, true, &aps, std::slice::from_ref(&s));
        assert!(measured.at((2000.0, 1500.0)).unwrap().rssi < near.rssi - 3.0 && measured.used == 1);
        // old measurements and other bands do not count
        assert_eq!(Field::new(&l, true, &aps, &[Survey { stale: true, ..s.clone() }]).used, 0);
        assert_eq!(Field::new(&l, false, &aps, std::slice::from_ref(&s)).used, 0);
        assert_eq!(downlink(-60.0, None, true), -60.0);
        assert_eq!(downlink(-60.0, Some(31.0), true), -54.0);
        // the L-shaped hall does not hold the room in its corner
        assert!(inside((1000.0, 5000.0), &l.rooms[1].poly) && !inside((5000.0, 7000.0), &l.rooms[1].poly));
    }
}
