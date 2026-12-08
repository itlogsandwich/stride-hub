import { test } from 'node:test';
import assert from 'node:assert/strict';
import { altNote, countLabel, emptyText, glyphFor, updateLine } from './rows.js';

const r = (kind, name = 'x') => ({ kind, name });

test('count label per route', () => {
  assert.equal(countLabel('apps', [r('calc'), r('app'), r('app'), r('web')]), '4 results');
  assert.equal(countLabel('apps', [r('app')]), '1 result');
  assert.equal(countLabel('calc', [r('info')]), '0 results');
  assert.equal(countLabel('windows', [r('window'), r('window')]), '2 windows');
  assert.equal(countLabel('windows', [r('window')]), '1 window');
  assert.equal(countLabel('command', [r('run'), r('command'), r('command')]), '2 recent commands');
  assert.equal(countLabel('command', [r('run')]), '0 recent commands');
});

test('empty text per route', () => {
  assert.equal(emptyText('apps'), 'No apps found');
  assert.equal(emptyText('windows'), 'No windows');
  assert.equal(emptyText('command'), 'No recent commands');
});

test('glyph per kind; apps and windows use their icon or a letter', () => {
  assert.equal(glyphFor('calc'), '=');
  assert.equal(glyphFor('run'), '>_');
  assert.equal(glyphFor('command'), '>_');
  assert.equal(glyphFor('info'), '!');
  assert.equal(glyphFor('web'), 'globe');
  assert.equal(glyphFor('app'), null);
  assert.equal(glyphFor('window'), null);
});

test('update line names the ready version', () => {
  assert.equal(updateLine('0.3.1'), 'Stride 0.3.1 is ready — tray → Update');
  assert.equal(updateLine(null), '');
  assert.equal(updateLine(undefined), '');
});

test('first run says the apps are still being found', () => {
  assert.equal(emptyText('apps', true), 'Finding your apps…');
  assert.equal(emptyText('apps', false), 'No apps found');
  assert.equal(emptyText('windows', true), 'No windows');
});

test('alt note names the bound key per row kind', () => {
  assert.equal(altNote('run', 'Ctrl+Enter'), 'Ctrl+Enter in terminal');
  assert.equal(altNote('command', 'Ctrl+Enter'), 'Ctrl+Enter in terminal');
  assert.equal(altNote('file', 'o'), 'o opens folder');
  assert.equal(altNote('app', 'Ctrl+Enter'), '');
  assert.equal(altNote('run', undefined), ''); // alt unbound: no hint
});

test('files count label and capped note', () => {
  assert.equal(countLabel('files', [r('file'), r('file')], false), '2 files');
  assert.equal(countLabel('files', [r('file')], true), '1 file (list capped)');
  assert.equal(countLabel('files', [r('info')], false), '0 files');
});

test('files empty text', () => {
  assert.equal(emptyText('files'), 'No files found');
  assert.equal(emptyText('files', true), 'Searching your files…');
});
