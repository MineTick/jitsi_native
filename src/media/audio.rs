use super::ffi::GstElement;
use crate::echo::{Capture, Render};
use anyhow::{anyhow, ensure, Context, Result};
use gst::glib::translate::IntoGlibPtr;
use gst::prelude::*;
use gst::{ClockTime, PadProbeReturn as Probe, PadProbeType as Tap};
use gstreamer as gst;
use gstreamer_app::AppSrc;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[cfg(test)]
mod tests;

pub struct CallAudio {
    render: Arc<Mutex<Option<Render>>>,
    output: OnceLock<gst::Bin>,
    levels: Mutex<HashMap<u32, f64>>,
    chime_end: Mutex<[ClockTime; 2]>,
}

pub fn new_audio() -> Box<CallAudio> {
    Box::new(CallAudio {
        render: Arc::default(),
        output: OnceLock::new(),
        levels: Mutex::default(),
        chime_end: Mutex::new([ClockTime::ZERO; 2]),
    })
}

// Transfer one owned reference to the native media pipeline.
fn into_element(element: impl IsA<gst::Element>) -> *mut GstElement {
    let ptr: *mut gst::ffi::GstElement = element.upcast::<gst::Element>().into_glib_ptr();
    ptr.cast()
}

fn pipeline(description: &str) -> Result<gst::Bin> {
    gst::init()?;
    gst::parse::launch(description)?
        .downcast()
        .map_err(|_| anyhow!("Expected a GStreamer pipeline"))
}

fn pad(bin: &gst::Bin, name: &str, direction: &str) -> Result<gst::Pad> {
    bin.by_name(name)
        .and_then(|element| element.static_pad(direction))
        .with_context(|| format!("Missing {name}.{direction}"))
}

fn process_block(
    buffer: &mut gst::Buffer,
    channels: usize,
    process: impl FnOnce(&mut [i16]),
) -> Option<()> {
    let mut map = buffer.make_mut().map_writable().ok()?;
    let mut pcm = [0; 960];
    let samples = &mut pcm[..480 * channels];
    if map.len() != samples.len() * 2 {
        return None;
    }
    let bytes = map.as_chunks_mut::<2>().0;
    for (sample, data) in samples.iter_mut().zip(bytes.iter()) {
        *sample = i16::from_le_bytes(*data);
    }
    process(samples);
    for (data, sample) in bytes.iter_mut().zip(samples) {
        *data = sample.to_le_bytes();
    }
    Some(())
}

impl CallAudio {
    pub fn set_echo(&self, enabled: bool) {
        *self.render.lock().unwrap() = enabled.then(Render::new);
    }

    pub fn echo_enabled(&self) -> bool {
        self.render.lock().unwrap().is_some()
    }

    pub fn playback(&self, sink: &str) -> Result<*mut GstElement> {
        Ok(into_element(self.build_playback(sink)?))
    }

    fn build_playback(&self, sink: &str) -> Result<gst::Bin> {
        let output = pipeline(&format!(
            "audiomixer name=mixer force-live=true start-time-selection=first \
             ignore-inactive-pads=true latency=80000000 output-buffer-duration=10000000 \
             alignment-threshold=80000000 ! \
             audio/x-raw,format=F32LE,channels=2,rate=48000,layout=interleaved ! \
             audioconvert dithering=none ! audioresample quality=10 ! {sink}"
        ))?;
        // The mixer can outlive several successive microphone pipelines.
        let render = self.render.clone();
        pad(&output, "mixer", "src")?
            .add_probe(Tap::BUFFER, move |_, info| {
                let mut state = render.lock().unwrap();
                if let (Some(render), Some(buffer)) = (state.as_mut(), info.buffer()) {
                    let mut block = [0; 960];
                    if !buffer.flags().contains(gst::BufferFlags::GAP) {
                        let Ok(map) = buffer.map_readable() else {
                            return Probe::Ok;
                        };
                        if map.len() != 4 * block.len() {
                            return Probe::Ok;
                        }
                        for (dst, src) in block.iter_mut().zip(map.as_chunks::<4>().0) {
                            *dst = (f32::from_le_bytes(*src) * 32768.) as i16;
                        }
                    }
                    render.record(block);
                }
                Probe::Ok
            })
            .context("Cannot monitor speaker audio")?;
        self.output
            .set(output.clone())
            .map_err(|_| anyhow!("Duplicate playback pipeline"))?;
        Ok(output)
    }

