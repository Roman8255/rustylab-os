//! `src/features/topology/floorplan/floorplanCalc.ts`.

use serde_json::Value;

/// Largest layout file taken.
pub const MAX_BYTES: usize = 64 * 1024;
const MAX_ROOMS: usize = 64;
const MAX_WALLS: usize = 400;
const MAX_CORNERS: usize = 200;

pub type Point = (f32, f32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wall {
    LoadBearing,
    Exterior,
    Partition,
    Glass,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Room {
    pub id: String,
    pub name: String,
    pub area: Option<String>,
    pub poly: Vec<Point>,
    pub label: Point,
    pub probe: Point,
    pub tint: String,
    pub adjacent: Vec<String>,
    pub excluded: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Millimetres.
    pub width: f32,
    pub height: f32,
    pub outline: Vec<Point>,
    pub rooms: Vec<Room>,
    pub walls: Vec<(Point, Point, Wall)>,
    /// Places of access points by their name in the file.
    pub default_pins: Vec<(String, Point)>,
    pub gateway: Option<Point>,
}

fn number(v: &Value) -> Option<f32> {
    v.as_f64().filter(|n| n.is_finite() && n.abs() <= 200_000.0).map(|n| n as f32)
}

fn point(v: &Value) -> Option<Point> {
    let a = v.as_array().filter(|a| a.len() == 2)?;
    Some((number(&a[0])?, number(&a[1])?))
}

/// `{"x":1,"y":2}`.
pub fn pin(v: &Value) -> Option<Point> {
    Some((number(&v["x"])?, number(&v["y"])?))
}

fn corners(v: &Value) -> Option<Vec<Point>> {
    let a = v.as_array().filter(|a| (3..=MAX_CORNERS).contains(&a.len()))?;
    a.iter().map(point).collect()
}

fn text(v: &Value, max: usize) -> Option<String> {
    v.as_str().filter(|s| !s.trim().is_empty() && s.chars().count() <= max).map(String::from)
}

pub fn parse(v: &Value) -> Option<Layout> {
    if v["version"].as_u64() != Some(1) {
        return None;
    }
    let size = |k: &str| number(&v[k]).filter(|n| *n > 0.0);
    let (width, height) = (size("widthMm")?, size("heightMm")?);
    let rooms = v["rooms"].as_array().filter(|a| a.len() <= MAX_ROOMS)?;
    let rooms: Option<Vec<Room>> = rooms
        .iter()
        .map(|r| {
            Some(Room {
                id: text(&r["id"], 64)?,
                name: text(&r["name"], 64)?,
                area: text(&r["area"], 32),
                poly: corners(&r["poly"])?,
                label: point(&r["labelPos"])?,
                probe: point(&r["probePos"])?,
                tint: text(&r["tint"], 16).unwrap_or_default(),
                adjacent: r["adjacent"].as_array().into_iter().flatten().filter_map(|a| text(a, 64)).collect(),
                excluded: r["excludeFromCoverage"] == true,
            })
        })
        .collect();
    let walls = v["walls"].as_array().filter(|a| a.len() <= MAX_WALLS)?;
    let walls: Option<Vec<_>> = walls
        .iter()
        .map(|w| {
            let kind = match w["kind"].as_str()? {
                "load-bearing" => Wall::LoadBearing,
                "exterior" => Wall::Exterior,
                "partition" => Wall::Partition,
                "glass" => Wall::Glass,
                _ => return None,
            };
            Some(((number(&w["x1"])?, number(&w["y1"])?), (number(&w["x2"])?, number(&w["y2"])?), kind))
        })
        .collect();
    let default_pins = v["defaultApPins"].as_object().into_iter().flatten().take(8).filter_map(|(k, p)| Some((k.chars().take(32).collect(), pin(p)?))).collect();
    Some(Layout { width, height, outline: corners(&v["outline"])?, rooms: rooms?, walls: walls?, default_pins, gateway: pin(&v["gatewayPin"]) })
}

/// Used by the drawing only.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn inside(p: Point, poly: &[Point]) -> bool {
    let mut inside = false;
    let mut j = poly.len().saturating_sub(1);
    for (i, &(xi, yi)) in poly.iter().enumerate() {
        let (xj, yj) = poly[j];
        if (yi > p.1) != (yj > p.1) && p.0 < (xj - xi) * (p.1 - yi) / (yj - yi + 1e-9) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}
