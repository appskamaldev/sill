//! Development probe: the monitors and the Desktop's stops as a device would get them.
#[cfg(windows)]
fn main() {
    for m in sill_capture::monitors() {
        println!(
            "{} {}x{} at {},{} {} Hz scale {:.2} primary={} name={:?}",
            m.device, m.width, m.height, m.left, m.top, m.refresh_hz, m.dpi_scale, m.primary, m.name
        );
    }
}
#[cfg(not(windows))]
fn main() {}
