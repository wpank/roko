import { StrictMode, Suspense, lazy } from 'react';
import { createRoot } from 'react-dom/client';
import { BrowserRouter, Navigate, Routes, Route } from 'react-router';
import ErrorBoundary from './components/ErrorBoundary';
import AppShell from './components/AppShell';
import './styles/rosedust.css';
import './styles/typography.css';
import './styles/animations.css';
import './styles/motion.css';
import './styles/interactions.css';
import './styles/loading.css';
import './styles/ambient.css';
import './styles/scrollbar.css';
import './styles/focus.css';
import './styles/gradient-borders.css';

// The showcase (S10 §4.2), R1: replay-only views of one recorded bundle.
const Overview = lazy(() => import('./pages/showcase/Overview'));
const HeadToHead = lazy(() => import('./pages/showcase/HeadToHead'));
const AuditLottery = lazy(() => import('./pages/showcase/AuditLottery'));
const Replays = lazy(() => import('./pages/showcase/Replays'));
const ReplayView = lazy(() => (
  import('./pages/showcase/Replays').then((module) => ({ default: module.ReplayView }))
));
// The passphrase login of showcase mode (S10 §4.2), outside the shell: no nav before a session.
const Login = lazy(() => import('./pages/showcase/Login'));

// Fixture-only harness routes (S10 §7). The condition is replaced at build time, so a build
// without VITE_ALLOW_FIXTURES=1 compiles the import out.
const FixtureRoutes =
  import.meta.env.MODE !== 'production' && import.meta.env.VITE_ALLOW_FIXTURES === '1'
    ? lazy(() => import('./showcase/fixtureRoutes'))
    : null;

function RouteLoading() {
  return (
    <div className="route-loading progressive-reveal">
      {/* Fake nav row */}
      <div className="route-loading__nav">
        <div className="skeleton route-loading__nav-pill" />
        <div className="skeleton route-loading__nav-pill" style={{ width: 96 }} />
        <div className="skeleton route-loading__nav-pill" style={{ width: 56 }} />
      </div>

      {/* Fake header */}
      <div className="route-loading__header">
        <div className="skeleton skeleton-circle" />
        <div className="skeleton skeleton-title" />
      </div>

      {/* Fake mosaic stats */}
      <div className="route-loading__mosaic">
        {Array.from({ length: 4 }, (_, i) => (
          <div key={i} className="route-loading__mosaic-cell">
            <div className="skeleton skeleton-text" style={{ width: '50%' }} />
            <div className="skeleton skeleton-title" style={{ width: '70%' }} />
          </div>
        ))}
      </div>

      {/* Fake body lines */}
      <div className="route-loading__body">
        <div className="skeleton-card skeleton" />
        <div className="route-loading__row">
          <div className="skeleton skeleton-text" style={{ width: '40%' }} />
          <div className="skeleton skeleton-text" style={{ width: '25%' }} />
        </div>
        <div className="skeleton skeleton-text" style={{ width: '80%' }} />
        <div className="skeleton skeleton-text" style={{ width: '55%' }} />
      </div>
    </div>
  );
}

// Derive the router basename from Vite's BASE_URL.
// In a production build (base: '/demo/') this resolves to '/demo'.
// In the dev server (base: '/') this resolves to '/', keeping Playwright specs unchanged.
const routerBasename = import.meta.env.BASE_URL.replace(/\/$/, '') || '/';

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <BrowserRouter basename={routerBasename}>
      <ErrorBoundary>
        <Suspense fallback={<RouteLoading />}>
          <Routes>
            {FixtureRoutes && <Route path="__fixtures/*" element={<FixtureRoutes />} />}
            <Route path="login" element={<Login />} />
            <Route element={<AppShell />}>
              {/* The showcase (S10 §4.2): measured claims at the home. */}
              <Route index element={<Overview />} />
              <Route path="p1/head-to-head" element={<HeadToHead />} />
              <Route path="p2/audits" element={<AuditLottery />} />
              <Route path="replays" element={<Replays />} />
              <Route path="replay/:bundleId" element={<ReplayView />} />
            </Route>
            {/* No other pages: a path with none (an old lab bookmark, a typo) opens the overview. */}
            <Route path="*" element={<Navigate to="/" replace />} />
          </Routes>
        </Suspense>
      </ErrorBoundary>
    </BrowserRouter>
  </StrictMode>,
);
