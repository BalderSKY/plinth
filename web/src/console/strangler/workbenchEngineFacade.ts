import type { WorkbenchEngine } from './workbenchEngineContract';
import { candidateWorkbenchEngine } from './candidateWorkbenchEngine';

export const workbenchEngineFacade: WorkbenchEngine = candidateWorkbenchEngine;
