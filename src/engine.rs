//! Copies whatever the main output plays to the other chosen outputs, each with its own delay.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel},
    },
    thread,
    time::{Duration, Instant},
};

use windows::Win32::{
    Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_UNSUPPORTED_FORMAT,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
        IAudioRenderClient, WAVEFORMATEX,
    },
    System::{
        Com::{CLSCTX_ALL, CoTaskMemFree},
        Threading::AvSetMmThreadCharacteristicsW,
    },
};
use windows_core::{Result, w};

use crate::{
    devices,
    sync::{History, Tap},
    tone::{Filter, Tone},
};

const MS: i64 = 10_000; // WASAPI counts time in 100 ns units
/// How much sound is kept queued in each device: enough to survive a late wake-up.
const FILL_MS: u64 = 30;
/// The shortest possible delay: the queue plus one 10 ms packet.
const MIN_DELAY_MS: u64 = FILL_MS + 10;
/// With nothing playing, let go of the outputs so the PC and the headphones can sleep.
const IDLE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub id: String,
    pub delay_ms: u32,
    pub tone: Tone,
}

/// Why an output is not playing, by device id.
pub type Failures = Arc<Mutex<HashMap<String, String>>>;

pub fn start() -> (Sender<Vec<Output>>, Failures) {
    let (tx, rx) = channel();
    let failures = Failures::default();
    let shared = failures.clone();
    thread::spawn(move || run(rx, shared));
    (tx, failures)
}

fn run(rx: Receiver<Vec<Output>>, failures: Failures) {
    let mut task = 0;
    // Best effort: without it the sound still plays, with less protection under heavy load.
    let _ = unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut task) };
    let mut wanted = Vec::new();
    loop {
        if wanted.is_empty() {
            failures.lock().unwrap().clear();
            match rx.recv() {
                Ok(outputs) => wanted = outputs,
                Err(_) => return,
            }
            continue;
        }
        // An error here means the main output went away; Windows picks a new one shortly.
        if mirror(&rx, &mut wanted, &failures).is_err() {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(outputs) => wanted = outputs,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

struct MixFormat(*mut WAVEFORMATEX);
impl Drop for MixFormat {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0 as _)) }
    }
}

struct Live {
    id: String,
    client: IAudioClient,
    render: IAudioRenderClient,
    tap: Tap,
    filter: Filter,
}

impl Live {
    fn open(id: &str, format: &MixFormat, tap: Tap, filter: Filter) -> Result<Self> {
        unsafe {
            let client: IAudioClient = devices::find(id)?.Activate(CLSCTX_ALL, None)?;
            let convert =
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                convert,
                100 * MS,
                0,
                format.0,
                None,
            )?;
            let render = client.GetService()?;
            Ok(Self {
                id: id.into(),
                client,
                render,
                tap,
                filter,
            })
        }
    }

    fn write(&mut self, history: &History, rate: u64, out: &mut Vec<f32>) -> Result<()> {
        unsafe {
            let queued = self.client.GetCurrentPadding()? as u64;
            let fill = FILL_MS * rate / 1000;
            self.tap.next(history, queued, fill, rate, out);
            self.filter.process(out);
            if !out.is_empty() {
                let frames = (out.len() / history.channels) as u32;
                let data = self.render.GetBuffer(frames)? as *mut f32;
                std::ptr::copy_nonoverlapping(out.as_ptr(), data, out.len());
                self.render.ReleaseBuffer(frames, 0)?;
            }
            Ok(())
        }
    }

    fn pause(&self) -> Result<()> {
        unsafe {
            self.client.Stop()?;
            self.client.Reset()
        }
    }
}

fn explain(error: &windows_core::Error) -> String {
    if error.code() == AUDCLNT_E_DEVICE_IN_USE {
        "Another app is using this device exclusively.".into()
    } else {
        "Couldn’t play on this device. Trying again.".into()
    }
}

