import { expect, test } from '@playwright/test';
import { SHOWCASE_ROUTES, expectFixtureServer, openShowcaseRoute } from './fixtures';

/** The showcase nav (S10 §4.2): one link per view; the brand goes home. */
const NAV_LINKS = [
  { label: 'OVERVIEW', route: '/' },
  { label: 'HEAD-TO-HEAD', route: '/p1/head-to-head' },
  { label: 'AUDITS', route: '/p2/audits' },
  { label: 'REPLAYS', route: '/replays' },
] as const;

function endsWith(route: string): RegExp {
  return new RegExp(`${route.replace(/[/]/g, '\\/')}$`);
}

test.describe('the showcase nav (S10 §4.2)', () => {
  test.beforeAll(async ({ request }) => {
    await expectFixtureServer(request);
  });

  test('has one link per view, and the home is the overview', async ({ page }) => {
    await openShowcaseRoute(page, SHOWCASE_ROUTES[0]);
    const links = page.locator('nav.topnav .links .nav-link');
    await expect(links).toHaveCount(NAV_LINKS.length);
    for (const { label } of NAV_LINKS) {
      await expect(links.filter({ hasText: label })).toBeVisible();
    }
  });

  for (const { label, route } of NAV_LINKS.filter((link) => link.route !== '/')) {
    test(`${label} opens ${route}`, async ({ page }) => {
      await openShowcaseRoute(page, SHOWCASE_ROUTES[0]);
      await page.locator('nav.topnav .links .nav-link').filter({ hasText: label }).click();
      await expect(page).toHaveURL(endsWith(route));
    });
  }

  test('the brand goes home', async ({ page }) => {
    await openShowcaseRoute(page, SHOWCASE_ROUTES[1]);
    await page.locator('nav.topnav a.brand').click();
    await expect(page.locator('[data-showcase-page="overview"]')).toBeVisible({ timeout: 15_000 });
  });

  test('a path with no page, such as an old /lab page, opens the overview', async ({ page }) => {
    await page.goto('/lab/bench', { waitUntil: 'domcontentloaded' });
    await expect(page.locator('[data-showcase-page="overview"]')).toBeVisible({ timeout: 15_000 });
    await expect(page).toHaveURL(endsWith('/'));
  });
});
