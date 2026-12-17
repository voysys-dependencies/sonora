//! Generated test signals, deterministic for a given seed: speech-like noise, tones, a
//! stationary background, and the echo of the render signal in the microphones.

use crate::{BLOCK_FRAMES, Block, silent_block};

const SAMPLE_RATE: f32 = 48_000.0;

/// xorshift64*
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in [0, 1)
    pub fn uniform(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Uniform in [-1, 1)
    pub fn signed(&mut self) -> f32 {
        2.0 * self.uniform() - 1.0
    }
}

/// A two-pole resonator
#[derive(Debug, Clone)]
struct Resonator {
    a1: f32,
    a2: f32,
    gain: f32,
    y1: f32,
    y2: f32,
}

impl Resonator {
    fn new(frequency: f32, bandwidth: f32) -> Self {
        let r = (-std::f32::consts::PI * bandwidth / SAMPLE_RATE).exp();
        let theta = 2.0 * std::f32::consts::PI * frequency / SAMPLE_RATE;
        Self {
            a1: 2.0 * r * theta.cos(),
            a2: -r * r,
            gain: 1.0 - r,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn filter(&mut self, x: f32) -> f32 {
        let y = self.gain * x + self.a1 * self.y1 + self.a2 * self.y2;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// Noise shaped by two formant-like resonances, with talk spurts and pauses and a syllable
/// rhythm inside the spurts, at about -25 dBFS while talking.
#[derive(Debug, Clone)]
pub struct Speech {
    rng: Rng,
    formants: [Resonator; 3],
    pitch_phase: f32,
    pitch_hz: f32,
    talking: bool,
    samples_left: usize,
    syllable_phase: f32,
    syllable_hz: f32,
    level: f32,
}

impl Speech {
    pub fn new(seed: u64, level: f32) -> Self {
        let mut rng = Rng::new(seed);
        let base = 0.8 + 0.4 * rng.uniform();
        Self {
            formants: [
                Resonator::new(500.0 * base, 120.0),
                Resonator::new(1500.0 * base, 200.0),
                Resonator::new(3200.0 * base, 400.0),
            ],
            pitch_phase: 0.0,
            pitch_hz: 100.0 + 120.0 * rng.uniform(),
            talking: true,
            samples_left: 0,
            syllable_phase: 0.0,
            syllable_hz: 3.0 + 3.0 * rng.uniform(),
            level,
            rng,
        }
    }

    pub fn sample(&mut self) -> f32 {
        if self.samples_left == 0 {
            self.talking = !self.talking;
            let seconds = if self.talking {
                0.4 + 1.6 * self.rng.uniform()
            } else {
                0.15 + 0.6 * self.rng.uniform()
            };
            self.samples_left = (seconds * SAMPLE_RATE) as usize;
            self.pitch_hz = 90.0 + 150.0 * self.rng.uniform();
        }
        self.samples_left -= 1;

        // Voiced: a pulse train; with some breath noise
        self.pitch_phase += self.pitch_hz / SAMPLE_RATE;
        let pulse = if self.pitch_phase >= 1.0 {
            self.pitch_phase -= 1.0;
            8.0
        } else {
            0.0
        };
        let excitation = pulse + 0.6 * self.rng.signed();

        let voiced = self.formants[0].filter(excitation) * 1.0
            + self.formants[1].filter(excitation) * 0.6
            + self.formants[2].filter(excitation) * 0.3;

        self.syllable_phase += self.syllable_hz / SAMPLE_RATE;
        if self.syllable_phase >= 1.0 {
            self.syllable_phase -= 1.0;
        }
        let envelope = if self.talking {
            let s = (std::f32::consts::PI * self.syllable_phase).sin();
            0.15 + 0.85 * s * s
        } else {
            0.0
        };

        self.level * 4.0 * envelope * voiced
    }
}

/// A sum of sines
#[derive(Debug, Clone)]
pub struct Tones {
    phases: Vec<f32>,
    frequencies: Vec<f32>,
    level: f32,
}

impl Tones {
    pub fn new(frequencies: &[f32], level: f32) -> Self {
        Self {
            phases: vec![0.0; frequencies.len()],
            frequencies: frequencies.to_vec(),
            level,
        }
    }

    pub fn sample(&mut self) -> f32 {
        let mut sum = 0.0;
        for (phase, frequency) in self.phases.iter_mut().zip(&self.frequencies) {
            sum += (2.0 * std::f32::consts::PI * *phase).sin();
            *phase += frequency / SAMPLE_RATE;
            if *phase >= 1.0 {
                *phase -= 1.0;
            }
        }
        self.level * sum / self.frequencies.len() as f32
    }
}

/// Low-passed noise, a stationary background
#[derive(Debug, Clone)]
pub struct Background {
    rng: Rng,
    state: f32,
    level: f32,
}

impl Background {
    pub fn new(seed: u64, level: f32) -> Self {
        Self {
            rng: Rng::new(seed),
            state: 0.0,
            level,
        }
    }

    pub fn sample(&mut self) -> f32 {
        self.state = 0.95 * self.state + 0.05 * self.rng.signed();
        self.level * 5.0 * self.state + 0.2 * self.level * self.rng.signed()
    }
}

/// What the loudspeakers play
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Render {
    Silence,
    /// The same speech on both channels
    MonoSpeech,
    /// Different speech on the two channels
    StereoSpeech,
    /// The same tones on both channels
    MonoTones,
    /// Tones on the left, speech on the right
    StereoTones,
}

/// What the microphones hear besides the echo
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Near {
    /// Background noise only
    Quiet,
    /// A near-end talker, also during the far end: double talk
    Talker,
    /// A tone near the microphones
    Tone,
    /// A talker so close and loud that the microphones clip at full scale
    Shouting,
}

/// Whether the two microphones hear the same
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mics {
    /// Both channels the same
    Mono,
    /// Different echo paths, noise and talker level per channel
    Stereo,
}

/// The echo path from one loudspeaker to one microphone: a delay and a decaying tail
#[derive(Debug, Clone)]
struct EchoPath {
    delay: usize,
    taps: Vec<f32>,
}

impl EchoPath {
    fn new(rng: &mut Rng, delay: usize, gain: f32) -> Self {
        let taps = (0..96)
            .map(|i| gain * (-(i as f32) / 18.0).exp() * if i == 0 { 1.0 } else { rng.signed() })
            .collect();
        Self { delay, taps }
    }
}

const HISTORY: usize = 1 << 13;

/// The room: loudspeakers, talkers and microphones. Makes render and capture blocks.
#[derive(Debug, Clone)]
pub struct Room {
    far: [Speech; 2],
    far_tones: Tones,
    near: Speech,
    near_tone: Tones,
    /// The far end's own room, under its speech
    far_background: [Background; 2],
    background: [Background; 2],
    /// `paths[mic][speaker]`
    paths: [[EchoPath; 2]; 2],
    /// The render signal, per loudspeaker, as a ring buffer
    history: [Vec<f32>; 2],
    position: usize,
}

impl Room {
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng::new(seed ^ 0x5EED);
        // About 30 to 60 ms of delay between loudspeakers and microphones
        let paths = [
            [
                EchoPath::new(&mut rng, 1500, 0.5),
                EchoPath::new(&mut rng, 1750, 0.3),
            ],
            [
                EchoPath::new(&mut rng, 1800, 0.25),
                EchoPath::new(&mut rng, 1550, 0.45),
            ],
        ];
        Self {
            far: [Speech::new(seed + 1, 0.1), Speech::new(seed + 2, 0.08)],
            far_tones: Tones::new(&[440.0, 1250.0, 3100.0], 0.1),
            near: Speech::new(seed + 3, 0.06),
            near_tone: Tones::new(&[700.0], 0.03),
            far_background: [
                Background::new(seed + 6, 0.001),
                Background::new(seed + 7, 0.001),
            ],
            background: [
                Background::new(seed + 4, 0.003),
                Background::new(seed + 5, 0.003),
            ],
            paths,
            history: [vec![0.0; HISTORY], vec![0.0; HISTORY]],
            position: 0,
        }
    }

    /// The next render block, and the capture block that goes with it
    pub fn next(&mut self, render: Render, near: Near, mics: Mics) -> (Block, Block) {
        let mut render_block = silent_block();
        let mut capture_block = silent_block();

        for i in 0..BLOCK_FRAMES {
            let (left, right) = match render {
                Render::Silence => (0.0, 0.0),
                Render::MonoSpeech => {
                    let s = self.far[0].sample() + self.far_background[0].sample();
                    (s, s)
                }
                Render::StereoSpeech => (
                    self.far[0].sample() + self.far_background[0].sample(),
                    self.far[1].sample() + self.far_background[1].sample(),
                ),
                Render::MonoTones => {
                    let t = self.far_tones.sample();
                    (t, t)
                }
                Render::StereoTones => (
                    self.far_tones.sample(),
                    self.far[1].sample() + self.far_background[1].sample(),
                ),
            };
            render_block[0][i] = left;
            render_block[1][i] = right;
            let at = self.position & (HISTORY - 1);
            self.history[0][at] = left;
            self.history[1][at] = right;

            let near_sample = match near {
                Near::Quiet => 0.0,
                Near::Talker => self.near.sample(),
                Near::Tone => self.near_tone.sample(),
                Near::Shouting => 25.0 * self.near.sample(),
            };
            let background = [self.background[0].sample(), self.background[1].sample()];

            for mic in 0..2 {
                let mut echo = 0.0;
                for (speaker, path) in self.paths[mic].iter().enumerate() {
                    let history = &self.history[speaker];
                    for (k, tap) in path.taps.iter().enumerate() {
                        let index = self.position.wrapping_sub(path.delay + k) & (HISTORY - 1);
                        echo += tap * history[index];
                    }
                }
                let (near_gain, noise) = match mics {
                    Mics::Mono => (1.0, background[0]),
                    Mics::Stereo => (if mic == 0 { 1.0 } else { 0.7 }, background[mic]),
                };
                // What the converter can give: clipped at full scale
                capture_block[mic][i] = (echo + near_gain * near_sample + noise).clamp(-1.0, 1.0);
            }

            self.position += 1;
        }

        if mics == Mics::Mono {
            let [left, right] = &mut capture_block;
            right.copy_from_slice(left);
        }

        (render_block, capture_block)
    }
}

/// A stretch of a scenario: what plays, for how long, and what is set at its start
#[derive(Debug, Clone, Copy)]
pub struct Segment {
    pub seconds: f32,
    pub render: Render,
    pub near: Near,
    pub mics: Mics,
}

impl Segment {
    pub const fn new(seconds: f32, render: Render, near: Near, mics: Mics) -> Self {
        Self {
            seconds,
            render,
            near,
            mics,
        }
    }

    pub fn blocks(&self) -> usize {
        (self.seconds * crate::BLOCKS_PER_SECOND as f32).round() as usize
    }
}

/// A few seconds of everything: mono and stereo render and capture, double talk, tones and
/// silence. The 2.5 s of stereo render make the echo canceller switch to stereo.
pub fn varied(scale: f32) -> Vec<Segment> {
    use {Mics as M, Near as N, Render as R};
    [
        Segment::new(1.0, R::MonoSpeech, N::Quiet, M::Mono),
        Segment::new(0.5, R::MonoSpeech, N::Talker, M::Stereo),
        Segment::new(0.5, R::Silence, N::Talker, M::Mono),
        Segment::new(0.5, R::MonoTones, N::Tone, M::Stereo),
        Segment::new(2.5, R::StereoSpeech, N::Quiet, M::Stereo),
        Segment::new(1.0, R::StereoTones, N::Talker, M::Mono),
        Segment::new(1.0, R::MonoSpeech, N::Talker, M::Stereo),
        Segment::new(0.5, R::Silence, N::Quiet, M::Stereo),
    ]
    .into_iter()
    .map(|s| Segment {
        seconds: s.seconds * scale,
        ..s
    })
    .collect()
}

/// Long enough for every event in the echo canceller: stereo render switches it to stereo
/// after 2 s, 300 s without stereo switch it back to mono, and more stereo switches it to
/// stereo again. Around them mono and stereo capture, double talk and silence.
pub fn stereo_round_trip() -> Vec<Segment> {
    use {Mics as M, Near as N, Render as R};
    vec![
        Segment::new(3.0, R::MonoSpeech, N::Quiet, M::Stereo),
        // Switch to stereo 2 s into this
        Segment::new(4.0, R::StereoSpeech, N::Talker, M::Stereo),
        Segment::new(2.0, R::StereoTones, N::Quiet, M::Mono),
        // Back to mono 300 s after the last stereo frame
        Segment::new(60.0, R::MonoSpeech, N::Quiet, M::Stereo),
        Segment::new(60.0, R::MonoSpeech, N::Talker, M::Mono),
        Segment::new(60.0, R::Silence, N::Quiet, M::Stereo),
        Segment::new(60.0, R::MonoTones, N::Talker, M::Stereo),
        Segment::new(65.0, R::MonoSpeech, N::Quiet, M::Stereo),
        // To stereo again: a block processor that has been used before
        Segment::new(5.0, R::StereoSpeech, N::Talker, M::Stereo),
        Segment::new(3.0, R::MonoSpeech, N::Quiet, M::Mono),
    ]
}

/// Clipping microphones, with mono and stereo render and capture, through the switch to stereo
pub fn saturated() -> Vec<Segment> {
    use {Mics as M, Near as N, Render as R};
    vec![
        Segment::new(1.5, R::MonoSpeech, N::Shouting, M::Mono),
        Segment::new(1.0, R::MonoSpeech, N::Quiet, M::Stereo),
        Segment::new(3.0, R::StereoSpeech, N::Shouting, M::Stereo),
        Segment::new(1.0, R::StereoTones, N::Shouting, M::Mono),
        Segment::new(1.0, R::Silence, N::Shouting, M::Stereo),
        Segment::new(1.0, R::MonoSpeech, N::Talker, M::Stereo),
    ]
}

/// One call to the instance: a render block or a capture block
#[derive(Debug, Clone)]
pub enum Call {
    Render(Block),
    Capture(Block),
}

/// Render and capture calls in an irregular order, as audio devices make them: bursts of
/// one, and stretches where one side runs faster than the other. The render and capture
/// blocks are those of `room` through `segments`, each in its own order; `pattern` says, in
/// turn and cyclically, how many render calls and then how many capture calls come next.
#[derive(Debug)]
pub struct Schedule<'a> {
    room: Room,
    segments: &'a [Segment],
    segment: usize,
    left_in_segment: usize,
    renders: std::collections::VecDeque<Block>,
    captures: std::collections::VecDeque<Block>,
    pattern: &'a [(usize, usize)],
    step: usize,
    /// Calls still due in this step: renders, then captures
    due: (usize, usize),
}

impl<'a> Schedule<'a> {
    pub fn new(room: Room, segments: &'a [Segment], pattern: &'a [(usize, usize)]) -> Self {
        Self {
            room,
            segments,
            segment: 0,
            left_in_segment: segments.first().map_or(0, Segment::blocks),
            renders: Default::default(),
            captures: Default::default(),
            pattern,
            step: 0,
            due: pattern[0],
        }
    }

    /// The next pair from the room; `false` at the end of the segments
    fn generate(&mut self) -> bool {
        while self.left_in_segment == 0 {
            self.segment += 1;
            let Some(segment) = self.segments.get(self.segment) else {
                return false;
            };
            self.left_in_segment = segment.blocks();
        }
        let segment = self.segments[self.segment];
        let (render, capture) = self.room.next(segment.render, segment.near, segment.mics);
        self.renders.push_back(render);
        self.captures.push_back(capture);
        self.left_in_segment -= 1;
        true
    }
}

impl Iterator for Schedule<'_> {
    type Item = Call;

    fn next(&mut self) -> Option<Call> {
        while self.due == (0, 0) {
            self.step = (self.step + 1) % self.pattern.len();
            self.due = self.pattern[self.step];
        }
        if self.due.0 > 0 {
            if self.renders.is_empty() && !self.generate() {
                return None;
            }
            self.due.0 -= 1;
            self.renders.pop_front().map(Call::Render)
        } else {
            if self.captures.is_empty() && !self.generate() {
                return None;
            }
            self.due.1 -= 1;
            self.captures.pop_front().map(Call::Capture)
        }
    }
}

/// Bursts: three of one, then three of the other
pub const BURSTS: &[(usize, usize)] = &[(3, 0), (0, 3)];
/// Render twice as often as capture
pub const RENDER_FASTER: &[(usize, usize)] = &[(2, 1)];
/// Capture twice as often as render
pub const CAPTURE_FASTER: &[(usize, usize)] = &[(1, 2)];
/// Irregular, about as many of each over a cycle, with long bursts
pub const JITTER: &[(usize, usize)] = &[
    (1, 1),
    (2, 0),
    (0, 2),
    (1, 1),
    (0, 1),
    (1, 0),
    (5, 0),
    (0, 6),
    (1, 0),
    (4, 4),
];
/// All of the above
pub const PATTERNS: &[&[(usize, usize)]] = &[BURSTS, RENDER_FASTER, CAPTURE_FASTER, JITTER];
