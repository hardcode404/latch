use std::f32::consts::{PI, TAU};
use std::num::NonZero;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rodio::buffer::SamplesBuffer;
use rodio::{DeviceSinkBuilder, MixerDeviceSink};

pub const SAMPLE_RATE: u32 = 44_100;
const IDLE_RELEASE_SECS: u64 = 8;

#[allow(dead_code)]
pub const VALID_PRESETS: [&str; 5] = ["marimba", "cadence", "kalimba", "ripple", "bowl"];

pub fn normalize_preset(raw: &str, kind: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "marimba" => "marimba",
        "cadence" => "cadence",
        "kalimba" => "kalimba",
        "ripple" => "ripple",
        "bowl" => "bowl",
        _ => {
            if kind.eq_ignore_ascii_case("done") {
                "cadence"
            } else {
                "marimba"
            }
        }
    }
}

#[derive(Clone, Copy)]
enum WaveShape {
    Sine,
    Triangle,
}

#[derive(Clone, Copy)]
struct ToneSpec {
    freq: f32,
    end_freq: Option<f32>,
    glide_time: f32,
    start_time: f32,
    duration: f32,
    peak_gain: f32,
    shape: WaveShape,
    attack: f32,
    harmonic2: f32,
    harmonic3: f32,
}

impl Default for ToneSpec {
    fn default() -> Self {
        Self {
            freq: 440.0,
            end_freq: None,
            glide_time: 0.14,
            start_time: 0.0,
            duration: 0.4,
            peak_gain: 0.44,
            shape: WaveShape::Sine,
            attack: 0.014,
            harmonic2: 0.0,
            harmonic3: 0.0,
        }
    }
}

fn eval_wave(shape: WaveShape, phase: f32) -> f32 {
    match shape {
        WaveShape::Sine => phase.sin(),
        // Continuous triangle wave phase-aligned with sin(phase)
        WaveShape::Triangle => (2.0 / PI) * phase.sin().asin(),
    }
}

#[allow(clippy::too_many_arguments)]
fn mix_osc(
    buf: &mut [f32],
    start_time: f32,
    duration: f32,
    attack: f32,
    peak_gain: f32,
    freq: f32,
    end_freq: Option<f32>,
    glide_time: f32,
    shape: WaveShape,
) {
    if duration <= 0.0 || peak_gain <= 0.0 || freq <= 0.0 {
        return;
    }
    let sr = SAMPLE_RATE as f32;
    let start_idx = (start_time * sr).round().max(0.0) as usize;
    let total_samples = ((duration + 0.02) * sr).ceil().max(1.0) as usize;
    let end_idx = (start_idx + total_samples).min(buf.len());
    if start_idx >= end_idx {
        return;
    }

    let attack_s = attack.max(0.0005).min(duration * 0.8);
    let decay_s = (duration - attack_s).max(0.001);
    let glide_dur = (duration * 0.85).min(glide_time).max(0.001);
    let ratio_end = end_freq
        .filter(|&ef| ef > 0.0 && (ef - freq).abs() > 0.001)
        .map(|ef| ef / freq);

    let floor_gain: f32 = 0.0001;
    let decay_ratio = floor_gain / peak_gain.max(floor_gain);
    let mut phase: f32 = 0.0;

    for (i, sample) in buf[start_idx..end_idx].iter_mut().enumerate() {
        let t = i as f32 / sr;
        if t > duration {
            break;
        }
        let env = if t < attack_s {
            floor_gain + (peak_gain - floor_gain) * (t / attack_s)
        } else {
            let u = ((t - attack_s) / decay_s).clamp(0.0, 1.0);
            peak_gain * decay_ratio.powf(u)
        };

        let inst_freq = if let Some(r) = ratio_end {
            let u = (t / glide_dur).clamp(0.0, 1.0);
            freq * r.powf(u)
        } else {
            freq
        };

        *sample += eval_wave(shape, phase) * env;
        phase = (phase + TAU * inst_freq / sr) % TAU;
    }
}

