//! Acoustic echo control on the microphone clock. All blocks are 10 ms at 48 kHz.
use std::array;
use std::f32::consts::TAU;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const BINS: usize = 40;
const WINDOW: usize = 20 * BINS;
const MAX_DELAY_BLOCKS: usize = 180;
const MAX_LAG: usize = MAX_DELAY_BLOCKS * BINS;
const BACKLOG: usize = 20;
const HISTORY: usize = (MAX_LAG + WINDOW) / BINS + BACKLOG;
const OUTPUT_TIMEOUT: Duration = Duration::from_millis(200);
const ROOM_HOLD: u8 = 120;
const REPLY_GRACE: u8 = 6;
type Stereo = [i16; 960];
type Bands = [f32; BINS + 1];

// Average before decimation, then emphasize transitions over repeated pitches.
fn signature(samples: &[i16], mean: &mut f32) -> [f32; BINS] {
    let width = samples.len() / BINS;
    let mut chunks = samples.chunks_exact(width);
    array::from_fn(|_| {
        let sum: i32 = chunks.next().unwrap().iter().map(|&v| i32::from(v)).sum();
        let value = sum as f32 / width as f32 - *mean;
        *mean += value * 0.95;
        value
    })
}

pub struct Render {
    pcm: Vec<Stereo>,
    keys: Vec<[f32; BINS]>,
    mean: f32,
    written: i64,
    silent_blocks: usize,
    last: Instant,
}

impl Render {
    pub fn new() -> Self {
        Self {
            pcm: vec![[0; 960]; HISTORY],
            keys: vec![[0.; BINS]; HISTORY],
            mean: 0.,
            written: 0,
            silent_blocks: usize::MAX,
            last: Instant::now(),
        }
    }

