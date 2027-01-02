use super::*;
use crate::media::notification_pcm;
use gstreamer_app::AppSink;
use std::f64::consts::TAU;

const MONITOR: &str = "audio/x-raw,format=F32LE ! appsink name=monitor sync=true async=false";

#[test]
fn microphone_notification_mix() -> Result<()> {
    let audio = new_audio();
    assert!(!audio.echo_enabled());
    let output = audio.build_playback(MONITOR)?;
    let mixer = output.by_name("mixer").unwrap();
    audio.set_volume(123, 50);
    let first = audio.participant(123)?;
    let gain = first.static_pad("src").unwrap().peer().unwrap();
    assert_eq!(gain.property::<f64>("volume"), 0.5);
    audio.set_echo(true);
    audio.set_volume(123, 0);
    let result = (|| -> Result<()> {
        for event in ["joined", "message", "left", "message"] {
            let (pcm, chat) = notification_pcm(event).unwrap();
            audio.play(pcm, chat)?;
        }
        ensure!(audio.participant(123)? == first && mixer.num_sink_pads() == 3);
        ensure!(gain.property::<f64>("volume") == 0.);
        let monitor = output
            .by_name("monitor")
            .unwrap()
            .downcast::<AppSink>()
            .unwrap();
        let mut audible = [false; 2];
        for i in 0..100 {
            let sample = monitor
                .try_pull_sample(ClockTime::SECOND)
                .context("Notification stalled")?;
            let pcm = sample.buffer().unwrap().map_readable()?;
            audible[i / 50] |= pcm
                .as_chunks::<4>()
                .0
                .iter()
                .any(|b| f32::from_le_bytes(*b).abs() > 0.01);
        }
        ensure!(audible == [true, true], "Lost queued notifications");
        audio.set_volume(123, 300);
        ensure!(gain.property::<f64>("volume") == 3.);
        Ok(())
    })();
    output.set_state(gst::State::Null)?;
    result
}

fn message_and_speech() -> Vec<u8> {
    let mut clip = notification_pcm("message").unwrap().0.to_vec();
    clip.resize(44100 * 4, 0);
    // Voiced syllables with changing pitch, a pause and another phrase.
    let mut phase = 0.0;
    for i in 0..44100 * 4 {
        let t = f64::from(i) / 44100.0;
        phase += TAU * (140.0 + 34.0 * (5.0 * t).sin()) / 44100.0;
        let envelope = if (2.0..2.6).contains(&t) {
            0.0
        } else {
            (t * 15.0).sin().abs()
        };
        let voiced = phase.sin() + (phase * 3.0).sin() + 0.5 * (phase * 8.0).sin();
        let sample = (envelope * voiced * 8000.0) as i16;
        clip.extend_from_slice(&sample.to_le_bytes());
        clip.extend_from_slice(&sample.to_le_bytes());
    }
    clip
}