/// Runs until nothing is wanted or the main output changes (`Ok`), or the main output fails.
fn mirror(rx: &Receiver<Vec<Output>>, wanted: &mut Vec<Output>, failures: &Failures) -> Result<()> {
    unsafe {
        let source = devices::main_output()?;
        let source_id = devices::id(&source)?;
        let input: IAudioClient = source.Activate(CLSCTX_ALL, None)?;
        let format = MixFormat(input.GetMixFormat()?);
        // Windows mixes shared sound as 32-bit floats, and the copying relies on it.
        if (*format.0).wBitsPerSample != 32 {
            return Err(AUDCLNT_E_UNSUPPORTED_FORMAT.into());
        }
        let (rate, channels) = (
            (*format.0).nSamplesPerSec as u64,
            (*format.0).nChannels as usize,
        );
        input.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            200 * MS,
            0,
            format.0,
            None,
        )?;
        let capture: IAudioCaptureClient = input.GetService()?;
        input.Start()?;

        let mut history = History::new(rate * 2, channels);
        let mut out = Vec::new();
        let mut live: Vec<Live> = Vec::new();
        let mut playing = false;
        let mut changed = true;
        let now = Instant::now();
        let (mut last_packet, mut last_sound, mut last_check) = (now, now, now);

        loop {
            loop {
                match rx.try_recv() {
                    Ok(outputs) => (*wanted, changed) = (outputs, true),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => wanted.clear(),
                }
                if wanted.is_empty() {
                    return Ok(());
                }
            }
            if last_check.elapsed() > Duration::from_secs(1) {
                last_check = Instant::now();
                if devices::id(&devices::main_output()?)? != source_id {
                    return Ok(());
                }
                changed = true; // also retries outputs that failed
            }
            if changed {
                changed = false;
                live.retain(|l| wanted.iter().any(|w| w.id == l.id));
                failures
                    .lock()
                    .unwrap()
                    .retain(|id, _| wanted.iter().any(|w| w.id == *id));
                for output in wanted.iter().filter(|w| w.id != source_id) {
                    let target = (output.delay_ms as u64).max(MIN_DELAY_MS) * rate / 1000;
                    if let Some(l) = live.iter_mut().find(|l| l.id == output.id) {
                        l.tap.set_target(target);
                        l.filter.set(output.tone);
                        continue;
                    }
                    let tap = Tap::new(target, history.written);
                    let filter = Filter::new(output.tone, rate, channels);
                    let opened = Live::open(&output.id, &format, tap, filter).and_then(|l| {
                        if playing {
                            l.client.Start()?;
                        }
                        Ok(l)
                    });
                    let mut failures = failures.lock().unwrap();
                    match opened {
                        Ok(l) => {
                            failures.remove(&output.id);
                            live.push(l);
                        }
                        Err(e) => {
                            failures.insert(output.id.clone(), explain(&e));
                        }
                    }
                }
            }

            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                last_packet = Instant::now();
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    history.push_silence(frames as u64);
                } else {
                    let samples =
                        std::slice::from_raw_parts(data as *const f32, frames as usize * channels);
                    history.push(samples);
                    last_sound = last_packet;
                }
                capture.ReleaseBuffer(frames)?;
            }
            // Windows sends nothing at all while no app plays, so keep time with silence. Bluetooth
            // outputs also stall for up to a quarter second mid-song; that is not silence.
            let gap = last_packet.elapsed();
            if gap > Duration::from_millis(300) {
                history.push_silence((gap.as_secs_f64() * rate as f64) as u64);
                last_packet = Instant::now();
            }

            let active = last_sound.elapsed() < IDLE;
            let switch = active != playing;
            playing = active;
            live.retain_mut(|l| {
                let step = match (playing, switch) {
                    (true, true) => l.client.Start(),
                    (false, true) => l.pause(),
                    _ => Ok(()),
                };
                let step = step.and_then(|_| {
                    if playing {
                        return l.write(&history, rate, &mut out);
                    }
                    l.tap.restart(history.written);
                    Ok(())
                });
                if let Err(e) = &step {
                    failures.lock().unwrap().insert(l.id.clone(), explain(e));
                }
                step.is_ok()
            });
            thread::sleep(Duration::from_millis(if playing { 5 } else { 20 }));
        }
    }
}
