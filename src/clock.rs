//! `Instant` for the code that also runs in a browser, where the one of `std` panics.
#[cfg(not(target_arch = "wasm32"))]
pub use std::time::Instant;
#[cfg(target_arch = "wasm32")]
pub use web_time::Instant;
#[cfg(all(feature = "gui", not(target_arch = "wasm32")))]
pub use std::time::SystemTime;
#[cfg(all(feature = "gui", target_arch = "wasm32"))]
pub use web_time::SystemTime;

/// Hour, minute and second of `t` on the clock on the wall where the window is: of this computer,
/// or of the browser. `None` if the system cannot say.
#[cfg(all(feature = "gui", target_arch = "wasm32"))]
pub fn time_of_day(t: SystemTime) -> Option<(u32, u32, u32)> {
    let ms = t.duration_since(web_time::UNIX_EPOCH).ok()?.as_millis() as f64;
    let d = js_sys::Date::new(&ms.into());
    Some((d.get_hours(), d.get_minutes(), d.get_seconds()))
}
#[cfg(all(feature = "gui", not(target_arch = "wasm32")))]
pub fn time_of_day(t: SystemTime) -> Option<(u32, u32, u32)> {
    let secs = t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as libc::time_t;
    // SAFETY: `tm` is plain data that the call fills; both pointers live through the call
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        #[cfg(unix)]
        let ok = !libc::localtime_r(&secs, &mut tm).is_null();
        #[cfg(windows)]
        let ok = libc::localtime_s(&mut tm, &secs) == 0;
        ok.then_some(tm)?
    };
    Some((tm.tm_hour as u32, tm.tm_min as u32, tm.tm_sec as u32))
}

/// (year, month, day, hour, minute) of `secs` since 1970 on the same clock.
#[cfg(all(feature = "gui", target_arch = "wasm32"))]
pub fn date_of(secs: i64) -> Option<(i32, u32, u32, u32, u32)> {
    let d = js_sys::Date::new(&(secs as f64 * 1000.0).into());
    Some((d.get_full_year() as i32, d.get_month() + 1, d.get_date(), d.get_hours(), d.get_minutes()))
}
#[cfg(all(feature = "gui", not(target_arch = "wasm32")))]
pub fn date_of(secs: i64) -> Option<(i32, u32, u32, u32, u32)> {
    let secs = secs as libc::time_t;
    // SAFETY: as in `time_of_day`
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        #[cfg(unix)]
        let ok = !libc::localtime_r(&secs, &mut tm).is_null();
        #[cfg(windows)]
        let ok = libc::localtime_s(&mut tm, &secs) == 0;
        ok.then_some(tm)?
    };
    Some((tm.tm_year + 1900, tm.tm_mon as u32 + 1, tm.tm_mday as u32, tm.tm_hour as u32, tm.tm_min as u32))
}

/// Puts readings on our clock at the distance they had on the clock of the machine that took them.
/// The way here takes longer for one than for the next, and a browser may draw late; a speed made
/// from the times of arrival would jump although the traffic is steady.
#[derive(Default)]
pub struct Elsewhere {
    first: Option<(u64, Instant)>,
}

impl Elsewhere {
    /// `taken_ms` is the other clock, `now` the arrival, which counts when the other is not known
    /// or started again.
    pub fn at(&mut self, taken_ms: Option<u64>, now: Instant) -> Instant {
        let Some(ms) = taken_ms else { return now };
        match self.first.and_then(|(first, at)| at.checked_add(std::time::Duration::from_millis(ms.checked_sub(first)?))) {
            Some(at) => at,
            None => {
                self.first = Some((ms, now));
                now
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Read every second at 8 Mbps, but arriving unevenly: the speed stays the same.
    #[test]
    #[cfg(feature = "gui")]
    fn late_arrivals_do_not_change_the_speed() {
        use crate::{connect::{worker::Live, Status}, openwrt::{Real, Snapshot}};
        let start = Instant::now();
        let mut clock = Elsewhere::default();
        let (mut live, mut real) = (Live::default(), None::<Real>);
        for (i, late) in [0, 900, 50, 950, 950, 0].into_iter().enumerate() {
            let i = i as u64;
            let at = clock.at(Some(5000 + i * 1000), start + Duration::from_millis(i * 1000 + late));
            let bytes = Some(i * 1_000_000);
            let snap = Snapshot { rx_bytes: bytes, tx_bytes: bytes, ..Default::default() };
            match &mut real {
                Some(r) => r.update(snap, at),
                None => real = Some(Real::read_at(snap, at)),
            }
            live.update(Ok(Status { wan_rx_bytes: bytes, wan_tx_bytes: bytes, ..Default::default() }), at);
            if i > 0 {
                assert_eq!((live.rate(), real.as_ref().unwrap().rate), ((Some(8.0), Some(8.0)), (Some(8.0), Some(8.0))), "reading {i}");
            }
        }
    }

    #[test]
    fn an_unknown_or_restarted_clock_uses_the_arrival() {
        let (t, sec) = (Instant::now(), Duration::from_secs);
        let mut clock = Elsewhere::default();
        assert_eq!(clock.at(None, t), t);
        assert_eq!(clock.at(Some(9000), t), t);
        assert_eq!(clock.at(Some(10_000), t + sec(3)), t + sec(1));
        assert_eq!(clock.at(Some(200), t + sec(4)), t + sec(4));
        assert_eq!(clock.at(Some(1200), t + sec(9)), t + sec(5));
        assert!(clock.at(Some(u64::MAX), t + sec(9)) >= t);
    }
}