fn mix_warm_tone(buf: &mut [f32], spec: ToneSpec) {
    mix_osc(
        buf,
        spec.start_time,
        spec.duration,
        spec.attack,
        spec.peak_gain,
        spec.freq,
        spec.end_freq,
        spec.glide_time,
        spec.shape,
    );

    if spec.harmonic2 > 0.0 {
        mix_osc(
            buf,
            spec.start_time,
            spec.duration * 0.48,
            spec.attack,
            spec.peak_gain * spec.harmonic2,
            spec.freq * 2.0,
            None,
            0.0,
            WaveShape::Sine,
        );
    }

    if spec.harmonic3 > 0.0 {
        mix_osc(
            buf,
            spec.start_time,
            (spec.duration * 0.35).min(0.09),
            spec.attack.min(0.006),
            spec.peak_gain * spec.harmonic3,
            spec.freq * 3.0,
            None,
            0.0,
            WaveShape::Sine,
        );
    }
}

fn mix_marimba_bar(buf: &mut [f32], freq: f32, start_time: f32, duration: f32, peak_gain: f32) {
    // Warm rosewood fundamental (sine) + gentle wood body (triangle) + short bar 4th harmonic mallet tap
    mix_warm_tone(
        buf,
        ToneSpec {
            freq,
            start_time,
            duration,
            peak_gain: peak_gain * 0.78,
            shape: WaveShape::Sine,
            attack: 0.005,
            ..ToneSpec::default()
        },
    );
    mix_warm_tone(
        buf,
        ToneSpec {
            freq,
            start_time,
            duration: duration * 0.62,
            peak_gain: peak_gain * 0.24,
            shape: WaveShape::Triangle,
            attack: 0.004,
            ..ToneSpec::default()
        },
    );
    mix_osc(
        buf,
        start_time,
        0.065,
        0.003,
        peak_gain * 0.065,
        freq * 3.98,
        None,
        0.0,
        WaveShape::Sine,
    );
}

/// Apply master volume gain, 2.2 kHz lowpass biquad (Q = 0.55), and soft-knee compressor
/// matching `ui/toast.html`'s `createMasterBus`.
fn apply_master_bus(buf: &mut [f32], volume_pct: u8) {
    let vol = (volume_pct as f32 / 100.0).clamp(0.05, 1.0);
    let master_gain = 0.50 * vol;

    // 2nd-order Audio EQ Cookbook lowpass biquad (fc = 2200 Hz, Q = 0.55)
    let sr = SAMPLE_RATE as f32;
    let w0 = TAU * 2200.0 / sr;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / (2.0 * 0.55);
    let a0 = 1.0 + alpha;
    let b0 = ((1.0 - cos_w0) * 0.5) / a0;
    let b1 = (1.0 - cos_w0) / a0;
    let b2 = ((1.0 - cos_w0) * 0.5) / a0;
    let a1 = (-2.0 * cos_w0) / a0;
    let a2 = (1.0 - alpha) / a0;

    let mut x1 = 0.0f32;
    let mut x2 = 0.0f32;
    let mut y1 = 0.0f32;
    let mut y2 = 0.0f32;

    // Soft-knee dynamics compressor (-15 dB threshold, 14 dB knee, 5:1 ratio, 5 ms attack, 160 ms release)
    let thresh_db = -15.0f32;
    let knee_db = 14.0f32;
    let half_knee = knee_db * 0.5;
    let ratio = 5.0f32;
    let attack_coeff = (-1.0 / (0.005 * sr)).exp();
    let release_coeff = (-1.0 / (0.160 * sr)).exp();
    let mut env = 0.0f32;

    for sample in buf.iter_mut() {
        let x0 = *sample * master_gain;
        let y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        x2 = x1;
        x1 = x0;
        y2 = y1;
        y1 = y0;

        let level = y0.abs();
        if level > env {
            env = attack_coeff * env + (1.0 - attack_coeff) * level;
        } else {
            env = release_coeff * env + (1.0 - release_coeff) * level;
        }

        let in_db = 20.0 * env.max(1e-6).log10();
        let gain_db = if in_db <= thresh_db - half_knee {
            0.0
        } else if in_db >= thresh_db + half_knee {
            (thresh_db + (in_db - thresh_db) / ratio) - in_db
        } else {
            let d = in_db - thresh_db + half_knee;
            ((1.0 / ratio) - 1.0) * d * d / (2.0 * knee_db)
        };

        let gain_lin = 10.0f32.powf(gain_db / 20.0);
        *sample = (y0 * gain_lin).clamp(-0.98, 0.98);
    }

    // Gentle 6 ms linear fade-out tail so audio stream ends cleanly with zero click
    let fade_samples = ((0.006 * sr) as usize).min(buf.len());
    let start_fade = buf.len().saturating_sub(fade_samples);
    for (i, s) in buf[start_fade..].iter_mut().enumerate() {
        let t = 1.0 - (i as f32 / fade_samples.max(1) as f32);
        *s *= t;
    }
}

