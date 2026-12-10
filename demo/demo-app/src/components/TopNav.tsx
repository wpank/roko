import { useCallback, useEffect, useRef, useState } from 'react';
import { NavLink, Link, useLocation } from 'react-router';
import Tooltip from './Tooltip';
import './TopNav.css';

interface NavItem {
  to: string;
  label: string;
  full: string;
  /** Active only on this exact path. */
  end?: boolean;
}

/** The showcase (S10 §4.2): its measured claims, one link per view. */
const NAV_LINKS: NavItem[] = [
  { to: '/', label: 'OVERVIEW', full: 'Measured claims: overview', end: true },
  { to: '/p1/head-to-head', label: 'HEAD-TO-HEAD', full: 'Cheap + harness vs frontier-direct' },
  { to: '/p2/audits', label: 'AUDITS', full: 'M4 audit lottery' },
  { to: '/replays', label: 'REPLAYS', full: 'Recorded bundles' },
];

interface IndicatorStyle {
  left: number;
  width: number;
}

export default function TopNav() {
  const [scrolled, setScrolled] = useState(false);
  const [indicator, setIndicator] = useState<IndicatorStyle | null>(null);
  const linksRef = useRef<HTMLDivElement>(null);
  const location = useLocation();

  // Scroll shadow detection
  useEffect(() => {
    const onScroll = () => setScrolled(window.scrollY > 4);
    window.addEventListener('scroll', onScroll, { passive: true });
    onScroll();
    return () => window.removeEventListener('scroll', onScroll);
  }, []);

  // Morphing indicator: track active tab rect
  const updateIndicator = useCallback(() => {
    if (!linksRef.current) return;
    const active = linksRef.current.querySelector<HTMLElement>('.nav-link.active');
    if (active) {
      const containerRect = linksRef.current.getBoundingClientRect();
      const activeRect = active.getBoundingClientRect();
      setIndicator({
        left: activeRect.left - containerRect.left,
        width: activeRect.width,
      });
    } else {
      setIndicator(null);
    }
  }, []);

  useEffect(() => {
    updateIndicator();
  }, [location.pathname, updateIndicator]);

  // Re-measure on resize
  useEffect(() => {
    window.addEventListener('resize', updateIndicator);
    return () => window.removeEventListener('resize', updateIndicator);
  }, [updateIndicator]);

  return (
    <nav className={`topnav${scrolled ? ' scrolled' : ''}`} role="navigation" aria-label="Main navigation">
      <Link to="/" className="brand" style={{ textDecoration: 'none' }}>
        <span className="mark" aria-hidden="true" />
        <span className="brand-text">{'\u2308'} NUNCHI {'\u230B'}</span>
      </Link>

      <span className="nav-sep" aria-hidden="true">{'\u2502'}</span>

      <div className="links" ref={linksRef}>
        {/* Morphing indicator pill */}
        {indicator && (
          <span
            className="nav-indicator"
            style={{
              transform: `translateX(${indicator.left}px)`,
              width: `${indicator.width}px`,
            }}
          />
        )}

        {NAV_LINKS.map((l, i) => (
          <Tooltip content={l.full} placement="bottom" key={l.to}>
            <NavLink
              to={l.to}
              end={l.end}
              className={({ isActive }) => `nav-link${isActive ? ' active' : ''}`}
              style={{ animationDelay: `${i * 40}ms` }}
            >
              {({ isActive }) => (
                <span className="nav-link-inner">
                  {isActive ? `\u25B8 ${l.label} \u25C2` : l.label}
                </span>
              )}
            </NavLink>
          </Tooltip>
        ))}
      </div>
    </nav>
  );
}
