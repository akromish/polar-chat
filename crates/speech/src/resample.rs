use std::f64::consts::PI;

use crate::SAMPLE_RATE;

const ZERO_CROSSINGS: f64 = 16.;

pub struct Resampler {
    step: f64,
    cutoff: f64,
    reach: f64,
    position: f64,
    kept: Vec<f32>,
}

impl Resampler {
    pub fn new(input_rate: u32) -> Self {
        let step = f64::from(input_rate) / f64::from(SAMPLE_RATE);
        let cutoff = (1. / step).min(1.);
        let reach = ZERO_CROSSINGS / cutoff;
        Self {
            step,
            cutoff,
            reach,
            position: reach,
            kept: vec![0.; reach as usize],
        }
    }

    pub fn push(&mut self, input: &[f32]) -> Vec<f32> {
        if self.step == 1. {
            return input.to_vec();
        }
        self.kept.extend_from_slice(input);
        let mut output = Vec::with_capacity((input.len() as f64 / self.step) as usize + 1);
        while self.position + self.reach < self.kept.len() as f64 {
            output.push(self.sample());
            self.position += self.step;
        }
        let done = (self.position - self.reach).max(0.) as usize;
        self.kept.drain(..done);
        self.position -= done as f64;
        output
    }

    pub fn finish(&mut self) -> Vec<f32> {
        if self.step == 1. {
            return Vec::new();
        }
        self.push(&vec![0.; self.reach as usize])
    }

    fn sample(&self) -> f32 {
        let first = (self.position - self.reach).ceil() as usize;
        let last = (self.position + self.reach).floor() as usize;
        let mut sum = 0.;
        for index in first..=last {
            let distance = index as f64 - self.position;
            let window = 0.5 + 0.5 * (PI * distance / self.reach).cos();
            sum += f64::from(self.kept[index]) * sinc(distance * self.cutoff) * window;
        }
        (sum * self.cutoff) as f32
    }
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        return 1.;
    }
    (PI * x).sin() / (PI * x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frequency: f64, rate: u32, seconds: f64) -> Vec<f32> {
        (0..(f64::from(rate) * seconds) as usize)
            .map(|index| (2. * PI * frequency * index as f64 / f64::from(rate)).sin() as f32)
            .collect()
    }

    fn loudness(samples: &[f32]) -> f32 {
        let middle = &samples[samples.len() / 4..samples.len() * 3 / 4];
        (middle.iter().map(|sample| sample * sample).sum::<f32>() / middle.len() as f32).sqrt()
    }

    fn furthest(left: &[f32], right: &[f32]) -> f32 {
        left.iter()
            .zip(right)
            .map(|(left, right)| (left - right).abs())
            .fold(0., f32::max)
    }

    fn resample(input: &[f32], rate: u32, chunk: usize) -> Vec<f32> {
        let mut resampler = Resampler::new(rate);
        let mut output: Vec<f32> = input
            .chunks(chunk)
            .flat_map(|chunk| resampler.push(chunk))
            .collect();
        output.extend(resampler.finish());
        output
    }

    #[test]
    fn speech_frequencies_pass_and_ones_that_would_fold_back_do_not() {
        for rate in [24_000, 44_100, 48_000, 96_000] {
            let kept = resample(&tone(1_000., rate, 0.5), rate, 512);
            assert!((loudness(&kept) - 0.707).abs() < 0.01, "at {rate}");
            let folded = resample(&tone(11_000., rate, 0.5), rate, 512);
            assert!(loudness(&folded) < 0.02, "at {rate}");
        }
    }

    #[test]
    fn a_tone_keeps_its_shape_and_length_however_it_is_cut_up() {
        for rate in [8_000, 16_000, 44_100, 48_000] {
            let input = tone(440., rate, 0.5);
            let whole = resample(&input, rate, input.len());
            assert!(
                whole.len().abs_diff(8_000) <= 40,
                "{} at {rate}",
                whole.len()
            );
            for chunk in [1, 137, 480] {
                let pieces = resample(&input, rate, chunk);
                assert_eq!(pieces.len(), whole.len(), "at {rate}");
                assert!(furthest(&pieces, &whole) < 1e-5, "at {rate}");
            }
            let expected = tone(440., 16_000, 0.5);
            assert!(
                furthest(&whole[1_000..7_000], &expected[1_000..7_000]) < 0.02,
                "at {rate}"
            );
        }
    }
}
