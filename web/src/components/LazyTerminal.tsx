import { lazy } from 'react';

// xterm is the biggest dependency: load it only when a shell opens.
export const LazyTerminal = lazy(() => import('./Terminal'));
