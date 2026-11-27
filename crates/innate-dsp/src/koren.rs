//! Koren's SPICE triode model (N. Koren, "Improved vacuum tube models for SPICE simulations", 1996).

/// 12AX7 fit.
const MU: f64 = 100.0;
const EX: f64 = 1.4;
const KG1: f64 = 1060.0;
const KP: f64 = 600.0;
const KVB: f64 = 300.0;

/// Plate current in amps for a grid-cathode and plate-cathode voltage.
pub fn plate_current(vgk: f64, vpk: f64) -> f64 {
    if vpk <= 0.0 {
        return 0.0;
    }
    let x = KP * (1.0 / MU + vgk / (KVB + vpk * vpk).sqrt());
    // ln(1 + e^x) without overflow
    let soft = if x > 30.0 { x } else { x.exp().ln_1p() };
    let e1 = vpk / KP * soft;
    2.0 * e1.powf(EX) / KG1
}

/// Plate current of a stage whose plate sits behind `r_load` on a `vb` supply, and whose cathode
/// sits at `vk` (bypassed) or behind `r_cathode` (unbypassed, pass `vk` = 0).
pub fn loaded_plate_current(vg: f64, vb: f64, r_load: f64, r_cathode: f64, vk: f64) -> f64 {
    // i - plate_current(...) is monotonic in i, so bisection always converges
    let (mut lo, mut hi) = (0.0, vb / (r_load + r_cathode));
    for _ in 0..60 {
        let i = 0.5 * (lo + hi);
        let vpk = vb - i * (r_load + r_cathode) - vk;
        if plate_current(vg - i * r_cathode - vk, vpk) > i {
            lo = i;
        } else {
            hi = i;
        }
    }
    0.5 * (lo + hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_data_sheet_operating_point() {
        // 12AX7 data sheets give 1.2 mA at 250 V plate, -2 V grid
        let i = plate_current(-2.0, 250.0);
        assert!((i - 1.2e-3).abs() < 0.36e-3, "{i}");
    }

    #[test]
    fn current_rises_with_grid_and_plate_voltage() {
        assert!(plate_current(-1.0, 200.0) > plate_current(-2.0, 200.0));
        assert!(plate_current(-1.0, 250.0) > plate_current(-1.0, 150.0));
        assert!(plate_current(-8.0, 250.0) < 1e-5);
        assert_eq!(plate_current(0.0, -5.0), 0.0);
    }

    #[test]
    fn loaded_stage_sits_on_its_load_line() {
        let i = loaded_plate_current(0.0, 367.0, 120e3, 680.0, 0.0);
        let vp = 367.0 - i * 120e3;
        assert!(vp > 100.0 && vp < 260.0, "plate at {vp} V");
        let vgk = -i * 680.0;
        assert!((plate_current(vgk, 367.0 - i * 120_680.0) - i).abs() < 1e-9);
    }
}
