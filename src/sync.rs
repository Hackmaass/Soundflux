//! Timing: keeps each output the right delay behind the main one.
//! All positions and lengths are in audio frames.

/// The last couple of seconds of captured audio, addressed by absolute position.
pub struct History {
    buf: Vec<f32>,
    pub channels: usize,
    capacity: u64,
    pub written: u64,
}

impl History {
    pub fn new(capacity: u64, channels: usize) -> Self {
        Self {
            buf: vec![0.; capacity as usize * channels],
            channels,
            capacity,
            // Starting one buffer in means "just before now" is valid silence.
            written: capacity,
        }
    }

    pub fn push(&mut self, samples: &[f32]) {
        for frame in samples.chunks_exact(self.channels) {
            let at = (self.written % self.capacity) as usize * self.channels;
            self.buf[at..at + self.channels].copy_from_slice(frame);
            self.written += 1;
        }
    }

    pub fn push_silence(&mut self, frames: u64) {
        for _ in 0..frames {
            let at = (self.written % self.capacity) as usize * self.channels;
            self.buf[at..at + self.channels].fill(0.);
            self.written += 1;
        }
    }

    fn frame(&self, at: u64) -> &[f32] {
        let at = (at % self.capacity) as usize * self.channels;
        &self.buf[at..at + self.channels]
    }

    /// The position within `reach` of `goal` that sounds most like `from` for `frames` frames.
    fn lookalike(&self, from: u64, goal: u64, reach: u64, frames: u64) -> u64 {
        let likeness = |at: u64| {
            let (mut same, mut power) = (0f32, 1e-9f32);
            for i in 0..frames {
                let (a, b) = (self.frame(from + i)[0], self.frame(at + i)[0]);
                same += a * b;
                power += b * b;
            }
            same / power.sqrt()
        };
        let mut best = (goal, likeness(goal));
        for at in goal.saturating_sub(reach)..=goal + reach {
            let score = likeness(at);
            if at + frames <= self.written && score > best.1 {
                best = (at, score);
            }
        }
        best.0
    }
}

/// One output's place in the history.
pub struct Tap {
    read: u64,
    target: u64,
    /// Smoothed distance from the target; packets arrive in lumps of 10 ms.
    error: f64,
    /// Silent until there is a full delay's worth of sound to start from.
    waiting: bool,
}

impl Tap {
    pub fn new(target: u64, written: u64) -> Self {
        Self {
            read: written,
            target,
            error: 0.,
            waiting: true,
        }
    }

    /// Forgets the past: the next sound captured is the next one played.
    pub fn restart(&mut self, written: u64) {
        *self = Self::new(self.target, written);
    }

    pub fn set_target(&mut self, target: u64) {
        self.error += self.target as f64 - target as f64;
        self.target = target;
    }

    /// Puts the next samples for a device in `out`, topping its queue up to `fill` frames.
    pub fn next(
        &mut self,
        history: &History,
        queued: u64,
        fill: u64,
        rate: u64,
        out: &mut Vec<f32>,
    ) {
        out.clear();
        if history.written - self.read > history.capacity / 2 {
            self.restart(history.written);
        }
        let ahead = history.written - self.read;
        if self.waiting {
            if ahead < self.target {
                return;
            }
            self.waiting = false;
            self.error = 0.;
        } else if ahead == 0 && queued == 0 {
            self.waiting = true;
            return;
        } else {
            let late = (ahead + queued) as f64 - self.target as f64;
            self.error += (late - self.error) * 0.01;
        }

        let frames = fill.saturating_sub(queued).min(ahead);
        // Bluetooth stalls and device clocks differ, so outputs drift apart. Past 10 ms, cross-fade
        // to the right place, at a spot where the waveforms line up so it can't be heard.
        if self.error.abs() > rate as f64 / 100. && frames >= rate / 250 {
            let goal = self.read.saturating_add_signed(self.error as i64);
            let goal = goal.min(history.written - frames);
            let to = history.lookalike(self.read, goal, rate / 250, frames);
            for i in 0..frames {
                let mix = i as f32 / frames as f32;
                let (old, new) = (history.frame(self.read + i), history.frame(to + i));
                out.extend(old.iter().zip(new).map(|(a, b)| a + (b - a) * mix));
            }
            self.error -= to as f64 - self.read as f64;
            self.read = to;
        } else {
            for i in 0..frames {
                out.extend_from_slice(history.frame(self.read + i));
            }
        }
        self.read += frames;
    }
}

