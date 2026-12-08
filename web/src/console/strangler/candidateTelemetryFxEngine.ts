/**
 * Candidate Deep Module Implementation (Cut #5): Tactical Telemetry & FX Engine
 *
 * Pure, stateless computation engine for tactical HUD telemetry and FX:
 * combo rank tiers, Web Audio oscillator envelopes, SVG signal bus routing,
 * delta-float viewport layout, hex text scrambling, 2D particle/ring physics,
 * and token budget readout formatting.
 */

import type {
  AudioOscType,
  AudioSynthSpec,
  DeltaFloatSpec,
  JuiceParticle,
  JuiceRing,
  JuiceStepResult,
  OscillatorEnvelope,
  Point2D,
  RectLike,
  SignalBusGeometry,
  TactileSoundKind,
  TelemetryFxEngine,
} from './telemetryFxContract';

// Combo rank thresholds and labels
const COMBO_OVERDRIVE_THRESHOLD = 6;
const COMBO_SYNC_CHAIN_THRESHOLD = 4;
const COMBO_RANK_OVERDRIVE = 'OVERDRIVE';
const COMBO_RANK_SYNC_CHAIN = 'SYNC CHAIN';
const COMBO_RANK_DEFAULT = 'LOCKED';

// Tactile audio synthesis constants
const DEFAULT_AUDIO_PROFILE = 'babylonia';
const AUDIO_PROFILE_MECHANICAL = 'mechanical';
const AUDIO_PROFILE_SYNTH = 'synth';
const HARMONIC_SCALE = [1, 1.122, 1.26, 1.498, 1.682, 2.0] as const;
const ENVELOPE_END_GAIN = 0.0001;

const PITCH_SHIFT_MECHANICAL = 1.28;
const PITCH_SHIFT_SYNTH = 0.78;
const PITCH_SHIFT_DEFAULT = 1.0;

const SOCKET_BASE_START_FREQ = 880;
const SOCKET_BASE_END_FREQ = 480;
const SOCKET_MECHANICAL_FREQ_RAMP_SEC = 0.018;
const SOCKET_DEFAULT_FREQ_RAMP_SEC = 0.032;

const TOGGLE_BASE_START_FREQ = 560;
const TOGGLE_BASE_END_FREQ = 320;

const TICK_ENVELOPE: Readonly<OscillatorEnvelope> = {
  type: 'triangle',
  startFreq: 1450,
  endFreq: 780,
  freqRamp: 'exponential',
  freqRampSec: 0.014,
  startGain: 0.018,
  endGain: ENVELOPE_END_GAIN,
  gainRampSec: 0.016,
  stopSec: 0.018,
};

const SYNC_PRIMARY_ENVELOPE: Readonly<OscillatorEnvelope> = {
  type: 'sine',
  startFreq: 440,
  endFreq: 880,
  freqRamp: 'exponential',
  freqRampSec: 0.11,
  startGain: 0.042,
  endGain: ENVELOPE_END_GAIN,
  gainRampSec: 0.15,
  stopSec: 0.16,
};

const HEAVY_SUB_ENVELOPE: Readonly<OscillatorEnvelope> = {
  type: 'triangle',
  startFreq: 145,
  endFreq: 58,
  freqRamp: 'exponential',
  freqRampSec: 0.085,
  startGain: 0.055,
  endGain: ENVELOPE_END_GAIN,
  gainRampSec: 0.095,
  stopSec: 0.1,
};

const WARN_ENVELOPE: Readonly<OscillatorEnvelope> = {
  type: 'sawtooth',
  startFreq: 220,
  endFreq: 165,
  freqRamp: 'linear',
  freqRampSec: 0.095,
  startGain: 0.028,
  endGain: ENVELOPE_END_GAIN,
  gainRampSec: 0.11,
  stopSec: 0.12,
};

// Signal bus SVG routing constants
const SIGNAL_BUS_ELBOW_RATIO = 0.24;

