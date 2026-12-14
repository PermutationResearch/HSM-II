import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium, launchOptions } from './playwright-env.mjs';
const dir = mkdtempSync(join(tmpdir(), 'shell-settings-'));
const base = 'http://127.0.0.1:8138';
const server = spawn(process.execPath, ['server.mjs'], { cwd: new URL('..', import.meta.url), env: { ...process.env, PORT: '8138', RPC_DISABLED: '1', CAPTURE_DB_PATH: '', ISSUER_REGISTRY_PATH: '', STATE_PATH: join(dir, 'state.json') }, stdio: 'ignore' });
let browser;
try {
  let ready = false;
  for (let i = 0; i < 50; i++) {
    try { if ((await fetch(base)).ok) { ready = true; break; } } catch {}
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.ok(ready, 'fixture server started');
  browser = await chromium.launch(launchOptions());
  const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  const open = async () => {
    await page.locator('#start-button').click();
    assert.equal(await page.getByRole('button', { name: 'Settings…', exact: true }).count(), 1, 'Start must expose Settings');
    await page.getByRole('button', { name: 'Settings…', exact: true }).click();
  };
  await page.goto(base + '/portfolio#portfolio');
  await open();
  await page.getByLabel('Timezone', { exact: true }).selectOption('UTC');
  await page.getByLabel('Clock format').selectOption('12');
  await page.getByLabel('Show seconds').uncheck();
  await page.getByRole('button', { name: 'Save settings', exact: true }).click();
  for (const route of ['/stocks', '/', '/verify', '/portfolio#portfolio']) {
    await page.goto(base + route);
    assert.match(await page.locator('#clock').innerText(), /^\d{2}:\d{2} [AP]M UTC$/, `settings persist on ${route}`);
  }
  await open();
  await page.getByLabel('Timezone', { exact: true }).selectOption('Asia/Tokyo');
  await page.getByRole('button', { name: 'Cancel', exact: true }).click();
  assert.match(await page.locator('#clock').innerText(), /UTC$/);
  await open();
  assert.equal(await page.getByLabel('Timezone', { exact: true }).inputValue(), 'UTC', 'cancel discards changes');
  await page.keyboard.press('Escape');
  assert.equal(await page.locator('dialog[open]').count(), 0);
  await page.waitForFunction(() => document.activeElement.id === 'start-button');
  await page.locator('#scenario-tools > summary').click();
  const tops = await page.locator('.portfolio-settings input').evaluateAll(nodes => nodes.map(n => n.getBoundingClientRect().top));
  assert.equal(tops[0], tops[1], 'concentration inputs align');
  assert.equal(tops[2], tops[3], 'scenario inputs align');
  assert.equal(tops[3], tops[4], 'scenario inputs align');
  const desktopShot = join(dir, 'portfolio-settings-desktop.png');
  await page.screenshot({ path: desktopShot, fullPage: true });
  assert.ok(statSync(desktopShot).size > 0, 'desktop screenshot written to the fixture directory');
  await page.setViewportSize({ width: 390, height: 844 });
  await open();
  const box = await page.locator('dialog[open]').boundingBox();
  assert.ok(box.x >= 0 && box.x + box.width <= 390, 'settings fits mobile');
  const mobileShot = join(dir, 'portfolio-settings-mobile.png');
  await page.screenshot({ path: mobileShot });
  assert.ok(statSync(mobileShot).size > 0, 'mobile screenshot written to the fixture directory');
  await page.keyboard.press('Escape');
  await page.evaluate(() => localStorage.setItem('robinhood98.preferences.v1', '{broken'));
  await page.reload();
  assert.match(await page.locator('#clock').innerText(), /NYC$/, 'corrupt preferences use defaults');
  assert.deepEqual(errors, [], 'no browser errors');
  console.log('shell-settings: persistence, cancel, Escape, corrupt storage, aligned inputs and mobile dialog passed');
} finally {
  await browser?.close();
  server.kill();
  if (server.exitCode === null && server.signalCode === null) await new Promise(resolve => server.once('close', resolve));
  rmSync(dir, { recursive: true, force: true });
}
