import type { ReactNode } from 'react';

/**
 * Notice — an inline callout.
 *
 * Renders a `role="note"` box with a ⓘ glyph, or ✗ for an error. kind='info' says something the person should
 * know (a stopped write's spend, a file that changed on disk); kind='error' surfaces a failed request, with its rule
 * and glyph in the failed red.
 *
 * Pass `onClose` to render a compact Close button inside the notice row.
 * Without it, no close affordance is rendered.
 */
export function Notice({
  kind = 'info',
  onClose,
  children,
}: {
  kind?: 'info' | 'error';
  onClose?: () => void;
  children: ReactNode;
}) {
  return (
    <div data-notice={kind} role="note" className="rd-notice">
      <span className="rd-notice__glyph" aria-hidden="true">
        {kind === 'error' ? '✗' : 'ⓘ'}
      </span>
      <span className="rd-notice__text">{children}</span>
      {onClose && (
        <button type="button" className="rd-notice__close" onClick={onClose}>
          Close
        </button>
      )}
    </div>
  );
}
