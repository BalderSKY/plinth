import type { SimulatorClock, SimulatorEngine } from './simulatorEngineContract';
import { candidateSimulatorEngine } from './candidateSimulatorEngine';

export function createBrowserSimulatorClock(): SimulatorClock {
  return {
    nextRevision: () =>
      'rev-' + Math.floor(0x10000000 + Math.random() * 0x8fffffff).toString(16) + 'e9',
    nextManifestHash: () =>
      'sha256:' + Math.floor(0x10000000 + Math.random() * 0x8fffffff).toString(16),
    formatTimeHHMMSS: () => new Date().toTimeString().split(' ')[0] ?? '00:00:00',
    formatEventTs: () => {
      const now = new Date();
      return (
        (now.toTimeString().split(' ')[0] ?? '00:00:00') +
        '.' +
        String(now.getMilliseconds()).padStart(3, '0')
      );
    },
  };
}

export const simulatorEngineFacade: SimulatorEngine = candidateSimulatorEngine;
