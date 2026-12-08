import { useEffect, useRef } from 'react';
import { createLiveBridge } from './api/liveBridge';
import { bootPlinthConsole } from './console/runtime';
import { CONSOLE_SHELL_HTML } from './console/shellMarkup';

export default function App() {
  const hostRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    host.innerHTML = CONSOLE_SHELL_HTML;
    const bridge = createLiveBridge();
    const cleanup = bootPlinthConsole(bridge);
    return () => {
      cleanup();
    };
  }, []);

  return <div ref={hostRef} style={{ width: '100%', height: '100%' }} />;
}
