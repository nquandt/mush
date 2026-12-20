import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './tokens.css';
import './app.css';
import { takeToken } from './api';
import { applyTheme } from './util';
import App from './App';
import { StoreProvider } from './store';

applyTheme();
takeToken();

async function start() {
  // Dev only: `npm run dev`, then open http://localhost:5173/?mock to see the UI without the server.
  // Vite removes this branch (and the mock module) from the production build.
  if (import.meta.env.DEV && new URLSearchParams(location.search).has('mock')) {
    const { installMock } = await import('./mock');
    installMock();
  }
  createRoot(document.getElementById('root')!).render(
    <StrictMode>
      <StoreProvider>
        <App />
      </StoreProvider>
    </StrictMode>,
  );
}

start();
