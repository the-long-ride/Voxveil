import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { inspectCapability, inspectTauriConfig } from './check-tauri-security.mjs';

test('accepts the minimal core capability', () => {
  assert.deepEqual(inspectCapability({ permissions: ['core:default'] }, 'default.json'), []);
});

test('keeps the main webview on the prior Tauri core permission surface', async () => {
  const path = new URL('../../tauri/capabilities/default.json', import.meta.url);
  const main = JSON.parse(await readFile(path, 'utf8'));
  assert.deepEqual(main.windows, ['main']);
  assert.deepEqual(main.permissions, [
    'core:default',
    'core:path:deny-resolve-external-bin',
    'core:tray:deny-set-icon-templated',
    'core:tray:deny-set-native-icon',
    'core:tray:deny-set-show-menu-on-right-click',
    'core:tray:deny-show-menu',
  ]);
});

test('rejects broad shell filesystem and http capabilities', () => {
  const issues = inspectCapability({ permissions: ['shell:default', 'fs:read-all', 'http:default'] }, 'bad.json');
  assert.equal(issues.length, 3);
});

test('rejects remote IPC and remote production CSP sources', () => {
  const config = {
    app: {
      security: {
        csp: "default-src 'self' https://example.invalid",
        dangerousRemoteDomainIpcAccess: [{ domain: 'example.invalid' }],
      },
      withGlobalTauri: true,
    },
  };
  const issues = inspectTauriConfig(config);
  assert.match(issues.join('\n'), /remote CSP/i);
  assert.match(issues.join('\n'), /remote domain IPC/i);
  assert.match(issues.join('\n'), /global Tauri/i);
});