    pub fn record(&mut self, block: Stereo) {
        // Old echoes can still arrive after the live output timeout
        if self.last.elapsed() >= Duration::from_millis(MAX_DELAY_BLOCKS as u64 * 10) {
            self.written = 0;
            self.silent_blocks = usize::MAX;
            self.keys.fill([0.; BINS]);
            self.mean = 0.;
        }
        let i = self.written as usize % HISTORY;
        self.keys[i] = signature(&block, &mut self.mean);
        self.silent_blocks = if block.iter().any(|&v| v.unsigned_abs() > 16) {
            0
        } else {
            self.silent_blocks.saturating_add(1)
        };
        self.pcm[i] = block;
        self.written += 1;
        self.last = Instant::now();
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn energy(samples: &[i16]) -> f32 {
    samples.iter().map(|&v| f32::from(v).powi(2)).sum()
}

#[derive(Default)]
struct Match {
    lag: Option<usize>,
    score: f32,
    sustained: Option<usize>,
}

struct Room {
    path: Option<usize>,
    remaining: u8,
    coupling: f32,
    clarity: f32,
    early: Bands,
    tail: Bands,
    speech: u8,
    input_energy: f32,
    lost: u8,
}

impl Room {
    fn new() -> Self {
        Self {
            path: None,
            remaining: 0,
            coupling: 0.,
            clarity: 0.,
            early: [0.; BINS + 1],
            tail: [0.; BINS + 1],
            speech: 0,
            input_energy: 0.,
            lost: 0,
        }
    }

    // Goertzel power of a Hann-windowed 20 ms block, in 50 Hz bands.
    fn spectrum(samples: &[f32]) -> Bands {
        const N: usize = 2 * BINS;
        let block: [f32; N] =
            array::from_fn(|i| samples[i] * (0.5 - 0.5 * (TAU * i as f32 / (N - 1) as f32).cos()));
        array::from_fn(|k| {
            let coeff = 2. * (TAU * k as f32 / N as f32).cos();
            let (mut a, mut b) = (0., 0.);
            for x in block {
                (a, b) = (x + coeff * a - b, a);
            }
            (a * a + b * b - coeff * a * b).max(0.)
        })
    }

    // A strong direct match can move immediately. A quiet reflection must
    // persist at the same lag before it may change WebRTC's reference.
    fn learn(&mut self, lag: usize, direct: bool, mic: &[f32], history: &[f32]) {
        let distance = self.path.map_or(usize::MAX, |p| p.abs_diff(lag));
        if distance >= 2 * BINS {
            if self.remaining > 0 && !direct {
                return;
            }
            *self = Self::new();
            self.path = Some(lag);
        } else if (direct && self.clarity >= 0.65) || distance < BINS / 4 {
            self.path = Some(lag);
        }
        let end = history.len() - self.path.unwrap();
        let speaker = &history[end - WINDOW..end];
        let (a, b) = (dot(mic, mic), dot(speaker, speaker));
        if b <= 1_000_000. || a >= 2. * b || a == 0. {
            return;
        }
        let ratio = a / b;
        let strength = dot(mic, speaker).powi(2) / (a * b);
        if self.coupling == 0. {
            // Similar pitches need stronger evidence at comparable volumes.
            if strength < 0.04 || (ratio > 0.75 && strength < 0.25) {
                return;
            }
            self.coupling = ratio;
            self.clarity = strength;
        } else if self.speech == 0 || direct {
            let bounded = ratio.clamp(0.25 * self.coupling, 2. * self.coupling);
            self.coupling += 0.06 * (bounded - self.coupling);
            self.clarity += 0.06 * (strength - self.clarity);
        }
        // Keep the acoustic path through pauses between phrases.
        self.remaining = ROOM_HOLD;
    }

    fn residual(
        &mut self,
        mic: &[f32],
        history: &[f32],
        lag: Option<usize>,
        direct: bool,
        target: f32,
    ) -> f32 {
        let Some(path) = self.path.filter(|_| self.remaining > 0) else {
            return target;
        };
        // A phrase can reach the mic before its strongest reflection
        let nearby = lag.filter(|lag| lag.abs_diff(path) < 2 * BINS);
        let end = history.len() - nearby.unwrap_or(path);
        let mut dry = Self::spectrum(&history[end - 2 * BINS..end]);
        let wet = Self::spectrum(&mic[WINDOW - 2 * BINS..]);
        // Keep separate envelopes for the first reflections and the diffuse tail.
        for (i, power) in dry.iter_mut().enumerate() {
            self.early[i] = 0.65 * self.early[i] + 0.35 * *power;
            self.tail[i] = 0.90 * self.tail[i] + 0.10 * self.early[i];
            *power = 0.30 * *power + 0.37 * self.early[i] + 0.33 * self.tail[i];
        }
        let total: f32 = wet.iter().sum();
        let rendered: f32 = dry.iter().sum();
        if rendered < 200_000. || total < 10_000. {
            self.speech = 0;
            return target;
        }
        let mut excess = 0.;
        let mut peak = 0_f32;
        for i in 0..=BINS {
            let mut expected = dry[i];
            if i > 0 {
                expected += 0.35 * dry[i - 1];
            }
            if i < BINS {
                expected += 0.35 * dry[i + 1];
            }
            expected *= self.coupling;
            excess += (wet[i] - 5. * expected - 12_000.).max(0.);
            peak = peak.max(wet[i] - 13. * expected - 48_000.);
        }
        // Keep a reply through short gaps between voiced syllables.
        let novel = excess / total;
        if nearby.is_some() && novel < 0.09 && total < 3. * rendered * self.coupling {
            self.speech = 0;
        } else if novel > 0.45 || peak > total * 0.21 {
            self.speech = 20;
        } else if novel < 0.02 && total < rendered * self.coupling {
            self.speech = self.speech.saturating_sub(3);
        }
        if (self.speech > 0 || total > rendered * self.coupling * 5.) && !direct {
            1.
        } else if self.clarity < 0.65 || nearby.is_some() {
            target.min(((novel - 0.09) * 7.).clamp(0.03, 1.))
        } else {
            target
        }
    }
}

#[derive(Default)]
struct Trace {
    blocks: u64,
    skipped: i64,
    repeated: i64,
    missing: u64,
}

pub struct Capture {
    cursor: i64,
    late: usize,
    delay: usize,
    mean: f32,
    mic: [f32; WINDOW],
    search: Vec<f32>,
    coherence: Vec<f32>,
    candidate: Option<usize>,
    room: Room,
    gain: f32,
    target: f32,
    trace: Option<Trace>,
}

impl Capture {
    pub fn new(trace: bool) -> Self {
        Self {
            cursor: -1,
            late: 0,
            delay: 0,
            mean: 0.,
            mic: [0.; WINDOW],
            search: vec![0.; HISTORY * BINS],
            coherence: vec![0.; MAX_LAG + 1],
            candidate: None,
            room: Room::new(),
            gain: 1.,
            target: 1.,
            trace: trace.then(Trace::default),
        }
    }

    // Track signed correlation as well as the strongest short match. Wall
    // reflections weaken individual peaks but keep a consistent delay.
    fn find(&mut self, n: usize, threshold: f32) -> Match {
        let track = n == 2 * BINS;
        let mut best = Match {
            score: threshold,
            ..Default::default()
        };
        let mic = &self.mic[WINDOW - n..];
        let energy = dot(mic, mic);
        let floor = (16 * 16 * n) as f32;
        if energy < floor {
            if track {
                self.coherence.fill(0.);
            }
            return best;
        }
        let mut strength = 0.27;
        let mut power: f64 = self.search[self.search.len() - n..]
            .iter()
            .map(|v| f64::from(v * v))
            .sum();
        for (lag, value) in self.coherence.iter_mut().enumerate() {
            let p = &self.search[self.search.len() - n - lag..];
            if lag > 0 {
                power += f64::from(p[0] * p[0]) - f64::from(p[n] * p[n]);
            }
            if power < floor as f64 || energy > 4. * power as f32 {
                if track {
                    *value *= 0.9;
                }
                continue;
            }
            let corr = dot(mic, &p[..n]) / (energy * power as f32).sqrt();
            if track {
                *value += 0.12 * (corr - *value);
                let close = self.room.remaining > 0
                    && self.room.path.is_some_and(|p| lag.abs_diff(p) < 2 * BINS);
                let score = value.abs() * if close { 1.4 } else { 1. };
                if score > strength {
                    strength = score;
                    best.sustained = Some(lag);
                }
            }
            if corr * corr > best.score {
                best.score = corr * corr;
                best.lag = Some(lag);
            }
        }
        best
    }

    fn align(&mut self) {
        let best = self.find(2 * BINS, 0.36);
        let mut direct = false;
        if let Some(lag) = best.lag {
            let end = self.search.len() - lag;
            let p = &self.search[end - WINDOW..end];
            let stable = dot(&self.mic, p).powi(2) > 0.4 * dot(&self.mic, &self.mic) * dot(p, p);
            let consecutive = self.candidate.is_some_and(|v| v.abs_diff(lag) <= 2);
            direct = stable && consecutive && (best.score > 0.82 || self.room.remaining == 0);
            if stable || (consecutive && self.gain < 0.1) {
                self.target = ((0.7 - best.score) * 5.).clamp(0.03, 1.);
            }
            if stable && consecutive && best.score > 0.5 {
                self.target = self.target.min(self.gain + 0.1);
            }
        }
        // A delay jump can split the 20 ms window in two.
        if self.gain < 0.1
            && self.target > self.gain
            && (best.score > 0.65
                || (self.gain <= 0.031 && self.find(BINS - 6, 0.45).lag.is_some()))
        {
            self.target = self.target.min(self.gain + 0.02);
        }
        self.room.remaining = self.room.remaining.saturating_sub(1);
        self.room.speech = self.room.speech.saturating_sub(1);
        if let Some(lag) = if direct { best.lag } else { best.sustained } {
            self.room.learn(lag, direct, &self.mic, &self.search);
            if let Some(path) = self.room.path.filter(|_| self.room.remaining > 0) {
                // Leave 40-50 ms for WebRTC and tolerate small clock corrections.
                let margin = if direct && self.room.clarity >= 0.65 {
                    BINS / 4
                } else {
                    2 * BINS
                };
                let base = (self.delay + 4) * BINS;
                if path + margin < base || path > base + BINS + margin {
                    self.delay = (path / BINS).saturating_sub(4);
                }
            }
        }
        self.target = self
            .room
            .residual(&self.mic, &self.search, best.lag, direct, self.target);
        self.candidate = best.lag;
    }

    pub fn reference(
        &mut self,
        playback: &Mutex<Option<Render>>,
        input: &[i16],
        discont: bool,
    ) -> Stereo {
        self.target = 1.;
        let mut output = [0; 960];
        let expected = self.cursor - self.delay as i64;
        let before = self.delay;
        let data = playback.lock().unwrap();
        let Some(render) = data.as_ref().filter(|r| {
            r.silent_blocks < HISTORY + usize::from(ROOM_HOLD) && r.last.elapsed() < OUTPUT_TIMEOUT
        }) else {
            if self.cursor >= 0 {
                self.cursor = -1;
                self.delay = 0;
                self.gain = 1.;
                self.candidate = None;
                self.mic.fill(0.);
                self.mean = 0.;
                self.room = Room::new();
                self.coherence.fill(0.);
            }
            if let Some(trace) = &mut self.trace {
                trace.missing += 1;
            }
            return output;
        };
        if discont || self.cursor > render.written {
            self.mic.fill(0.);
            self.mean = 0.;
            self.gain = 1.;
            self.candidate = None;
            self.coherence.fill(0.);
            self.room = Room::new();
        }
        let backlog = render.written - 1 - self.cursor;
        self.late = if backlog > 4 { self.late + 1 } else { 0 };
        if self.cursor < 0 || backlog > BACKLOG as i64 || self.late == BACKLOG {
            self.cursor = render.written - 1;
            self.late = 0;
        }
        if self.cursor >= render.written {
            self.delay = self.delay.saturating_sub(1);
            self.cursor = render.written - 1;
        }
        let start = (self.cursor as usize + 1) % HISTORY;
        let (left, right) = self.search.split_at_mut((HISTORY - start) * BINS);
        left.copy_from_slice(render.keys[start..].as_flattened());
        right.copy_from_slice(render.keys[..start].as_flattened());
        // After silence the device may resume with a much shorter delay
        if render.silent_blocks >= MAX_DELAY_BLOCKS + BACKLOG {
            self.delay = 0;
        }
        let position = self.cursor - self.delay as i64;
        if position >= 0 {
            output = render.pcm[position as usize % HISTORY];
        }
        self.cursor += 1;
        drop(data);
        self.mic.copy_within(BINS.., 0);
        self.mic[WINDOW - BINS..].copy_from_slice(&signature(input, &mut self.mean));
        self.align();
        // Ease the reference only when WebRTC repeatedly cuts a local reply
        if self.room.speech > 0 && self.candidate.is_none() {
            self.room.input_energy = energy(input);
            if self.room.lost > REPLY_GRACE {
                let scale = 1. - 0.25 * f32::from(self.room.lost - REPLY_GRACE);
                for v in &mut output {
                    *v = (f32::from(*v) * scale) as i16;
                }
            }
        } else {
            self.room.input_energy = 0.;
            self.room.lost = 0;
        }
        if let Some(t) = &mut self.trace {
            if position < 0 {
                t.missing += 1;
            } else if position > expected && expected >= 0 {
                t.skipped += position - expected;
            } else if position < expected {
                t.repeated += 1;
            }
            if t.blocks % 100 == 99 || before != self.delay || discont {
                let millis = |lag: Option<usize>| lag.map_or(-1, |i| (i * 10 / BINS) as i32);
                eprintln!(
                    "AEC ref block={} lag_ms={} path_ms={} shift_ms={}->{} skipped={} repeated={} missing={}{}",
                    t.blocks, millis(self.candidate), millis(self.room.path),
                    before * 10, self.delay * 10, t.skipped, t.repeated, t.missing,
                    if discont { " DISCONT" } else { "" },
                );
            }
            t.blocks += 1;
        }
        output
    }

    pub fn suppress(&mut self, samples: &mut [i16]) {
        if self.room.input_energy > 0. {
            let output = energy(samples);
            if output * 5. < self.room.input_energy {
                self.room.lost = (self.room.lost + 1).min(REPLY_GRACE + 3);
            } else if output * 3. > self.room.input_energy {
                self.room.lost = self.room.lost.saturating_sub(1);
            }
        }
        if self.gain == 1. && self.target == 1. {
            return;
        }
        for frame in samples.chunks_exact_mut(samples.len() / 480) {
            self.gain += (self.target - self.gain).clamp(-1. / 48., 1. / 96.);
            for v in frame {
                *v = (f32::from(*v) * self.gain) as i16;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loopback() -> (Mutex<Option<Render>>, Capture) {
        (Mutex::new(Some(Render::new())), Capture::new(false))
    }

    #[test]
    fn microphone_output_stopped() {
        let render = Mutex::new(None);
        let mut capture = Capture::new(false);
        capture.cursor = 20;
        capture.gain = 0.03;
        let mut local = [3000; 480];
        assert_eq!(capture.reference(&render, &local, false), [0; 960]);
        capture.suppress(&mut local);
        assert!(local.iter().all(|&v| v == 3000));
    }

    #[test]
    fn microphone_independent_voice() {
        let (render, mut capture) = loopback();
        let mut remote = 0_f32;
        let mut local = 0_f32;
        let mut energy = 0.;
        let mut sent = 0.;
        for i in 0..250 {
            let mut mic = [0; 480];
            let mut speaker = [0; 960];
            for (j, v) in mic.iter_mut().enumerate() {
                let t = (i * 480 + j) as f32 / 48000.;
                remote += TAU * (140. + 34. * (5. * t).sin()) / 48000.;
                local += TAU * (186. + 49. * (8. * t).sin()) / 48000.;
                let speech = |p: f32, rate: f32| {
                    (5000.
                        * (rate * t).sin().abs()
                        * (p.sin() + (p * 3.).sin() + 0.5 * (p * 8.).sin()))
                        as i16
                };
                speaker[2 * j..2 * j + 2].fill(speech(remote, 15.));
                *v = speech(local, 12.);
                energy += f64::from(*v).powi(2);
            }
            render.lock().unwrap().as_mut().unwrap().record(speaker);
            capture.reference(&render, &mic, false);
            capture.suppress(&mut mic);
            sent += mic.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>();
        }
        assert!(
            sent / energy > 0.95,
            "independent voice retained {:.1}% of power",
            100. * sent / energy
        );
    }

    #[test]
    fn microphone_reply_recovers_without_bypassing_dsp() {
        let (render, mut capture) = loopback();
        capture.room.path = Some(0);
        capture.room.remaining = ROOM_HOLD;
        capture.room.coupling = 0.1;
        let mut rng = fastrand::Rng::with_seed(81);
        let mic: [i16; 480] = array::from_fn(|i| (6000. * (TAU * i as f32 / 60.).sin()) as i16);
        for i in 0..24 {
            let speaker = array::from_fn(|_| rng.i16(-4000..4000));
            render.lock().unwrap().as_mut().unwrap().record(speaker);
            let reference = capture.reference(&render, &mic, false);
            if i == 0 || i == 23 {
                assert_eq!(reference, speaker);
            } else if i == 11 {
                assert!(energy(&reference) < energy(&speaker));
                assert!(energy(&reference) > 0.);
            }
            let mut processed = if i < 12 { [0; 480] } else { mic };
            capture.suppress(&mut processed);
            if i < 12 {
                assert_eq!(processed, [0; 480]);
            }
        }
    }

    #[test]
    fn microphone_first_reference_after_silence() {
        let (render, mut capture) = loopback();
        let mut playback = render.lock().unwrap();
        let speaker = playback.as_mut().unwrap();
        speaker.record([1000; 960]);
        for _ in 0..HISTORY {
            speaker.record([0; 960]);
        }
        capture.cursor = speaker.written - 1;
        capture.delay = 96;
        drop(playback);
        let mic = [0; 480];
        capture.reference(&render, &mic, false);
        render.lock().unwrap().as_mut().unwrap().record([1500; 960]);
        let first = capture.reference(&render, &mic, false);
        assert_eq!(first[0], 1500);
    }

    #[test]
    fn microphone_room_onset_after_reply() {
        let mut capture = Capture::new(false);
        let mut rng = fastrand::Rng::with_seed(5);
        let lag = 5 * BINS;
        capture.room.path = Some(lag + BINS);
        capture.room.remaining = 80;
        capture.room.coupling = 0.25;
        capture.room.clarity = 0.2;
        capture.room.speech = 15;
        // The long window still contains the end of a near-side reply
        capture.mic[..WINDOW / 2].fill(2000.);
        let end = capture.search.len() - lag;
        for i in 0..BINS {
            let sample = rng.i16(-8000..8000) as f32;
            capture.search[end - BINS + i] = sample;
            capture.mic[WINDOW - BINS + i] = sample * 0.5;
        }
        capture.align();
        assert!(capture.target < 0.1, "resumed echo gain {}", capture.target);
    }

    #[test]
    fn microphone_restart_with_delayed_echo() {
        let (render, mut capture) = loopback();
        let mut rng = fastrand::Rng::with_seed(11);
        let signal: Vec<i16> = (0..220 * 480).map(|_| rng.i16(-8000..8000)).collect();
        for i in 0..220 {
            let mut playback = render.lock().unwrap();
            let speaker = playback.as_mut().unwrap();
            if i == 150 {
                // Output restarts before all of the old audio reaches the mic
                speaker.last -= Duration::from_millis(250);
            }
            speaker.record(array::from_fn(|j| signal[i * 480 + j / 2]));
            drop(playback);
            let delay = if i < 150 { 2619 } else { 48217 };
            let mut mic: [i16; 480] = array::from_fn(|j| {
                let Some(t) = (i * 480 + j).checked_sub(delay) else {
                    return 0;
                };
                let wall = t.checked_sub(713).map_or(0, |k| signal[k]);
                signal[t] / 2 + wall / 7
            });
            capture.reference(&render, &mic, false);
            capture.suppress(&mut mic);
            if (150..200).contains(&i) {
                let peak = mic.into_iter().map(i16::unsigned_abs).max().unwrap();
                assert!(peak < 800, "restart block {i}, peak {peak}");
            }
        }
    }

    #[test]
    fn microphone_echo_alignment() {
        let mut rng = fastrand::Rng::with_seed(47);
        let (render, mut capture) = loopback();
        let signal: Vec<i16> = (0..208 * 960).map(|_| rng.i16(-8000..8000)).collect();
        for i in 0..207 {
            let frame = |j| -> Stereo { signal[j * 960..(j + 1) * 960].try_into().unwrap() };
            render.lock().unwrap().as_mut().unwrap().record(frame(i));
            if i < 102 {
                continue;
            }
            let lag = if i < 150 {
                101
            } else if i < 200 {
                100
            } else {
                5
            };
            let start = (i - lag) * 960 - 480;
            let input: Stereo = if i < 205 {
                signal[start..start + 960].try_into().unwrap()
            } else {
                frame(i + 1)
            };
            let reference = capture.reference(&render, &input, false);
            if i == 149 || i == 199 {
                assert_eq!(reference, frame(i - lag + 4), "drift at block {i}");
            }
            let mut residual = input;
            capture.suppress(&mut residual);
            if (200..205).contains(&i) {
                assert!(
                    residual.iter().all(|v| v.abs() <= 800),
                    "delay change at block {i}"
                );
            }
            if i == 206 {
                assert_eq!(
                    residual[480..],
                    input[480..],
                    "local speech lost after delay change"
                );
            }
        }
    }
}
