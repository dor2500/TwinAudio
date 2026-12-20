use std::f32::consts::PI;

pub const EQ_FREQS: [f32; 5] = [60.0, 230.0, 910.0, 4000.0, 14000.0];
pub const EQ_LABELS: [&str; 5] = ["60Hz Bass", "230Hz Low", "910Hz Mid", "4kHz Pres", "14kHz Treb"];

pub const EQ_PRESETS: [(&str, [f32; 5]); 5] = [
    ("Flat", [0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Bass Boost", [7.5, 4.5, 0.0, -1.0, 0.0]),
    ("Treble Boost", [0.0, -1.0, 0.5, 4.5, 7.5]),
    ("V-Shape", [6.0, 2.0, -2.5, 3.0, 6.5]),
    ("Vocal", [-2.0, 0.0, 4.5, 5.0, 2.0]),
];

#[derive(Clone, Copy)]
struct BiquadCoeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct BiquadState {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl BiquadState {
    #[inline]
    fn process(&mut self, x: f32, c: &BiquadCoeffs) -> f32 {
        let y = c.b0 * x + c.b1 * self.x1 + c.b2 * self.x2 - c.a1 * self.y1 - c.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

pub struct EqProcessor {
    sample_rate: f32,
    last_gains: [f32; 5],
    coeffs: [BiquadCoeffs; 5],
    left: [BiquadState; 5],
    right: [BiquadState; 5],
    bypass: bool,
}

impl EqProcessor {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(8000) as f32,
            last_gains: [0.0; 5],
            coeffs: [BiquadCoeffs::default(); 5],
            left: [BiquadState::default(); 5],
            right: [BiquadState::default(); 5],
            bypass: true,
        }
    }

    pub fn update_gains(&mut self, enabled: bool, gains_db: [f32; 5]) {
        if !enabled || gains_db.iter().all(|g| g.abs() < 0.05) {
            self.bypass = true;
            return;
        }
        self.bypass = false;

        for i in 0..5 {
            let g = gains_db[i].clamp(-12.0, 12.0);
            if (g - self.last_gains[i]).abs() > 0.02 {
                self.last_gains[i] = g;
                self.coeffs[i] = match i {
                    0 => low_shelf(self.sample_rate, EQ_FREQS[0], g, 0.707),
                    4 => high_shelf(self.sample_rate, EQ_FREQS[4], g, 0.707),
                    _ => peaking_eq(self.sample_rate, EQ_FREQS[i], g, 1.1),
                };
            }
        }
    }

    #[inline]
    pub fn process_stereo(&mut self, mut l: f32, mut r: f32) -> (f32, f32) {
        if self.bypass {
            return (l, r);
        }
        for i in 0..5 {
            if self.last_gains[i].abs() >= 0.05 {
                l = self.left[i].process(l, &self.coeffs[i]);
                r = self.right[i].process(r, &self.coeffs[i]);
            }
        }
        (l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0))
    }
}

fn peaking_eq(fs: f32, f0: f32, db_gain: f32, q: f32) -> BiquadCoeffs {
    let a = 10.0_f32.powf(db_gain / 40.0);
    let w0 = 2.0 * PI * (f0.min(fs * 0.45)) / fs;
    let alpha = w0.sin() / (2.0 * q);
    let cos_w0 = w0.cos();

    let b0 = 1.0 + alpha * a;
    let b1 = -2.0 * cos_w0;
    let b2 = 1.0 - alpha * a;
    let a0 = 1.0 + alpha / a;
    let a1 = -2.0 * cos_w0;
    let a2 = 1.0 - alpha / a;

    BiquadCoeffs {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

fn low_shelf(fs: f32, f0: f32, db_gain: f32, q: f32) -> BiquadCoeffs {
    let a = 10.0_f32.powf(db_gain / 40.0);
    let w0 = 2.0 * PI * (f0.min(fs * 0.45)) / fs;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / 2.0 * ((a + 1.0 / a) * (1.0 / q - 1.0) + 2.0).max(0.01).sqrt();
    let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

    let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
    let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
    let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
    let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
    let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
    let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

    BiquadCoeffs {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

fn high_shelf(fs: f32, f0: f32, db_gain: f32, q: f32) -> BiquadCoeffs {
    let a = 10.0_f32.powf(db_gain / 40.0);
    let w0 = 2.0 * PI * (f0.min(fs * 0.45)) / fs;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / 2.0 * ((a + 1.0 / a) * (1.0 / q - 1.0) + 2.0).max(0.01).sqrt();
    let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

    let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
    let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
    let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
    let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
    let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
    let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

    BiquadCoeffs {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}
