import type {
  JuiceParticle,
  JuiceRing,
  OscillatorEnvelope,
  Point2D,
  TactileSoundKind,
  TelemetryFxEngine,
} from './telemetryFxContract';
import { candidateTelemetryFxEngine } from './candidateTelemetryFxEngine';
import type { ConsoleUiState, HarnessMeta } from './catalogRegistryContract';

export const telemetryFxFacade: TelemetryFxEngine = candidateTelemetryFxEngine;

export interface TelemetryFxHostDeps {
  ui: ConsoleUiState;
  harnessMeta: HarnessMeta[];
  renderHarnessRail: () => void;
  showToast: (msg: string, level?: 'ok' | 'warn') => void;
}

function scheduleOscillator(ctx: AudioContext, now: number, env: OscillatorEnvelope): void {
  const osc = ctx.createOscillator();
  const gain = ctx.createGain();
  osc.connect(gain);
  gain.connect(ctx.destination);
  osc.type = env.type;
  osc.frequency.setValueAtTime(env.startFreq, now);
  if (env.freqRamp === 'linear') {
    osc.frequency.linearRampToValueAtTime(env.endFreq, now + env.freqRampSec);
  } else {
    osc.frequency.exponentialRampToValueAtTime(env.endFreq, now + env.freqRampSec);
  }
  gain.gain.setValueAtTime(env.startGain, now);
  gain.gain.exponentialRampToValueAtTime(env.endGain, now + env.gainRampSec);
  osc.start(now);
  osc.stop(now + env.stopSec);
}