// Delta float viewport clamping constants
const DELTA_FLOAT_MIN_LEFT_PX = 40;
const DELTA_FLOAT_RIGHT_MARGIN_PX = 60;
const DELTA_FLOAT_MIN_TOP_PX = 44;
const DELTA_FLOAT_VERTICAL_OFFSET_PX = 8;
const DELTA_COLOR_SAVE = 'var(--emerald)';
const DELTA_COLOR_SPEND = 'var(--amber)';

// Hex scramble constants
const SCRAMBLE_HEX_ALPHABET = '0123456789abcdef';

// Juice 2D physics integration constants
const RING_EXPANSION_LERP = 0.22;
const RING_LIFE_DECAY = 0.065;
const PARTICLE_VELOCITY_DAMPING = 0.91;

function resolveProfileWave(profile: string): AudioOscType {
  if (profile === AUDIO_PROFILE_MECHANICAL) return 'square';
  if (profile === AUDIO_PROFILE_SYNTH) return 'sine';
  return 'triangle';
}

function resolveProfilePitchShift(profile: string): number {
  if (profile === AUDIO_PROFILE_MECHANICAL) return PITCH_SHIFT_MECHANICAL;
  if (profile === AUDIO_PROFILE_SYNTH) return PITCH_SHIFT_SYNTH;
  return PITCH_SHIFT_DEFAULT;
}

function resolveHarmonicMultiplier(combo: number): number {
  const index = Math.min(HARMONIC_SCALE.length - 1, Math.max(0, (combo || 1) - 1));
  return HARMONIC_SCALE[index];
}

function computeComboRank(combo: number, label?: string): string {
  if (combo >= COMBO_OVERDRIVE_THRESHOLD) return COMBO_RANK_OVERDRIVE;
  if (combo >= COMBO_SYNC_CHAIN_THRESHOLD) return COMBO_RANK_SYNC_CHAIN;
  return label || COMBO_RANK_DEFAULT;
}

function computeAudioSynthSpec(
  kind: TactileSoundKind,
  profile: string | undefined,
  combo: number
): AudioSynthSpec | null {
  const prof = profile || DEFAULT_AUDIO_PROFILE;
  const waveA = resolveProfileWave(prof);
  const pitchShift = resolveProfilePitchShift(prof);
  const mult = resolveHarmonicMultiplier(combo);

  switch (kind) {
    case 'tick':
      return { primary: { ...TICK_ENVELOPE } };

    case 'socket':
      return {
        primary: {
          type: waveA,
          startFreq: SOCKET_BASE_START_FREQ * mult * pitchShift,
          endFreq: SOCKET_BASE_END_FREQ * mult * pitchShift,
          freqRamp: 'exponential',
          freqRampSec:
            prof === AUDIO_PROFILE_MECHANICAL
              ? SOCKET_MECHANICAL_FREQ_RAMP_SEC
              : SOCKET_DEFAULT_FREQ_RAMP_SEC,
          startGain: 0.034,
          endGain: ENVELOPE_END_GAIN,
          gainRampSec: 0.035,
          stopSec: 0.038,
        },
      };

    case 'toggle':
      return {
        primary: {
          type: 'sine',
          startFreq: TOGGLE_BASE_START_FREQ * mult,
          endFreq: TOGGLE_BASE_END_FREQ * mult,
          freqRamp: 'exponential',
          freqRampSec: 0.042,
          startGain: 0.036,
          endGain: ENVELOPE_END_GAIN,
          gainRampSec: 0.045,
          stopSec: 0.048,
        },
      };

    case 'sync':
      return { primary: { ...SYNC_PRIMARY_ENVELOPE } };

    case 'heavy':
      return {
        primary: { ...SYNC_PRIMARY_ENVELOPE },
        sub: { ...HEAVY_SUB_ENVELOPE },
      };

    case 'warn':
      return { primary: { ...WARN_ENVELOPE } };

    default:
      return null;
  }
}

