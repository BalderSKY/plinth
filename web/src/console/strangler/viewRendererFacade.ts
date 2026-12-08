import type { ViewRenderer } from './viewRendererContract';
import { candidateViewRenderer } from './candidateViewRenderer';

export const viewRendererFacade: ViewRenderer = candidateViewRenderer;
