/* Latch Chat Notifier — Offscreen Fallback Web Audio Synthesizer (Warm, Low-Mid, Non-Peaking) */
'use strict';

let audioCtx = null;

const LEGACY_PRESET_MAP = {
  antigravity: 'marimba',
  soft: 'marimba',
  resolve: 'cadence',
  pulse: 'kalimba',
  chime: 'bowl'
};

function normalizePreset(raw, kind) {
  const key = String(raw || '').trim().toLowerCase();
  const mapped = LEGACY_PRESET_MAP[key] || key;
  if (['marimba', 'cadence', 'kalimba', 'ripple', 'bowl'].includes(mapped)) return mapped;
  return kind === 'done' ? 'cadence' : 'marimba';
}

function getAudioContext() {
  if (!audioCtx || audioCtx.state === 'closed') {
    const AudioContextCtor = window.AudioContext || window.webkitAudioContext;
    audioCtx = new AudioContextCtor();
  }
  if (audioCtx.state === 'suspended') {
    audioCtx.resume().catch(() => {});
  }
  return audioCtx;
}

function createMasterBus(ctx, volume) {
  const vol = Math.min(1, Math.max(0.05, Number(volume) || 0.65));
  const master = ctx.createGain();
  master.gain.setValueAtTime(0.50 * vol, ctx.currentTime);

  const filter = ctx.createBiquadFilter();
  filter.type = 'lowpass';
  filter.frequency.setValueAtTime(2200, ctx.currentTime);
  filter.Q.setValueAtTime(0.55, ctx.currentTime);

  const comp = ctx.createDynamicsCompressor();
  comp.threshold.setValueAtTime(-15, ctx.currentTime);
  comp.knee.setValueAtTime(14, ctx.currentTime);
  comp.ratio.setValueAtTime(5, ctx.currentTime);
  comp.attack.setValueAtTime(0.005, ctx.currentTime);
  comp.release.setValueAtTime(0.16, ctx.currentTime);

  master.connect(filter);
  filter.connect(comp);
  comp.connect(ctx.destination);
  return master;
}

function playWarmTone(ctx, dest, {
  freq,
  endFreq = null,
  glideTime = 0.14,
  startTime,
  duration,
  peakGain = 0.44,
  type = 'sine',
  attack = 0.014,
  harmonic2 = 0,
  harmonic3 = 0
}) {
  const osc = ctx.createOscillator();
  const gain = ctx.createGain();
  osc.type = type;
  osc.frequency.setValueAtTime(freq, startTime);
  if (endFreq && endFreq > 0 && endFreq !== freq) {
    osc.frequency.exponentialRampToValueAtTime(endFreq, startTime + Math.min(duration * 0.85, glideTime));
  }

  gain.gain.setValueAtTime(0.0001, startTime);
  gain.gain.linearRampToValueAtTime(peakGain, startTime + attack);
  gain.gain.exponentialRampToValueAtTime(0.0001, startTime + duration);

  osc.connect(gain);
  gain.connect(dest);
  osc.start(startTime);
  osc.stop(startTime + duration + 0.03);

  if (harmonic2 > 0) {
    const h2 = ctx.createOscillator();
    const h2Gain = ctx.createGain();
    h2.type = 'sine';
    h2.frequency.setValueAtTime(freq * 2, startTime);
    h2Gain.gain.setValueAtTime(0.0001, startTime);
    h2Gain.gain.linearRampToValueAtTime(peakGain * harmonic2, startTime + attack);
    h2Gain.gain.exponentialRampToValueAtTime(0.0001, startTime + duration * 0.48);
    h2.connect(h2Gain);
    h2Gain.connect(dest);
    h2.start(startTime);
    h2.stop(startTime + duration * 0.55 + 0.02);
  }

  if (harmonic3 > 0) {
    const h3 = ctx.createOscillator();
    const h3Gain = ctx.createGain();
    h3.type = 'sine';
    h3.frequency.setValueAtTime(freq * 3, startTime);
    h3Gain.gain.setValueAtTime(0.0001, startTime);
    h3Gain.gain.linearRampToValueAtTime(peakGain * harmonic3, startTime + Math.min(0.006, attack));
    h3Gain.gain.exponentialRampToValueAtTime(0.0001, startTime + Math.min(0.09, duration * 0.35));
    h3.connect(h3Gain);
    h3Gain.connect(dest);
    h3.start(startTime);
    h3.stop(startTime + Math.min(0.11, duration * 0.4) + 0.02);
  }
}

