// @vitest-environment jsdom
/**
 * Acceptance: the Notice and the alert row's info severity share a glyph and an accent, and no alert glyph looks
 * like a close button.
 * From plans/portal-programme/08d-portal-legibility/accept/.
 */
import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render } from '@testing-library/react';
import { Notice } from '@/components/primitives/Notice';
import { AlertBand } from '@/components/shell/AlertBand';
import { textOf } from '@/test/dom';

afterEach(() => cleanup());

const band = () => document.querySelector('[data-region="alert"]');
const light = () => band()?.querySelector('.rk-led')?.getAttribute('data-state') ?? null;

describe('Notice', () => {
  it('renders the info notice with its glyph and text', () => {
    render(<Notice>The plan’s file changed on disk.</Notice>);
    const note = document.querySelector('[data-notice="info"]');
    expect(note?.getAttribute('role')).toBe('note');
    expect(note?.classList.contains('rd-notice')).toBe(true);
    expect(textOf(note)).toBe('ⓘThe plan’s file changed on disk.');
  });
});

describe('info alerts', () => {
  it('draws the info alert with a plain grey light', () => {
    render(
      <AlertBand
        alert={{ key: 'k', severity: 'info', text: 'The plan’s file changed on disk.', actions: [] }}
        onAction={() => {}}
        onDismiss={() => {}}
      />,
    );
    expect(band()?.getAttribute('data-severity')).toBe('info');
    expect(light()).toBe('still');
  });

  it('marks each severity with a light, never a mark that looks like the close key', () => {
    for (const [severity, signal] of [['error', 'fail'], ['warning', 'you'], ['info', 'still']] as const) {
      render(<AlertBand alert={{ key: 'k', severity, text: 't', actions: [] }} onAction={() => {}} onDismiss={() => {}} />);
      expect(light()).toBe(signal);
      expect(textOf(band()!.firstElementChild)).toBe('');
      cleanup();
    }
  });
});