export function createTelemetryFxController(
  deps: TelemetryFxHostDeps,
  engine: TelemetryFxEngine = telemetryFxFacade
) {
  const { ui, harnessMeta, renderHarnessRail, showToast } = deps;
  const juiceState: {
    combo: number;
    comboTimer: ReturnType<typeof setTimeout> | null;
    particles: JuiceParticle[];
    rings: JuiceRing[];
    rafId: number | null;
  } = {
    combo: 0,
    comboTimer: null,
    particles: [],
    rings: [],
    rafId: null,
  };
  let audioCtx: AudioContext | null = null;
  let displayedTokens = 2946;
  let tokenAnimFrame: number | null = null;

  function getElCenter(el: Element | Point2D | null | undefined): Point2D {
    if (!el || !('getBoundingClientRect' in el)) {
      return { x: window.innerWidth * 0.5, y: window.innerHeight * 0.4 };
    }
    const r = el.getBoundingClientRect();
    if (!r.width && !r.height) {
      return { x: window.innerWidth * 0.5, y: window.innerHeight * 0.4 };
    }
    return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
  }

  function registerActionCombo(label?: string): void {
    if (!ui.juiceOn || ui.motionLevel === 'reduced') return;
    juiceState.combo += 1;
    if (juiceState.comboTimer) clearTimeout(juiceState.comboTimer);
    juiceState.comboTimer = setTimeout(() => {
      juiceState.combo = 0;
      const hud = document.getElementById('combo-hud');
      if (hud) hud.classList.remove('active', 'bump');
    }, 2200);

    if (juiceState.combo >= 2) {
      const hud = document.getElementById('combo-hud');
      const numEl = document.getElementById('combo-num');
      const rankEl = document.getElementById('combo-rank');
      const barEl = document.getElementById('combo-bar-fill');
      if (hud && numEl && rankEl) {
        numEl.textContent = `x${juiceState.combo}`;
        rankEl.textContent = engine.computeComboRank(juiceState.combo, label);
        hud.classList.add('active');
        hud.classList.remove('bump');
        void hud.offsetWidth;
        hud.classList.add('bump');
        setTimeout(() => hud.classList.remove('bump'), 120);
        if (barEl && barEl.animate) {
          barEl.animate([{ transform: 'scaleX(1)' }, { transform: 'scaleX(0)' }], {
            duration: 2200,
            easing: 'linear',
            fill: 'forwards',
          });
        }
      }
    }
  }

  function stepJuiceCanvas(): void {
    const cvs = document.getElementById('fx-canvas') as HTMLCanvasElement | null;
    if (!cvs) {
      juiceState.rafId = null;
      return;
    }
    const ctx = cvs.getContext('2d');
    if (!ctx) {
      juiceState.rafId = null;
      return;
    }
    ctx.clearRect(0, 0, cvs.width, cvs.height);

    const stepped = engine.stepJuicePhysics(juiceState.particles, juiceState.rings);
    juiceState.particles = stepped.particles;
    juiceState.rings = stepped.rings;

    for (const rg of juiceState.rings) {
      ctx.save();
      ctx.globalAlpha = rg.life * 0.65;
      ctx.strokeStyle = rg.color;
      ctx.lineWidth = 1.4;
      ctx.beginPath();
      ctx.arc(rg.x, rg.y, rg.r, 0, Math.PI * 2);
      ctx.stroke();
      ctx.restore();
    }

    for (const p of juiceState.particles) {
      ctx.save();
      ctx.globalAlpha = p.life;
      ctx.fillStyle = p.color;
      ctx.translate(p.x, p.y);
      if (p.diamond) ctx.rotate(Math.PI / 4);
      ctx.fillRect(-p.size / 2, -p.size / 2, p.size, p.size);
      ctx.restore();
    }

    if (juiceState.particles.length > 0 || juiceState.rings.length > 0) {
      juiceState.rafId = requestAnimationFrame(stepJuiceCanvas);
    } else {
      juiceState.rafId = null;
    }
  }

  function spawnTactileSparks(
    elOrPt: Element | Point2D | null | undefined,
    color?: string,
    count = 8
  ): void {
    if (!ui.juiceOn || ui.motionLevel === 'reduced') return;
    const cvs = document.getElementById('fx-canvas') as HTMLCanvasElement | null;
    if (!cvs) return;
    const pt = elOrPt && 'x' in elOrPt && typeof elOrPt.x === 'number' ? elOrPt : getElCenter(elOrPt);
    const col =
      color || getComputedStyle(document.documentElement).getPropertyValue('--red').trim() || '#E11D3F';

    for (let i = 0; i < count; i++) {
      const angle = (Math.PI * 2 * i) / count + (Math.random() - 0.5) * 0.55;
      const speed = 1.8 + Math.random() * 3.4;
      juiceState.particles.push({
        x: pt.x,
        y: pt.y,
        vx: Math.cos(angle) * speed,
        vy: Math.sin(angle) * speed,
        size: 2.2 + Math.random() * 2.2,
        life: 1,
        decay: 0.045 + Math.random() * 0.025,
        color: col,
        diamond: i % 2 === 0,
      });
    }
    juiceState.rings.push({ x: pt.x, y: pt.y, r: 4, maxR: 26 + count, life: 1, color: col });

    if (!juiceState.rafId) {
      if (cvs.width !== window.innerWidth || cvs.height !== window.innerHeight) {
        cvs.width = window.innerWidth;
        cvs.height = window.innerHeight;
      }
      juiceState.rafId = requestAnimationFrame(stepJuiceCanvas);
    }
  }

  function spawnDeltaFloat(
    elOrPt: Element | Point2D | null | undefined,
    deltaTokens: number
  ): void {
    if (!ui.juiceOn || ui.motionLevel === 'reduced' || !deltaTokens) return;
    const pt = elOrPt && 'x' in elOrPt && typeof elOrPt.x === 'number' ? elOrPt : getElCenter(elOrPt);
    const spec = engine.computeDeltaFloatSpec(pt, deltaTokens, window.innerWidth);
    if (!spec) return;
    const node = document.createElement('div');
    node.className = 'delta-float';
    node.style.left = `${spec.leftPx}px`;
    node.style.top = `${spec.topPx}px`;
    node.style.color = spec.color;
    node.textContent = spec.text;
    document.body.appendChild(node);
    setTimeout(() => {
      if (node.parentNode) node.parentNode.removeChild(node);
    }, 880);
  }

  function triggerChassisRecoil(): void {
    if (!ui.juiceOn || ui.motionLevel === 'reduced') return;
    const col = document.getElementById('center-column');
    if (!col) return;
    col.classList.remove('recoil');
    void col.offsetWidth;
    col.classList.add('recoil');
  }

  function triggerStageAperture(): void {
    if (!ui.juiceOn || ui.motionLevel === 'reduced') return;
    const ap = document.getElementById('stage-aperture');
    if (!ap) return;
    ap.classList.remove('flashing');
    void ap.offsetWidth;
    ap.classList.add('flashing');
  }

  function triggerBudgetSurge(): void {
    if (!ui.juiceOn || ui.motionLevel === 'reduced') return;
    const bc = document.getElementById('budget-core');
    if (!bc) return;
    bc.classList.remove('surging');
    void bc.offsetWidth;
    bc.classList.add('surging');
    setTimeout(() => bc.classList.remove('surging'), 520);
  }

  function pulseHostResonance(harnessName: string): void {
    ui.resonatingHost = harnessName;
    renderHarnessRail();
    setTimeout(() => {
      if (ui.resonatingHost === harnessName) {
        ui.resonatingHost = null;
        renderHarnessRail();
      }
    }, 560);
  }

  function fireSignalBus(fromEl: Element | null, toEl: Element | null, color?: string): void {
    if (!ui.signalBusOn || ui.motionLevel === 'reduced') return;
    try {
      const svg = document.getElementById('signal-bus-overlay');
      if (!svg || !fromEl || !toEl) return;
      const geom = engine.computeSignalBusGeometry(
        fromEl.getBoundingClientRect(),
        toEl.getBoundingClientRect()
      );
      if (!geom) return;
      const strokeCol = color || 'var(--red)';
      const ns = 'http://www.w3.org/2000/svg';
      const g = document.createElementNS(ns, 'g');

      const trace = document.createElementNS(ns, 'path');
      trace.setAttribute('d', geom.pathD);
      trace.setAttribute('class', 'bus-trace');
      trace.setAttribute('stroke', strokeCol);
      trace.style.opacity = '0.28';

      const pkt = document.createElementNS(ns, 'path');
      pkt.setAttribute('d', geom.pathD);
      pkt.setAttribute('class', 'bus-packet');
      pkt.setAttribute('stroke', strokeCol);
      pkt.style.color = strokeCol;

      g.appendChild(trace);
      g.appendChild(pkt);
      svg.appendChild(g);

      const len = pkt.getTotalLength ? pkt.getTotalLength() : 280;
      const segLen = Math.min(54, Math.max(22, len * 0.18));
      pkt.style.strokeDasharray = `${segLen} ${len + segLen}`;
      pkt.style.strokeDashoffset = `${segLen}`;

      if (pkt.animate) {
        pkt.animate(
          [
            { strokeDashoffset: segLen, opacity: 1 },
            { strokeDashoffset: -len, opacity: 0.9 },
          ],
          { duration: 380, easing: 'cubic-bezier(0.22, 1, 0.36, 1)', fill: 'forwards' }
        );
        trace.animate([{ opacity: 0.36 }, { opacity: 0 }], {
          duration: 480,
          easing: 'ease-out',
          fill: 'forwards',
        });
      }

      setTimeout(() => {
        const ring = document.createElementNS(ns, 'circle');
        ring.setAttribute('cx', geom.x2.toFixed(1));
        ring.setAttribute('cy', geom.y2.toFixed(1));
        ring.setAttribute('r', '7');
        ring.setAttribute('class', 'bus-impact');
        ring.setAttribute('stroke', strokeCol);
        g.appendChild(ring);
      }, 290);

      setTimeout(() => {
        if (g.parentNode) g.parentNode.removeChild(g);
      }, 780);
    } catch {
      // ignore SVG errors
    }
  }

  function fireFanoutToAllHosts(originEl: Element | null, color?: string): void {
    if (!ui.signalBusOn || ui.motionLevel === 'reduced') return;
    const src = originEl || document.getElementById('sync-core-btn');
    if (!src) return;
    harnessMeta.forEach((m, idx) => {
      setTimeout(() => {
        const target = document.querySelector(`[data-harness-rail="${m.harness}"] .rail-btn`);
        if (target) fireSignalBus(src, target, color || '#2DD4A0');
        pulseHostResonance(m.harness);
      }, idx * 48);
    });
  }

  function playTactileSound(kind: TactileSoundKind): void {
    if (!ui.soundOn) return;
    try {
      const AC =
        window.AudioContext ||
        (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (!AC) return;
      if (!audioCtx) audioCtx = new AC();
      if (audioCtx.state === 'suspended') audioCtx.resume().catch(() => {});
      const spec = engine.computeAudioSynthSpec(kind, ui.audioProfile, juiceState.combo);
      if (!spec) return;
      const now = audioCtx.currentTime;
      scheduleOscillator(audioCtx, now, spec.primary);
      if (spec.sub) scheduleOscillator(audioCtx, now, spec.sub);
    } catch {
      // ignore Web Audio restrictions
    }
  }

  function toggleSoundFx(): void {
    ui.soundOn = !ui.soundOn;
    const btn = document.getElementById('sound-toggle-btn');
    if (btn) btn.style.opacity = ui.soundOn ? '1' : '0.45';
    showToast(ui.soundOn ? '精密机械微声效已开启' : '已静音微声效');
    if (ui.soundOn) playTactileSound('socket');
  }

  function updateFilterGlideBar(): void {
    const seg = document.getElementById('quick-filter-seg');
    const bar = document.getElementById('filter-glide-bar');
    if (!seg || !bar) return;
    const active = seg.querySelector('.filter-tab.active') as HTMLElement | null;
    if (!active) {
      bar.style.opacity = '0';
      return;
    }
    bar.style.opacity = '1';
    bar.style.width = `${active.offsetWidth}px`;
    bar.style.transform = `translateX(${active.offsetLeft}px)`;
  }

  function updateViewGlidePill(): void {
    const pill = document.getElementById('view-glide-pill');
    const btn = document.getElementById(
      ui.viewMode === 'matrix' ? 'view-matrix-btn' : 'view-cards-btn'
    ) as HTMLElement | null;
    if (!pill || !btn) return;
    pill.style.width = `${btn.offsetWidth}px`;
    pill.style.transform = `translateX(${btn.offsetLeft - 2}px)`;
  }

  function scrambleTelemetryEl(el: Element | null, finalText: string): void {
    if (!el || !finalText) return;
    if (el.getAttribute('data-settled') === finalText) {
      el.textContent = finalText;
      return;
    }
    el.setAttribute('data-settled', finalText);
    const start = performance.now();
    const dur = 190;
    function frame(now: number): void {
      const p = Math.min(1, (now - start) / dur);
      el!.textContent = engine.computeScrambleFrame(finalText, p, Math.random);
      if (p < 1) requestAnimationFrame(frame);
      else el!.textContent = finalText;
    }
    requestAnimationFrame(frame);
  }

  function setDockEcho(msg: string): void {
    const el = document.getElementById('dock-live-echo');
    if (!el) return;
    el.innerHTML = msg;
    el.classList.remove('echo-flash');
    void el.offsetWidth;
    el.classList.add('echo-flash');
  }

  function triggerProjectionScan(): void {
    const el = document.getElementById('projection-scanline');
    if (!el) return;
    el.classList.remove('sweeping');
    void el.offsetWidth;
    el.classList.add('sweeping');
  }

  function animateBudgetReadout(targetTokens: number, maxTokens: number, tools: number): void {
    if (tokenAnimFrame) cancelAnimationFrame(tokenAnimFrame);
    const startVal = displayedTokens;
    const diff = targetTokens - startVal;
    if (Math.abs(diff) < 2) {
      displayedTokens = targetTokens;
      const el = document.getElementById('budget-readout');
      if (el) el.textContent = engine.formatBudgetReadout(targetTokens, maxTokens, tools);
      return;
    }
    const startTime = performance.now();
    const duration = 320;
    function step(now: number): void {
      const t = Math.min(1, (now - startTime) / duration);
      const ease = 1 - Math.pow(1 - t, 3);
      const cur = Math.round(startVal + diff * ease);
      displayedTokens = cur;
      const el = document.getElementById('budget-readout');
      if (el) el.textContent = engine.formatBudgetReadout(cur, maxTokens, tools);
      if (t < 1) tokenAnimFrame = requestAnimationFrame(step);
    }
    tokenAnimFrame = requestAnimationFrame(step);
  }

  return {
    getElCenter,
    registerActionCombo,
    spawnTactileSparks,
    spawnDeltaFloat,
    triggerChassisRecoil,
    triggerStageAperture,
    triggerBudgetSurge,
    fireFanoutToAllHosts,
    playTactileSound,
    toggleSoundFx,
    pulseHostResonance,
    updateFilterGlideBar,
    updateViewGlidePill,
    fireSignalBus,
    scrambleTelemetryEl,
    setDockEcho,
    triggerProjectionScan,
    animateBudgetReadout,
  };
}