function playMarimbaBar(ctx, dest, { freq, startTime, duration = 0.42, peakGain = 0.50 }) {
  playWarmTone(ctx, dest, { freq, startTime, duration, peakGain: peakGain * 0.78, type: 'sine', attack: 0.005 });
  playWarmTone(ctx, dest, { freq, startTime, duration: duration * 0.62, peakGain: peakGain * 0.24, type: 'triangle', attack: 0.004 });

  const barOvertone = ctx.createOscillator();
  const barGain = ctx.createGain();
  barOvertone.type = 'sine';
  barOvertone.frequency.setValueAtTime(freq * 3.98, startTime);
  barGain.gain.setValueAtTime(0.0001, startTime);
  barGain.gain.linearRampToValueAtTime(peakGain * 0.065, startTime + 0.003);
  barGain.gain.exponentialRampToValueAtTime(0.0001, startTime + 0.065);
  barOvertone.connect(barGain);
  barGain.connect(dest);
  barOvertone.start(startTime);
  barOvertone.stop(startTime + 0.08);
}

async function synthesizeAlert(preset, volume, kind) {
  const ctx = getAudioContext();
  if (ctx.state !== 'running') {
    await Promise.race([ctx.resume(), new Promise(resolve => setTimeout(resolve, 700))]);
    if (ctx.state !== 'running') throw Error('Audio context not running');
  }
  const bus = createMasterBus(ctx, volume);
  const t0 = ctx.currentTime + 0.015;
  const selected = normalizePreset(preset, kind);

  if (selected === 'cadence') {
    playWarmTone(ctx, bus, { freq: 130.81, startTime: t0, duration: 0.78, peakGain: 0.20, attack: 0.032 });
    playWarmTone(ctx, bus, { freq: 261.63, startTime: t0, duration: 0.44, peakGain: 0.38, attack: 0.020, harmonic2: 0.10 });
    playWarmTone(ctx, bus, { freq: 329.63, startTime: t0 + 0.11, duration: 0.50, peakGain: 0.40, attack: 0.020, harmonic2: 0.08 });
    playWarmTone(ctx, bus, { freq: 392.00, startTime: t0 + 0.22, duration: 0.66, peakGain: 0.44, attack: 0.024, harmonic2: 0.06 });
    return;
  }

  if (selected === 'kalimba') {
    playWarmTone(ctx, bus, { freq: 349.23, startTime: t0, duration: 0.24, peakGain: 0.44, attack: 0.005, harmonic2: 0.14, harmonic3: 0.04 });
    playWarmTone(ctx, bus, { freq: 293.66, startTime: t0 + 0.10, duration: 0.24, peakGain: 0.40, attack: 0.005, harmonic2: 0.12, harmonic3: 0.03 });
    playWarmTone(ctx, bus, { freq: 440.00, startTime: t0 + 0.21, duration: 0.48, peakGain: 0.48, attack: 0.005, harmonic2: 0.14, harmonic3: 0.04 });
    return;
  }

  if (selected === 'ripple') {
    playWarmTone(ctx, bus, { freq: 196.00, endFreq: 261.63, glideTime: 0.13, startTime: t0, duration: 0.28, peakGain: 0.48, attack: 0.010 });
    playWarmTone(ctx, bus, { freq: 293.66, endFreq: 392.00, glideTime: 0.17, startTime: t0 + 0.18, duration: 0.44, peakGain: 0.50, attack: 0.010 });
    return;
  }

  if (selected === 'bowl') {
    playWarmTone(ctx, bus, { freq: 164.81, startTime: t0, duration: 0.92, peakGain: 0.24, attack: 0.040 });
    playWarmTone(ctx, bus, { freq: 329.63, startTime: t0, duration: 0.96, peakGain: 0.36, attack: 0.035 });
    playWarmTone(ctx, bus, { freq: 331.43, startTime: t0, duration: 0.92, peakGain: 0.26, attack: 0.045 });
    return;
  }

  // Default: 'marimba' — warm rosewood 2-note rising fifth (D4 -> A4)
  playMarimbaBar(ctx, bus, { freq: 293.66, startTime: t0, duration: 0.36, peakGain: 0.48 });
  playMarimbaBar(ctx, bus, { freq: 440.00, startTime: t0 + 0.13, duration: 0.54, peakGain: 0.54 });
}

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (!msg || msg.target !== 'offscreen' || msg.type !== 'PLAY_SOUND') return false;
  synthesizeAlert(msg.preset, msg.volume, msg.kind).then(() => sendResponse({ok:true}), err => sendResponse({ok:false,error:err.message}));
  return true;
});
