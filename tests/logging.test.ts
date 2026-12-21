import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildDefaultLogFileName,
  resolveLoggingPort,
  sanitizePortForFilename,
  shouldApplyLoggingStatus,
} from '../src/lib/logging.ts';

test('resolveLoggingPort prioritizes connected port > auto-connect port > selected port', () => {
  assert.equal(
    resolveLoggingPort({ windowPort: 'COM5', autoPort: 'COM6', selectedPort: 'COM7' }),
    'COM5',
  );
  assert.equal(
    resolveLoggingPort({ windowPort: null, autoPort: 'COM6', selectedPort: 'COM7' }),
    'COM6',
  );
  assert.equal(
    resolveLoggingPort({ windowPort: null, autoPort: null, selectedPort: ' COM7 ' }),
    'COM7',
  );
  assert.equal(
    resolveLoggingPort({ windowPort: null, autoPort: null, selectedPort: '   ' }),
    null,
  );
});

test('buildDefaultLogFileName embeds sanitized port when present', () => {
  const fixed = new Date(2026, 11, 21, 10, 5, 9);
  assert.equal(sanitizePortForFilename('COM5'), 'COM5');
  assert.equal(sanitizePortForFilename('/dev/ttyUSB0'), 'ttyUSB0');
  assert.equal(sanitizePortForFilename('\\\\.\\COM12'), 'COM12');
  assert.equal(sanitizePortForFilename('   '), null);

  assert.equal(buildDefaultLogFileName('COM5', fixed), 'neoserial_COM5_20261221_100509.log');
  assert.equal(buildDefaultLogFileName(null, fixed), 'neoserial_20261221_100509.log');
});

test('shouldApplyLoggingStatus isolates events by port while remaining compatible with portless mocks', () => {
  assert.equal(
    shouldApplyLoggingStatus({ port: 'COM5', active: true, path: 'a.log', error: null }, 'COM5'),
    true,
  );
  assert.equal(
    shouldApplyLoggingStatus({ port: 'COM5', active: true, path: 'a.log', error: null }, 'COM6'),
    false,
  );
  assert.equal(
    shouldApplyLoggingStatus({ port: 'COM5', active: true, path: 'a.log', error: null }, null),
    false,
  );
  assert.equal(
    shouldApplyLoggingStatus({ port: null, active: false, path: 'a.log', error: 'disk full' }, 'COM5'),
    true,
  );
});
