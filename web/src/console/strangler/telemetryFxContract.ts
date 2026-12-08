/**
 * Strangler Fig Contract Boundary (Cut #5): Tactical Telemetry & FX Engine
 *
 * Hides pure telemetry/FX computations (combo rank, tactile Web Audio synth parameters,
 * SVG signal bus geometry, delta-float layout, hex scramble frames, 2D canvas particle physics,
 * and budget readout formatting), plus the browser FX host controller adapter.
 */

export type TactileSoundKind = 'tick' | 'socket' | 'toggle' | 'heavy' | 'sync' | 'warn';
export type AudioOscType = 'triangle' | 'square' | 'sine' | 'sawtooth';

export interface Point2D {
  x: number;
  y: number;
}

export interface RectLike {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface OscillatorEnvelope {
  type: AudioOscType;
  startFreq: number;
  endFreq: number;
  freqRamp: 'exponential' | 'linear';
  freqRampSec: number;
  startGain: number;
  endGain: number;
  gainRampSec: number;
  stopSec: number;
}

export interface AudioSynthSpec {
  primary: OscillatorEnvelope;
  sub?: OscillatorEnvelope;
}

export interface SignalBusGeometry {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  midX: number;
  pathD: string;
}

export interface DeltaFloatSpec {
  leftPx: number;
  topPx: number;
  color: string;
  text: string;
}

export interface JuiceParticle {
  x: number;
  y: number;
  vx: number;
  vy: number;
  size: number;
  life: number;
  decay: number;
  color: string;
  diamond: boolean;
}

export interface JuiceRing {
  x: number;
  y: number;
  r: number;
  maxR: number;
  life: number;
  color: string;
}

export interface JuiceStepResult {
  particles: JuiceParticle[];
  rings: JuiceRing[];
}

export interface TelemetryFxEngine {
  computeComboRank(combo: number, label?: string): string;
  computeAudioSynthSpec(
    kind: TactileSoundKind,
    profile: string | undefined,
    combo: number
  ): AudioSynthSpec | null;
  computeSignalBusGeometry(fromRect: RectLike, toRect: RectLike): SignalBusGeometry | null;
  computeDeltaFloatSpec(
    point: Point2D,
    deltaTokens: number,
    viewportWidth: number
  ): DeltaFloatSpec | null;
  computeScrambleFrame(finalText: string, progress: number, randUnit: () => number): string;
  stepJuicePhysics(particles: JuiceParticle[], rings: JuiceRing[]): JuiceStepResult;
  formatBudgetReadout(tokens: number, maxTokens: number, tools: number): string;
}
