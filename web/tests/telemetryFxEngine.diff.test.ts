import { describe, expect, test } from 'bun:test';
import type {
  JuiceParticle,
  JuiceRing,
  TactileSoundKind,
} from '../src/console/strangler/telemetryFxContract';
import { telemetryFxFacade as fx } from '../src/console/strangler/telemetryFxFacade';

function createRng(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function pick<T>(rng: () => number, items: readonly T[]): T {
  return items[Math.floor(rng() * items.length)]!;
}

const SOUND_KINDS: TactileSoundKind[] = ['tick', 'socket', 'toggle', 'heavy', 'sync', 'warn'];
const PROFILES = ['babylonia', 'mechanical', 'synth', undefined, 'other'] as const;

describe('TelemetryFxEngine Deep Module Contract & Invariants', () => {
  test('Combo rank, audio synth envelopes, signal bus geometry, delta float, scramble & physics are locked', () => {
    expect(fx.computeComboRank(2, 'ALIGN')).toBe('ALIGN');
    expect(fx.computeComboRank(2)).toBe('LOCKED');
    expect(fx.computeComboRank(4, 'ALIGN')).toBe('SYNC CHAIN');
    expect(fx.computeComboRank(6, 'ALIGN')).toBe('OVERDRIVE');

    const heavy = fx.computeAudioSynthSpec('heavy', 'babylonia', 3);
    expect(heavy?.primary.startFreq).toBe(440);
    expect(heavy?.sub?.startFreq).toBe(145);

    const geom = fx.computeSignalBusGeometry(
      { left: 100, top: 200, width: 40, height: 20 },
      { left: 10, top: 50, width: 30, height: 30 }
    );
    expect(geom).toEqual({
      x1: 120,
      y1: 210,
      x2: 25,
      y2: 65,
      midX: 25 + (120 - 25) * 0.24,
      pathD: 'M 120.0 210.0 L 47.8 210.0 L 47.8 65.0 L 25.0 65.0',
    });
    expect(
      fx.computeSignalBusGeometry(
        { left: 0, top: 0, width: 0, height: 10 },
        { left: 10, top: 10, width: 10, height: 10 }
      )
    ).toBeNull();

    expect(fx.computeDeltaFloatSpec({ x: 10, y: 20 }, -350, 1440)).toEqual({
      leftPx: 40,
      topPx: 44,
      color: 'var(--emerald)',
      text: '-350t',
    });
    expect(fx.computeDeltaFloatSpec({ x: 2000, y: 100 }, 450, 1440)).toEqual({
      leftPx: 1380,
      topPx: 92,
      color: 'var(--amber)',
      text: '+450t',
    });
    expect(fx.computeDeltaFloatSpec({ x: 100, y: 100 }, 0, 1440)).toBeNull();

    expect(fx.computeScrambleFrame('rev-7b03107d', 1, () => 0)).toBe('rev-7b03107d');
    expect(fx.computeScrambleFrame('rev-7b03', 0.5, () => 0)).toBe('rev-0000');

    expect(fx.formatBudgetReadout(2521, 4000, 6)).toBe('2,521 / 4,000t · 6 工具');
  });

  test('Deterministic physics, audio, and scramble invariants across 150 seeded runs', () => {
    const runPass = () => {
      const rng = createRng(0xf00dbaad);
      const out: string[] = [];
      for (let i = 0; i < 150; i++) {
        const combo = Math.floor(rng() * 10);
        const label = pick(rng, [undefined, '', 'SOCKET', 'SYNC']);
        const kind = pick(rng, SOUND_KINDS);
        const prof = pick(rng, PROFILES);
        const r1 = { left: rng() * 1200, top: rng() * 800, width: rng() > 0.1 ? rng() * 100 + 1 : 0, height: rng() * 60 };
        const r2 = { left: rng() * 1200, top: rng() * 800, width: rng() > 0.1 ? rng() * 100 + 1 : 0, height: rng() * 60 };
        const particles: JuiceParticle[] = Array.from({ length: Math.floor(rng() * 5) }, (_, k) => ({
          x: rng() * 500,
          y: rng() * 500,
          vx: (rng() - 0.5) * 6,
          vy: (rng() - 0.5) * 6,
          size: 3,
          life: rng(),
          decay: 0.05 + rng() * 0.2,
          color: '#E11D3F',
          diamond: k % 2 === 0,
        }));
        const rings: JuiceRing[] = Array.from({ length: Math.floor(rng() * 3) }, () => ({
          x: rng() * 500,
          y: rng() * 500,
          r: rng() * 20,
          maxR: 34,
          life: rng(),
          color: '#2DD4A0',
        }));
        out.push(
          JSON.stringify({
            rank: fx.computeComboRank(combo, label),
            synth: fx.computeAudioSynthSpec(kind, prof, combo),
            geom: fx.computeSignalBusGeometry(r1, r2),
            step: fx.stepJuicePhysics(particles, rings),
            budget: fx.formatBudgetReadout(i * 37, 12000, i % 40),
          })
        );
      }
      return out;
    };
    expect(runPass()).toEqual(runPass());
  });
});
