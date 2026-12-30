//! Sound enhancements: bass and treble for one output.

use std::f32::consts::TAU;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tone {
    pub bass_db: i32,
    pub treble_db: i32,
}

#[derive(Clone, Copy)]
struct Shelf {
    b: [f32; 3],
    a: [f32; 2],
}

impl Shelf {
    /// A shelf from the Audio EQ Cookbook. `side` is 1 to lift below `hz`, -1 to lift above it.
    fn new(side: f32, hz: f32, db: i32, rate: f32) -> Self {
        let gain = 10f32.powf(db as f32 / 40.);
        let (sin, cos) = (TAU * hz / rate).sin_cos();
        let cos = cos * side;
        let slope = sin * std::f32::consts::SQRT_2 * gain.sqrt();
        let (up, down) = (gain + 1., gain - 1.);
        let a0 = up + down * cos + slope;
        Self {
            b: [
                gain * (up - down * cos + slope) / a0,
                side * 2. * gain * (down - up * cos) / a0,
                gain * (up - down * cos - slope) / a0,
            ],
            a: [
                side * -2. * (down + up * cos) / a0,
                (up + down * cos - slope) / a0,
            ],
        }
    }
}

/// Applies a [`Tone`] to a stream. Boosted peaks may pass full scale: Windows' mixer limits them.
pub struct Filter {
    tone: Tone,
    rate: f32,
    shelves: [Shelf; 2],
    /// Two values per shelf, per channel.
    memory: Vec<[[f32; 2]; 2]>,
}

impl Filter {
    pub fn new(tone: Tone, rate: u64, channels: usize) -> Self {
        let rate = rate as f32;
        Self {
            tone,
            rate,
            shelves: Self::shelves(tone, rate),
            memory: vec![[[0.; 2]; 2]; channels],
        }
    }

    fn shelves(tone: Tone, rate: f32) -> [Shelf; 2] {
        [
            Shelf::new(1., 150., tone.bass_db, rate),
            Shelf::new(-1., 4_000., tone.treble_db, rate),
        ]
    }

    pub fn set(&mut self, tone: Tone) {
        if tone != self.tone {
            self.tone = tone;
            self.shelves = Self::shelves(tone, self.rate);
        }
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        if self.tone == Tone::default() {
            return;
        }
        for frame in samples.chunks_exact_mut(self.memory.len()) {
            for (sample, memory) in frame.iter_mut().zip(&mut self.memory) {
                for (Shelf { b, a }, m) in self.shelves.iter().zip(memory) {
                    let x = *sample;
                    let y = b[0] * x + m[0];
                    m[0] = b[1] * x - a[0] * y + m[1];
                    m[1] = b[2] * x - a[1] * y;
                    *sample = y;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much a tone of `hz` gets louder, in dB.
    fn gain(tone: Tone, hz: f32) -> f32 {
        let mut sound: Vec<f32> = (0..48_000)
            .flat_map(|i| [(TAU * hz * i as f32 / 48_000.).sin() * 0.1, 0.])
            .collect();
        let loudness = |s: &[f32]| s[48_000..].iter().map(|x| x * x).sum::<f32>();
        let before = loudness(&sound);
        Filter::new(tone, 48_000, 2).process(&mut sound);
        assert!(
            sound.iter().skip(1).step_by(2).all(|x| *x == 0.),
            "channels mixed"
        );
        10. * (loudness(&sound) / before).log10()
    }

    #[test]
    fn bass_and_treble_change_only_their_own_range() {
        for db in [-12, 6, 12] {
            let bass = Tone {
                bass_db: db,
                treble_db: 0,
            };
            let treble = Tone {
                bass_db: 0,
                treble_db: db,
            };
            let db = db as f32;
            assert!((gain(bass, 30.) - db).abs() < 0.5, "{}", gain(bass, 30.));
            assert!(gain(bass, 4_000.).abs() < 0.5);
            assert!(
                (gain(treble, 16_000.) - db).abs() < 0.5,
                "{}",
                gain(treble, 16_000.)
            );
            assert!(gain(treble, 200.).abs() < 0.5);
        }
        assert_eq!(gain(Tone::default(), 1_000.), 0.);
    }
}
