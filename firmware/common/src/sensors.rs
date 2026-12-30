//! The shared readings.
//!
//! Every field of [`READINGS`] is filled by the CAN task, from the hub's and the
//! car's frames; the oil temperature probe is on the hub, not on the displays.

use core::cell::Cell;

use critical_section::Mutex;
use gauge_core::app::Readings;

/// The latest readings, for the UI loop. The CAN task fills in every field.
pub static READINGS: Mutex<Cell<Readings>> =
    Mutex::new(Cell::new(Readings { oil_temp_f: None, map_kpa: None, baro_kpa: None, rpm: None, coolant_f: None, intake_f: None, afr: None, headlights: None }));

pub fn latest() -> Readings {
    critical_section::with(|cs| READINGS.borrow(cs).get())
}

/// Changes some of the latest readings.
pub fn update(f: impl FnOnce(&mut Readings)) {
    critical_section::with(|cs| {
        let cell = READINGS.borrow(cs);
        let mut r = cell.get();
        f(&mut r);
        cell.set(r);
    });
}
