import type { CatalogRegistry } from './catalogRegistryContract';
import { candidateCatalogRegistry } from './candidateCatalogRegistry';

export const catalogRegistryFacade: CatalogRegistry = candidateCatalogRegistry;
