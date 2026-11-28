//! Development probe: 3 s of WASAPI loopback, its chunks and level, and what the pipeline makes.
#[cfg(windows)]
fn main() {
    let start = std::time::Instant::now();
    let mut p = sill_audio::pipeline::Pipeline::new(1, "desktop", None).unwrap();
    let (mut chunks, mut frames, mut peak, mut packets, mut bytes) = (0, 0, 0f32, 0, 0);
    let mut first: Option<f64> = None;
    let r = sill_audio::capture::run(
        || start.elapsed().as_secs_f64() < 3.0,
        |c| {
            chunks += 1;
            frames += c.frames();
            peak = c.samples.iter().fold(peak, |m, s| m.max(s.abs()));
            first.get_or_insert(c.time);
            for pk in p.push(&c).unwrap() {
                packets += 1;
                bytes += pk.payload.len();
            }
            true
        },
    );
    println!("{r:?}: {chunks} chunks, {frames} frames ({:.2} s), peak {peak:.3}, {packets} packets, {bytes} bytes, gaps {}, libopus {}",
        frames as f64 / 48000.0, p.gaps(), sill_audio::encoder::version());
    if let Some(t) = first {
        println!("first chunk stamped {:.3} s before the probe ended", sill_net_wall() - t);
    }
}
#[cfg(windows)]
fn sill_net_wall() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64()
}
#[cfg(not(windows))]
fn main() {}