fn empty_room(audio: &CallAudio, mic: &gst::Bin, output: &gst::Bin, lag: usize) -> Result<()> {
    let monitor = output
        .by_name("monitor")
        .unwrap()
        .downcast::<AppSink>()
        .unwrap();
    let input = mic.by_name("mic").unwrap().downcast::<AppSrc>().unwrap();
    let sent = mic
        .by_name("capture")
        .unwrap()
        .downcast::<AppSink>()
        .unwrap();
    mic.set_state(gst::State::Playing)?;
    audio.play(&message_and_speech(), true)?;
    let mut speaker = vec![0_f32; lag + 1200];
    let mut reflections = [1357, 1733, 2241, 2879].map(|n| vec![0_f32; n]);
    let mut bass = 0.;
    let (mut dry, mut wet, mut tone) = (0., 0., 0.);
    for frame in 0..500 + lag / 480 {
        let t = frame as i32 - (lag / 480) as i32;
        let speaking = (325..355).contains(&t) || t >= 460;
        let sample = monitor
            .try_pull_sample(ClockTime::SECOND)
            .context("No speaker output")?;
        let rendered = sample.buffer().unwrap().map_readable()?;
        assert_eq!(rendered.len(), 960 * 4);
        let mut block = Vec::with_capacity(480 * 4);
        for (i, pair) in rendered.as_chunks::<8>().0.iter().enumerate() {
            let left = f32::from_le_bytes(pair[..4].try_into().unwrap());
            let right = f32::from_le_bytes(pair[4..].try_into().unwrap());
            let j = speaker.len() - lag;
            speaker.push(0.25 * (left + right));
            // Bare walls, four decaying paths and reduced low end on the mic.
            let mut sound = speaker[j] + 0.62 * speaker[j - 249] - 0.52 * speaker[j - 551]
                + 0.46 * speaker[j - 735];
            for path in &mut reflections {
                let index = j % path.len();
                sound += 0.3 * path[index];
                path[index] = speaker[j] - 0.78 * path[index];
            }
            bass += 0.04 * (sound - bass);
            let echo = sound - bass;
            let local = if speaking {
                0.125 * (i as f64 * TAU / 60.).sin() as f32
            } else {
                0.
            };
            dry += (f64::from(echo) * 0.8 * 32768.).powi(2);
            block.extend_from_slice(&(echo + local).to_le_bytes());
        }
        let mut buffer = gst::Buffer::from_mut_slice(block);
        let data = buffer.get_mut().unwrap();
        data.set_pts(ClockTime::from_mseconds(frame as u64 * 10));
        data.set_duration(ClockTime::from_mseconds(10));
        input.push_buffer(buffer)?;
        let sample = sent
            .try_pull_sample(ClockTime::SECOND)
            .context("No microphone output")?;
        let captured = sample.buffer().unwrap().map_readable()?;
        let (mut x, mut y) = (0., 0.);
        for (i, p) in captured.chunks_exact(captured.len() / 480).enumerate() {
            let v = f64::from(i16::from_le_bytes([p[0], p[1]]));
            wet += v * v;
            if speaking {
                let (s, c) = (i as f64 * TAU / 60.).sin_cos();
                x += s * v;
                y += c * v;
            }
        }
        if speaking {
            tone += x.hypot(y) * 2_f64.sqrt() / 480.;
        }
        if t == 354 || t == 499 {
            let local = tone / if t == 354 { 30. } else { 40. };
            eprintln!("AEC empty room local speech t={t}0 ms rms={local:.0}");
            ensure!(local > 1000., "Local reply lost at {t}0 ms");
            tone = 0.;
        }
        let phase = match t {
            99 => "message",
            299 => "speech",
            324 => "decay",
            459 => "resumed speech",
            359 => {
                dry = 0.;
                wet = 0.;
                continue;
            }
            _ => continue,
        };
        let reduction = 10. * (dry / wet.max(1.)).log10();
        eprintln!(
            "AEC empty room delay={:.1} ms {phase} reduction={reduction:.1} dB",
            lag as f64 / 48.
        );
        ensure!(dry > 480e6, "Missing signal for {phase}");
        ensure!(
            reduction >= if t == 324 { 10. } else { 20. },
            "Echo leaked during {phase}"
        );
        dry = 0.;
        wet = 0.;
    }
    Ok(())
}

#[test]
#[ignore = "requires webrtcdsp and webrtcechoprobe"]
fn microphone_empty_room() -> Result<()> {
    for (stereo, lag) in [(false, 2619), (true, 48217)] {
        let audio = new_audio();
        audio.set_echo(true);
        let output = audio.build_playback(MONITOR)?;
        let mic = audio.build_microphone(
            "appsrc name=mic is-live=true format=time \
             caps=audio/x-raw,format=F32LE,channels=1,layout=interleaved,rate=48000",
            stereo,
            false,
            true,
        )?;
        let result = empty_room(&audio, &mic, &output, lag);
        output.set_state(gst::State::Null)?;
        mic.set_state(gst::State::Null)?;
        result?;
    }
    Ok(())
}