    pub fn microphone(
        &self,
        input: &str,
        stereo: bool,
        noise: bool,
        trace: bool,
    ) -> Result<*mut GstElement> {
        Ok(into_element(
            self.build_microphone(input, stereo, noise, trace)?,
        ))
    }

    fn build_microphone(
        &self,
        input: &str,
        stereo: bool,
        noise: bool,
        trace: bool,
    ) -> Result<gst::Bin> {
        let channels = if stereo { 2 } else { 1 };
        // Leave about 2 dB of headroom for peaks introduced by Opus.
        let mut description = format!(
            "{input} ! audioconvert ! audioresample quality=10 ! \
             audio/x-raw,format=F32LE,channels={channels},rate=48000 ! \
             volume volume=0.8 ! audioconvert ! \
             audio/x-raw,format=S16LE,channels={channels},rate=48000,layout=interleaved"
        );
        let echo = self.echo_enabled();
        // Probe names share one registry across all concurrent calls.
        static NEXT_PROBE: AtomicU64 = AtomicU64::new(0);
        let probe = format!("echo-{}", NEXT_PROBE.fetch_add(1, Ordering::Relaxed));
        if echo {
            description += &format!(
                " ! audiobuffersplit output-buffer-duration=1/100 strict-buffer-size=true \
                 ! tee name=blocks blocks. ! webrtcechoprobe name={probe} \
                 ! fakesink sync=false async=false blocks. ! webrtcdsp echo-cancel=true probe={probe}"
            );
        } else if noise {
            description += " ! webrtcdsp echo-cancel=false";
        }
        if echo || noise {
            description += &format!(
                " gain-control=false noise-suppression={noise} noise-suppression-level=moderate"
            );
        }
        description +=
            " ! appsink name=capture sync=false enable-last-sample=false emit-signals=true";
        let mic = pipeline(&description)?;
        if !echo {
            return Ok(mic);
        }
        // The two branches run synchronously in tee request order on the capture clock.
        let capture = Arc::new(Mutex::new(Capture::new(trace)));
        let reference = capture.clone();
        let render = self.render.clone();
        pad(&mic, &probe, "sink")?
            .add_probe(Tap::BUFFER | Tap::QUERY_UPSTREAM, move |_, info| {
                if let Some(query) = info.query_mut() {
                    if let gst::QueryViewMut::Latency(latency) = query.view_mut() {
                        latency.set(false, ClockTime::ZERO, None);
                        return Probe::Handled;
                    }
                    return Probe::Ok;
                }
                let Some(buffer) = info.buffer_mut() else {
                    return Probe::Ok;
                };
                let discont = buffer.flags().contains(gst::BufferFlags::DISCONT);
                buffer.make_mut().unset_flags(gst::BufferFlags::GAP);
                let result = process_block(buffer, channels, |samples| {
                    let output = reference
                        .lock()
                        .unwrap()
                        .reference(&render, samples, discont);
                    if stereo {
                        samples.copy_from_slice(&output);
                    } else {
                        for (dst, [left, right]) in
                            samples.iter_mut().zip(output.as_chunks::<2>().0)
                        {
                            *dst = ((i32::from(*left) + i32::from(*right)) / 2) as i16;
                        }
                    }
                });
                if result.is_some() {
                    Probe::Ok
                } else {
                    Probe::Drop
                }
            })
            .context("Cannot connect WebRTC echo reference")?;
        pad(&mic, "capture", "sink")?
            .add_probe(Tap::BUFFER, move |_, info| {
                if let Some(buffer) = info.buffer_mut() {
                    process_block(buffer, channels, |samples| {
                        capture.lock().unwrap().suppress(samples)
                    });
                }
                Probe::Ok
            })
            .context("Cannot filter microphone audio")?;
        Ok(mic)
    }

