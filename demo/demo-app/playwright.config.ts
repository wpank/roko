import { defineConfig, devices } from '@playwright/test';

export default defineConfig({
  testDir: './e2e/showcase',
  timeout: 60_000,
  retries: 1,
  forbidOnly: !!process.env.CI,
  use: {
    baseURL: 'http://localhost:5173',
    headless: true,
    screenshot: 'only-on-failure',
    trace: 'retain-on-failure',
  },
  projects: [
    {
      // S10 §7: the dev server with VITE_ALLOW_FIXTURES=1, serving the fixture bundles of
      // e2e/showcase/bundles at /bundles/. Projects that need another web server (vite
      // preview, roko serve, a remote URL) get their own config file.
      name: 'showcase-fixture',
      // Specs against a running `roko serve` have their own config (and web server). fly-smoke
      // needs SHOWCASE_PASSPHRASE and its own config (playwright.fly-smoke.config.ts, task 9338).
      testIgnore: ['**/auth-gate.spec.ts', '**/serve-manifest.spec.ts', '**/fly-smoke.spec.ts'],
      use: { ...devices['Desktop Chrome'] },
    },
  ],
  webServer: {
    command: 'npm run dev',
    port: 5173,
    reuseExistingServer: true,
    timeout: 30_000,
    env: { VITE_ALLOW_FIXTURES: '1' },
  },
});
