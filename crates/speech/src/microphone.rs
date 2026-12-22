use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, Sample, SampleFormat, SizedSample};

use crate::recording::Session;
use crate::resample::Resampler;
use crate::worker::Source;

const DENIED: &str = "Polar Code may not use the microphone. Allow it in System Settings, under Privacy & Security, Microphone. If you started it from a terminal, allow the terminal.";

struct Microphone {
    _stream: cpal::Stream,
    captured: Receiver<Vec<f32>>,
    resampler: Resampler,
    ended: bool,
}

pub(crate) fn open(session: &Session) -> Result<Option<Box<dyn Source>>> {
    if !allowed(session)? {
        return Ok(None);
    }
    let device = cpal::default_host()
        .default_input_device()
        .context("No microphone was found.")?;
    let config = device
        .default_input_config()
        .context("The microphone could not be used")?;
    let (stream, captured) = match config.sample_format() {
        SampleFormat::F32 => capture::<f32>(&device, config.into()),
        SampleFormat::I16 => capture::<i16>(&device, config.into()),
        SampleFormat::I32 => capture::<i32>(&device, config.into()),
        other => bail!("The microphone records in a format this app cannot read ({other})."),
    }
    .context("The microphone could not be used")?;
    stream
        .play()
        .context("The microphone could not be started")?;
    Ok(Some(Box::new(Microphone {
        _stream: stream,
        captured,
        resampler: Resampler::new(config.sample_rate()),
        ended: false,
    })))
}

fn capture<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
) -> Result<(cpal::Stream, Receiver<Vec<f32>>)>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));
    let (sender, captured) = mpsc::channel();
    let mut sender = Some(sender);
    let (stopped, stops) = mpsc::channel::<()>();
    let stream = device.build_input_stream(
        config,
        move |samples: &[T], _| {
            if stops.try_recv().is_ok() {
                sender = None;
            }
            if let Some(sender) = &sender {
                sender.send(mix_down(samples, channels)).ok();
            }
        },
        move |error| {
            if !matches!(
                error.kind(),
                ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied | ErrorKind::Xrun
            ) {
                stopped.send(()).ok();
            }
        },
        None,
    )?;
    Ok((stream, captured))
}

fn mix_down<T: Sample>(samples: &[T], channels: usize) -> Vec<f32>
where
    f32: FromSample<T>,
{
    samples
        .chunks_exact(channels)
        .map(|frame| {
            let sum: f32 = frame.iter().map(|sample| f32::from_sample(*sample)).sum();
            sum / channels as f32
        })
        .collect()
}

impl Source for Microphone {
    fn wait(&mut self, longest: Duration) -> Option<Vec<f32>> {
        if self.ended {
            return None;
        }
        match self.captured.recv_timeout(longest) {
            Ok(first) => {
                let mut samples = self.resampler.push(&first);
                while let Ok(more) = self.captured.try_recv() {
                    samples.extend(self.resampler.push(&more));
                }
                Some(samples)
            }
            Err(RecvTimeoutError::Timeout) => Some(Vec::new()),
            Err(RecvTimeoutError::Disconnected) => {
                self.ended = true;
                Some(self.resampler.finish())
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn allowed(session: &Session) -> Result<bool> {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};

    let audio = unsafe { AVMediaTypeAudio }.context("This Mac cannot record sound.")?;
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) } {
        AVAuthorizationStatus::Authorized => return Ok(true),
        AVAuthorizationStatus::NotDetermined => {}
        _ => bail!(DENIED),
    }
    let (sender, answer) = mpsc::channel();
    let answered = RcBlock::new(move |allowed: Bool| {
        sender.send(allowed.as_bool()).ok();
    });
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &answered) };
    loop {
        if session.cancelled() {
            return Ok(false);
        }
        match answer.recv_timeout(Duration::from_millis(50)) {
            Ok(true) => return Ok(true),
            Ok(false) | Err(RecvTimeoutError::Disconnected) => bail!(DENIED),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn allowed(_: &Session) -> Result<bool> {
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_are_averaged_into_one() {
        assert_eq!(mix_down(&[1.0_f32, 0.0, 0.5, 0.5], 2), [0.5, 0.5]);
        assert_eq!(mix_down(&[i16::MIN, 0], 1), [-1.0, 0.0]);
    }
}
