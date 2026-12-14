import { Suspense, lazy, useEffect, useMemo } from 'react';
import { Outlet, useNavigate } from 'react-router';
import Grain from './Grain';
import Curtain from './Curtain';
import ScrollTrack from './ScrollTrack';
import TopNav from './TopNav';
import HelpOverlay from './HelpOverlay';
import ComponentErrorBoundary from './design/ComponentErrorBoundary';
import { useKeyboardShortcuts, useHelpOverlay, type ShortcutDef } from '../hooks/useKeyboardShortcuts';

const LazyHeroParticleField = lazy(() => import('./HeroParticleField'));

export default function AppShell() {
  const navigate = useNavigate();
  const help = useHelpOverlay();

  // Global keyboard shortcuts (E4/E5)
  const shortcuts = useMemo<ShortcutDef[]>(() => [
    { keys: '?', description: 'Show keyboard shortcuts', category: 'General', action: help.toggle },
    { keys: 'Ctrl+/', description: 'Show keyboard shortcuts', category: 'General', action: help.toggle },
    { keys: 'Escape', description: 'Close overlay / modal', category: 'General', action: help.close },
    { keys: 'g o', description: 'Go to the showcase overview', category: 'Navigation', action: () => navigate('/') },
  ], [help.toggle, help.close, navigate]);

  useKeyboardShortcuts(shortcuts);

  useEffect(() => {
    const io = new IntersectionObserver(
      (entries) => {
        entries.forEach((e) => {
          if (e.isIntersecting) {
            e.target.classList.add('in');
            io.unobserve(e.target);
          }
        });
      },
      { threshold: 0.18 },
    );
    document.querySelectorAll('.reveal').forEach((el) => io.observe(el));
    return () => io.disconnect();
  }, []);

  return (
    <>
      <a href="#main-content" className="skip-to-content">
        Skip to content
      </a>
      <Grain />
      <ComponentErrorBoundary name="HeroParticleField">
        <Suspense fallback={null}>
          <LazyHeroParticleField />
        </Suspense>
      </ComponentErrorBoundary>
      <Curtain />
      <ScrollTrack />
      <TopNav />
      <main id="main-content" role="main" aria-label="Page content" className="app-frame" style={{ paddingTop: 48, position: 'relative', zIndex: 1, minHeight: '100vh' }}>
        <Outlet />
      </main>
      <HelpOverlay open={help.open} onClose={help.close} shortcuts={shortcuts} />
    </>
  );
}