/// Extra delay for an output so it lines up with the main one, given each device's own latency.
pub fn delay_ms(main_latency: u32, own_latency: u32) -> u32 {
    main_latency.saturating_sub(own_latency)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u64 = 48_000;

    /// Mirrors a tone for `ticks` of 5 ms onto a device whose clock is off by `ppm`, while the main
    /// output stalls for `stall` ticks every 100. Returns the worst smoothed error in ms once
    /// settled, and the biggest step between two samples.
    fn mirror(ppm: f64, stall: u64, ticks: u64) -> (f64, f32) {
        let target = RATE * 150 / 1000;
        let mut history = History::new(RATE * 2, 1);
        let mut tap = Tap::new(target, history.written);
        let (mut queued, mut played, mut phase) = (0u64, 0f64, 0f32);
        let (mut worst, mut step, mut last) = (0f64, 0f32, None);
        let mut out = Vec::new();
        for tick in 0..ticks {
            if tick % 2 == 0 && tick % 100 >= stall {
                for _ in 0..480 {
                    phase += 440. * std::f32::consts::TAU / RATE as f32;
                    history.push(&[phase.sin()]);
                }
                phase %= std::f32::consts::TAU;
            }
            played += 240. * (1. + ppm / 1e6);
            queued = queued.saturating_sub(played as u64);
            played = played.fract();
            tap.next(&history, queued, RATE * 30 / 1000, RATE, &mut out);
            queued += out.len() as u64;
            for &sample in &out {
                step = step.max((sample - last.unwrap_or(sample)).abs());
                last = Some(sample);
            }
            if tick > 200 {
                worst = worst.max(tap.error.abs() * 1000. / RATE as f64);
            }
        }
        (worst, step)
    }

    #[test]
    fn drift_and_stalls_are_corrected_without_clicks() {
        // The tone itself moves at most 0.058 per sample; a click would be far above that.
        for (ppm, stall) in [(0., 0), (-300., 0), (300., 0), (0., 8), (300., 12)] {
            let (worst, step) = mirror(ppm, stall, 12_000);
            assert!(worst < 25., "{ppm} ppm, {stall}: {worst} ms off");
            assert!(step < 0.09, "{ppm} ppm, {stall}: clicked, {step}");
        }
    }

    #[test]
    fn a_new_delay_applies_with_the_next_write() {
        let mut history = History::new(RATE * 2, 1);
        let mut tap = Tap::new(4_800, history.written);
        let mut out = Vec::new();
        history.push_silence(4_800);
        tap.next(&history, 0, 1_440, RATE, &mut out);
        assert_eq!(out.len(), 1_440);
        tap.set_target(9_600);
        history.push_silence(480);
        tap.next(&history, 960, 1_440, RATE, &mut out);
        let lag = history.written - tap.read + 1_440;
        assert!(lag.abs_diff(9_600) < RATE / 100, "{lag}");
    }

    #[test]
    fn running_dry_waits_instead_of_repeating_old_sound() {
        let mut history = History::new(RATE, 1);
        let mut tap = Tap::new(1_000, history.written);
        let mut out = Vec::new();
        history.push(&vec![1.; 1_000]);
        tap.next(&history, 0, 1_440, RATE, &mut out);
        assert_eq!(out.len(), 1_000);
        for _ in 0..50 {
            tap.next(&history, 0, 1_440, RATE, &mut out);
            assert!(out.is_empty());
        }
    }

    #[test]
    fn delay_only_ever_waits_for_a_slower_main_output() {
        assert_eq!(delay_ms(150, 0), 150);
        assert_eq!(delay_ms(200, 120), 80);
        assert_eq!(delay_ms(0, 150), 0);
    }
}
