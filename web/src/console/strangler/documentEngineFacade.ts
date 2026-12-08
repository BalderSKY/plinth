import type { DocumentEngine } from './documentEngineContract';
import { candidateDocumentEngine } from './candidateDocumentEngine';

export const documentEngineFacade: DocumentEngine = candidateDocumentEngine;