    fn connect_input(&self, source: &gst::Element, level: f64) -> Result<()> {
        let output = self.output.get().context("No playback pipeline")?;
        let mixer = output.by_name("mixer").context("Missing speaker mixer")?;
        let pad = source.static_pad("src").context("Missing audio output")?;
        let gain = mixer
            .request_pad_simple("sink_%u")
            .context("Missing mixer input")?;
        gain.set_property("volume", level);
        if let Err(e) = output
            .add(source)
            .and_then(|_| {
                pad.link(&gain)
                    .map_err(|_| gst::glib::bool_error!("Cannot link mixer input"))
            })
            .and_then(|_| source.sync_state_with_parent())
        {
            mixer.release_request_pad(&gain);
            let _ = source.set_state(gst::State::Null);
            let _ = output.remove(source);
            return Err(e.into());
        }
        Ok(())
    }

    pub fn set_volume(&self, ssrc: u32, percent: u32) {
        let level = f64::from(percent.min(super::MAX_GAIN_PERCENT)) / 100.;
        self.levels.lock().unwrap().insert(ssrc, level);
        if let Some(gain) = self
            .output
            .get()
            .and_then(|output| output.by_name(&format!("pcm-{ssrc}")))
            .and_then(|src| src.static_pad("src"))
            .and_then(|pad| pad.peer())
        {
            gain.set_property("volume", level);
        }
    }

    pub fn attach(&self, ssrc: u32) -> Result<*mut GstElement> {
        Ok(into_element(self.participant(ssrc)?))
    }

    fn participant(&self, ssrc: u32) -> Result<gst::Element> {
        let output = self.output.get().context("No playback pipeline")?;
        let name = format!("pcm-{ssrc}");
        if ssrc != 0 {
            if let Some(source) = output.by_name(&name) {
                return Ok(source);
            }
        }
        // Bound bursts by 320 ms of stereo PCM, even for equal timestamps.
        let source = gst::parse::launch(
            "appsrc is-live=true do-timestamp=true format=time max-bytes=61440 leaky-type=downstream \
             caps=audio/x-raw,format=S16LE,channels=2,rate=48000,layout=interleaved",
        )?;
        if ssrc != 0 {
            source.set_property("name", &name);
        }
        let level = self
            .levels
            .lock()
            .unwrap()
            .get(&ssrc)
            .copied()
            .unwrap_or(1.);
        self.connect_input(&source, level)?;
        Ok(source)
    }

    pub fn reset_chimes(&self) {
        *self.chime_end.lock().unwrap() = [ClockTime::ZERO; 2];
    }

    pub fn play(&self, pcm: &[u8], chat: bool) -> Result<()> {
        let output = self.output.get().context("No playback pipeline")?;
        let name = if chat { "messageChime" } else { "roomChime" };
        let channels = if chat { 2 } else { 1 };
        ensure!(
            !pcm.is_empty() && pcm.len().is_multiple_of(2 * channels),
            "Invalid notification PCM"
        );
        let source = if let Some(src) = output.by_name(name) {
            src
        } else {
            // Use separate queues upstream of the echo tap, independent of participant gain.
            let description = format!(
                "appsrc is-live=true format=time name={name} \
                 caps=audio/x-raw,format=S16LE,layout=interleaved,rate=44100,channels={channels} \
                 ! audioresample ! audioconvert ! capsfilter \
                 caps=audio/x-raw,format=S16LE,channels=2,rate=48000,layout=interleaved"
            );
            let branch = gst::parse::bin_from_description(&description, true)?;
            let src = branch
                .by_name(name)
                .context("Missing notification source")?;
            self.connect_input(branch.upcast_ref(), 1.)?;
            src
        };
        let source = source
            .downcast::<AppSrc>()
            .map_err(|_| anyhow!("Invalid notification source"))?;
        output.set_state(gst::State::Playing)?;
        let now = source.current_running_time().unwrap_or(ClockTime::ZERO);
        let duration =
            ClockTime::from_nseconds((pcm.len() / (2 * channels)) as u64 * 1_000_000_000 / 44100);
        let end = &mut self.chime_end.lock().unwrap()[usize::from(chat)];
        ensure!(*end <= now + duration * 8, "Очередь уведомлений заполнена");
        let pts = now.max(*end);
        let mut buffer = gst::Buffer::from_slice(pcm.to_vec());
        let data = buffer.get_mut().unwrap();
        data.set_pts(pts);
        data.set_duration(duration);
        source.push_buffer(buffer)?;
        *end = pts + duration;
        Ok(())
    }
}