function computeSignalBusGeometry(fromRect: RectLike, toRect: RectLike): SignalBusGeometry | null {
  if (!fromRect || !toRect || !fromRect.width || !toRect.width) return null;

  const x1 = fromRect.left + fromRect.width / 2;
  const y1 = fromRect.top + fromRect.height / 2;
  const x2 = toRect.left + toRect.width / 2;
  const y2 = toRect.top + toRect.height / 2;
  const midX = x2 + (x1 - x2) * SIGNAL_BUS_ELBOW_RATIO;

  const pathD =
    `M ${x1.toFixed(1)} ${y1.toFixed(1)} ` +
    `L ${midX.toFixed(1)} ${y1.toFixed(1)} ` +
    `L ${midX.toFixed(1)} ${y2.toFixed(1)} ` +
    `L ${x2.toFixed(1)} ${y2.toFixed(1)}`;

  return { x1, y1, x2, y2, midX, pathD };
}

function computeDeltaFloatSpec(
  point: Point2D,
  deltaTokens: number,
  viewportWidth: number
): DeltaFloatSpec | null {
  if (!deltaTokens) return null;

  const isSave = deltaTokens < 0;
  const leftPx = Math.max(
    DELTA_FLOAT_MIN_LEFT_PX,
    Math.min(viewportWidth - DELTA_FLOAT_RIGHT_MARGIN_PX, point.x)
  );
  const topPx = Math.max(DELTA_FLOAT_MIN_TOP_PX, point.y - DELTA_FLOAT_VERTICAL_OFFSET_PX);
  const color = isSave ? DELTA_COLOR_SAVE : DELTA_COLOR_SPEND;
  const text = `${isSave ? '' : '+'}${deltaTokens}t`;

  return { leftPx, topPx, color, text };
}

function computeScrambleFrame(
  finalText: string,
  progress: number,
  randUnit: () => number
): string {
  if (!finalText) return '';

  const clampedProgress = Math.min(1, progress);
  if (clampedProgress >= 1) return finalText;

  const lockCount = Math.floor(clampedProgress * finalText.length);
  let output = '';

  for (let i = 0; i < finalText.length; i += 1) {
    const ch = finalText[i];
    if (i < lockCount || ch === '-' || ch === ' ' || ch === '·') {
      output += ch;
    } else {
      const hexIdx = Math.floor(randUnit() * SCRAMBLE_HEX_ALPHABET.length);
      output += SCRAMBLE_HEX_ALPHABET[hexIdx];
    }
  }

  return output;
}

function stepJuicePhysics(particles: JuiceParticle[], rings: JuiceRing[]): JuiceStepResult {
  const nextRings: JuiceRing[] = [];
  for (let i = 0; i < rings.length; i += 1) {
    const ring = rings[i];
    const life = ring.life - RING_LIFE_DECAY;
    if (life <= 0) continue;
    nextRings.push({
      ...ring,
      r: ring.r + (ring.maxR - ring.r) * RING_EXPANSION_LERP,
      life,
    });
  }

  const nextParticles: JuiceParticle[] = [];
  for (let i = 0; i < particles.length; i += 1) {
    const p = particles[i];
    const life = p.life - p.decay;
    if (life <= 0) continue;
    nextParticles.push({
      ...p,
      x: p.x + p.vx,
      y: p.y + p.vy,
      vx: p.vx * PARTICLE_VELOCITY_DAMPING,
      vy: p.vy * PARTICLE_VELOCITY_DAMPING,
      life,
    });
  }

  return { particles: nextParticles, rings: nextRings };
}

function formatBudgetReadout(tokens: number, maxTokens: number, tools: number): string {
  return `${tokens.toLocaleString()} / ${maxTokens.toLocaleString()}t · ${tools} 工具`;
}

export function createCandidateTelemetryFxEngine(): TelemetryFxEngine {
  return {
    computeComboRank,
    computeAudioSynthSpec,
    computeSignalBusGeometry,
    computeDeltaFloatSpec,
    computeScrambleFrame,
    stepJuicePhysics,
    formatBudgetReadout,
  };
}

export const candidateTelemetryFxEngine: TelemetryFxEngine = createCandidateTelemetryFxEngine();