/// Pure-Rust PCM synthesizer reproducing all 5 Latch notification chime presets (`marimba`,
/// `cadence`, `kalimba`, `ripple`, `bowl`) at 44.1 kHz mono `f32`.
pub fn synthesize_chime(preset: &str, volume_pct: u8, kind: &str) -> Vec<f32> {
    let selected = normalize_preset(preset, kind);
    let t0: f32 = 0.015;
    let total_secs: f32 = match selected {
        "cadence" => 0.98,
        "kalimba" => 0.80,
        "ripple" => 0.74,
        "bowl" => 1.08,
        _ => 0.78,
    };

    let len = (total_secs * SAMPLE_RATE as f32).ceil() as usize;
    let mut buf = vec![0.0f32; len];

    match selected {
        "cadence" => {
            // Smooth, lush 3-note warm chord resolution (C4 -> E4 -> G4 over soft C3 cushion)
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 130.81,
                    start_time: t0,
                    duration: 0.78,
                    peak_gain: 0.20,
                    attack: 0.032,
                    ..ToneSpec::default()
                },
            );
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 261.63,
                    start_time: t0,
                    duration: 0.44,
                    peak_gain: 0.38,
                    attack: 0.020,
                    harmonic2: 0.10,
                    ..ToneSpec::default()
                },
            );
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 329.63,
                    start_time: t0 + 0.11,
                    duration: 0.50,
                    peak_gain: 0.40,
                    attack: 0.020,
                    harmonic2: 0.08,
                    ..ToneSpec::default()
                },
            );
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 392.00,
                    start_time: t0 + 0.22,
                    duration: 0.66,
                    peak_gain: 0.44,
                    attack: 0.024,
                    harmonic2: 0.06,
                    ..ToneSpec::default()
                },
            );
        }
        "kalimba" => {
            // Intimate 3-pluck thumb-piano dip-and-lift motif (F4 -> D4 -> A4)
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 349.23,
                    start_time: t0,
                    duration: 0.24,
                    peak_gain: 0.44,
                    attack: 0.005,
                    harmonic2: 0.14,
                    harmonic3: 0.04,
                    ..ToneSpec::default()
                },
            );
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 293.66,
                    start_time: t0 + 0.10,
                    duration: 0.24,
                    peak_gain: 0.40,
                    attack: 0.005,
                    harmonic2: 0.12,
                    harmonic3: 0.03,
                    ..ToneSpec::default()
                },
            );
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 440.00,
                    start_time: t0 + 0.21,
                    duration: 0.48,
                    peak_gain: 0.48,
                    attack: 0.005,
                    harmonic2: 0.14,
                    harmonic3: 0.04,
                    ..ToneSpec::default()
                },
            );
        }
        "ripple" => {
            // Two smooth low-register liquid pitch-glide drops (G3->C4, D4->G4)
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 196.00,
                    end_freq: Some(261.63),
                    glide_time: 0.13,
                    start_time: t0,
                    duration: 0.28,
                    peak_gain: 0.48,
                    attack: 0.010,
                    ..ToneSpec::default()
                },
            );
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 293.66,
                    end_freq: Some(392.00),
                    glide_time: 0.17,
                    start_time: t0 + 0.18,
                    duration: 0.44,
                    peak_gain: 0.50,
                    attack: 0.010,
                    ..ToneSpec::default()
                },
            );
        }
        "bowl" => {
            // Single sustained meditative singing-bowl hum with gentle warm acoustic beating (E3 + E4)
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 164.81,
                    start_time: t0,
                    duration: 0.92,
                    peak_gain: 0.24,
                    attack: 0.040,
                    ..ToneSpec::default()
                },
            );
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 329.63,
                    start_time: t0,
                    duration: 0.96,
                    peak_gain: 0.36,
                    attack: 0.035,
                    ..ToneSpec::default()
                },
            );
            mix_warm_tone(
                &mut buf,
                ToneSpec {
                    freq: 331.43,
                    start_time: t0,
                    duration: 0.92,
                    peak_gain: 0.26,
                    attack: 0.045,
                    ..ToneSpec::default()
                },
            );
        }
        _ => {
            // Default: 'marimba' — warm wooden 2-note rising fifth
            if kind.eq_ignore_ascii_case("internal-approval") {
                mix_marimba_bar(&mut buf, 329.63, t0, 0.34, 0.48);
                mix_marimba_bar(&mut buf, 493.88, t0 + 0.13, 0.52, 0.54);
            } else {
                mix_marimba_bar(&mut buf, 293.66, t0, 0.36, 0.48);
                mix_marimba_bar(&mut buf, 440.00, t0 + 0.13, 0.54, 0.54);
            }
        }
    }

    apply_master_bus(&mut buf, volume_pct);
    buf
}

