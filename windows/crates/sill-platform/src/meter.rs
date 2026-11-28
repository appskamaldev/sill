//! What the host itself costs, for the once-a-second stats line: process CPU (percent of one core)
//! and working set. Local only: nothing leaves the machine. No GPU counters: since ADR-10 the host
//! does no GPU work (the capture helper does), and the PDH `GPU Engine(*)` query took about 7 ms a
//! second for a reading that was always empty.

/// One reading.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// Percent of one core since the last reading (100 = one core busy).
    pub cpu_percent: f64,
    pub working_set_mb: f64,
}

impl Reading {
    /// " | cpu 4.2% mem 38 MB".
    pub fn words(&self) -> String {
        format!(" | cpu {:.1}% mem {:.0} MB", self.cpu_percent, self.working_set_mb)
    }
}

#[cfg(windows)]
pub use win::Meter;

#[cfg(not(windows))]
#[derive(Default)]
pub struct Meter;

#[cfg(not(windows))]
impl Meter {
    pub fn new() -> Meter {
        Meter
    }
    pub fn read(&mut self) -> Option<Reading> {
        None
    }
}

#[cfg(windows)]
mod win {
    use super::Reading;
    use std::time::Instant;
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    #[derive(Default)]
    pub struct Meter {
        last: Option<(Instant, u64)>,
    }

    fn ticks(f: FILETIME) -> u64 {
        (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)
    }

    impl Meter {
        pub fn new() -> Meter {
            Meter::default()
        }

        fn cpu_ticks() -> Option<u64> {
            let (mut c, mut e, mut k, mut u) =
                (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
            unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u).ok()? };
            Some(ticks(k) + ticks(u))
        }

        /// A reading since the last one (`None` the first time, which only starts the clock).
        pub fn read(&mut self) -> Option<Reading> {
            let now = Instant::now();
            let cpu = Self::cpu_ticks()?;
            let prev = self.last.replace((now, cpu));
            let (t0, c0) = prev?;
            let wall = now.duration_since(t0).as_secs_f64();
            // FILETIME ticks are 100 ns.
            let cpu_percent = if wall > 0.0 { (cpu.saturating_sub(c0) as f64 / 1e7) / wall * 100.0 } else { 0.0 };
            let mut m = PROCESS_MEMORY_COUNTERS {
                cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                ..Default::default()
            };
            let ws = unsafe {
                if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, m.cb).as_bool() {
                    m.WorkingSetSize as f64 / (1024.0 * 1024.0)
                } else {
                    0.0
                }
            };
            Some(Reading { cpu_percent, working_set_mb: ws })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        let r = Reading { cpu_percent: 4.25, working_set_mb: 38.4 };
        assert_eq!(r.words(), " | cpu 4.2% mem 38 MB");
        assert_eq!(Reading::default().words(), " | cpu 0.0% mem 0 MB");
    }
}