enum AudioCmd {
    Play {
        preset: String,
        volume: u8,
        kind: String,
        muted: bool,
        cancelled: Arc<AtomicBool>,
        reply: Sender<&'static str>,
    },
    Shutdown,
}

/// Non-blocking native audio worker powered by `rodio` + pure-Rust PCM synthesis.
/// Lazy-opens the default audio output device on demand and releases it cleanly after idle
/// so background tray usage holds zero audio streams and missing devices never panic.
#[derive(Clone)]
pub struct AudioEngine {
    tx: Sender<AudioCmd>,
    muted: bool,
}

impl AudioEngine {
    pub fn start(muted: bool) -> Self {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let _ = thread::Builder::new()
            .name("latch-audio-worker".to_string())
            .spawn(move || {
                let mut sink_slot: Option<MixerDeviceSink> = None;
                let idle_timeout = Duration::from_secs(IDLE_RELEASE_SECS);
                loop {
                    let cmd = if sink_slot.is_some() {
                        match rx.recv_timeout(idle_timeout) {
                            Ok(c) => c,
                            Err(RecvTimeoutError::Timeout) => {
                                // Release audio device handle after idle window
                                sink_slot = None;
                                continue;
                            }
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match rx.recv() {
                            Ok(c) => c,
                            Err(_) => break,
                        }
                    };

                    match cmd {
                        AudioCmd::Shutdown => {
                            drop(sink_slot.take());
                            break;
                        }
                        AudioCmd::Play {
                            preset,
                            volume,
                            kind,
                            muted,
                            cancelled,
                            reply,
                        } => {
                            if cancelled.load(Ordering::Acquire) {
                                continue;
                            }
                            let samples = synthesize_chime(&preset, volume, &kind);
                            if cancelled.load(Ordering::Acquire) {
                                continue;
                            }
                            if muted {
                                let ok = !samples.is_empty()
                                    && samples.iter().all(|s| s.is_finite());
                                let _ = reply.send(if ok { "silent-verified" } else { "failed" });
                                continue;
                            }

                            if sink_slot.is_none() {
                                match DeviceSinkBuilder::open_default_sink() {
                                    Ok(mut opened) => {
                                        opened.log_on_drop(false);
                                        sink_slot = Some(opened);
                                    }
                                    Err(_) => {
                                        let _ = reply.send("failed");
                                        continue;
                                    }
                                }
                            }

                            if cancelled.load(Ordering::Acquire) {
                                continue;
                            }

                            if let Some(sink) = sink_slot.as_ref() {
                                let channels = NonZero::new(1).expect("1 channel");
                                let rate = NonZero::new(SAMPLE_RATE).expect("44.1kHz");
                                let source = SamplesBuffer::new(channels, rate, samples);
                                sink.mixer().add(source);
                                let _ = reply.send("scheduled");
                            } else {
                                let _ = reply.send("failed");
                            }
                        }
                    }
                }
            });
        Self { tx, muted }
    }

    /// Synthesize and schedule a notification chime on the audio worker thread.
    /// Returns `"scheduled"`, `"silent-verified"`, or `"failed"` within a brief timeout.
    pub fn play_chime(&self, preset: &str, volume: u8, kind: &str) -> &'static str {
        let (reply_tx, reply_rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let req = AudioCmd::Play {
            preset: preset.to_string(),
            volume,
            kind: kind.to_string(),
            muted: self.muted,
            cancelled: Arc::clone(&cancelled),
            reply: reply_tx,
        };
        if self.tx.send(req).is_err() {
            return "failed";
        }
        match reply_rx.recv_timeout(Duration::from_millis(800)) {
            Ok(status) => status,
            Err(_) => {
                cancelled.store(true, Ordering::Release);
                "failed"
            }
        }
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(AudioCmd::Shutdown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_preset_handles_all_variants_and_fallbacks() {
        assert_eq!(normalize_preset("marimba", "approval"), "marimba");
        assert_eq!(normalize_preset("CADENCE", "approval"), "cadence");
        assert_eq!(normalize_preset("kalimba", "done"), "kalimba");
        assert_eq!(normalize_preset("ripple", "info"), "ripple");
        assert_eq!(normalize_preset("bowl", "approval"), "bowl");
        assert_eq!(normalize_preset("unknown", "done"), "cadence");
        assert_eq!(normalize_preset("", "approval"), "marimba");
    }

    #[test]
    fn all_five_presets_synthesize_clean_non_clipping_pcm() {
        for preset in VALID_PRESETS {
            for kind in ["approval", "internal-approval", "done"] {
                let pcm = synthesize_chime(preset, 75, kind);
                assert!(
                    pcm.len() >= (SAMPLE_RATE as usize) / 2,
                    "preset {preset}/{kind} too short: {}",
                    pcm.len()
                );
                let mut peak = 0.0f32;
                let mut energy = 0.0f64;
                for &s in &pcm {
                    assert!(s.is_finite(), "non-finite sample in {preset}/{kind}");
                    peak = peak.max(s.abs());
                    energy += (s as f64) * (s as f64);
                }
                let rms = (energy / pcm.len() as f64).sqrt();
                assert!(
                    peak > 0.02 && peak <= 0.98,
                    "preset {preset}/{kind} peak out of range: {peak}"
                );
                assert!(
                    rms > 0.005,
                    "preset {preset}/{kind} RMS too quiet: {rms}"
                );
            }
        }
    }

    #[test]
    fn muted_audio_engine_verifies_synthesis_without_audio_device() {
        let engine = AudioEngine::start(true);
        for preset in VALID_PRESETS {
            assert_eq!(
                engine.play_chime(preset, 65, "approval"),
                "silent-verified"
            );
        }
        engine.shutdown();
    }
}
