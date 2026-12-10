import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {setImmediate} from 'node:timers/promises';
import {runInNewContext} from 'node:vm';

const source = readFileSync(new URL('../web/public/typologue-study-keyboard.js', import.meta.url), 'utf8');

function bridge() {
  const calls = [];
  const errors = [];
  const listeners = {};
  const timers = [];
  const observers = new Map();
  class MutationObserver {
    constructor(callback) { this.callback = callback; }
    observe(target) {
      this.target = target;
      observers.set(target, this.callback);
    }
    disconnect() { observers.delete(this.target); }
  }
  const document = {
    activeElement: null,
    addEventListener(name, listener) { listeners[name] = listener; },
  };
  const window = {__TAURI__: {core: {
    invoke(command, payload) {
      return new Promise((resolve, reject) => calls.push({command, enabled: payload?.enabled, resolve, reject}));
    },
  }}, addEventListener: document.addEventListener, setTimeout: (callback) => timers.push(callback)};
  runInNewContext(source, {window, document, MutationObserver, console: {error: (...parts) => errors.push(parts)}});
  return {set: window.typologueSetStudyKeyboardCapture, calls, errors, window, document, timers, listeners, observers};
}

test('Study capture serializes updates and applies the latest focus after a delayed reply', async () => {
  const {set, calls} = bridge();
  set(false);
  set(true);
  set(false);
  set(true);
  assert.deepEqual(calls.map(({enabled}) => enabled), [false]);
  assert.equal(calls[0].command, 'set_study_keyboard_capture');
  calls[0].resolve(false);
  await setImmediate();
  assert.deepEqual(calls.map(({enabled}) => enabled), [false, true]);
  set(false);
  assert.equal(calls.length, 2);
  calls[1].resolve(true);
  await setImmediate();
  assert.deepEqual(calls.map(({enabled}) => enabled), [false, true, false]);
  calls[2].resolve(false);
  await setImmediate();
  set(false);
  assert.equal(calls.length, 3);
});

test('a rejected capture update is retried when the view reports that state again', async () => {
  const {set, calls, errors} = bridge();
  set(false);
  calls[0].reject(new Error('Android host not ready'));
  await setImmediate();
  assert.equal(calls.length, 1);
  assert.equal(errors.length, 1);
  set(false);
  assert.deepEqual(calls.map(({enabled}) => enabled), [false, false]);
  calls[1].resolve(false);
  await setImmediate();
});

function editor(mode) {
  const attributes = new Map([...(mode === undefined ? [] : [['inputmode', mode]])]);
  return {
    getAttribute: (key) => attributes.get(key) ?? null,
    setAttribute: (key, value) => attributes.set(key, value),
    removeAttribute: (key) => attributes.delete(key),
    matches: () => true,
  };
}

function key(target, fields = {}) {
  return {isTrusted: true, code: 'KeyW', key: 'w', composedPath: () => [target], ...fields};
}

test('iOS filters virtual and shortcut events and keeps the focused shadow editor', async () => {
  const {window, document, listeners, calls, observers} = bridge();
  const input = editor('text');
  const host = {shadowRoot: {activeElement: input}};
  document.activeElement = host;
  window.typologueSetIosStudyKeyboardCapture(true);
  listeners.keydown(key(input, {isTrusted: false}));
  listeners.keydown(key(input, {code: 'Unidentified'}));
  listeners.keydown(key(input, {altKey: true}));
  listeners.keydown(key(input, {code: 'Tab', key: 'Tab'}));
  listeners.keydown(key(input, {key: 'Process', keyCode: 229}));
  assert.equal(calls.length, 0);
  listeners.keydown(key(input));
  listeners.keydown(key(input));
  assert.equal(calls.length, 1);
  assert.equal(calls[0].command, 'has_study_hardware_keyboard');
  calls[0].resolve(false);
  await setImmediate();
  assert.equal(input.getAttribute('inputmode'), 'text');

  listeners.keydown(key(input));
  calls[1].resolve(true);
  await setImmediate();
  assert.equal(input.getAttribute('inputmode'), 'none');
  assert.equal(host.shadowRoot.activeElement, input);
  input.removeAttribute('inputmode');
  observers.get(input)();
  assert.equal(input.getAttribute('inputmode'), 'none');

  let prevented = false;
  let handled = false;
  const pointer = {
    composedPath: () => [{matches: () => false}],
    preventDefault: () => { prevented = true; },
    stopImmediatePropagation: () => { handled = true; },
  };
  listeners.pointerdown(pointer);
  listeners.click(pointer);
  assert.equal(prevented, false);
  assert.equal(handled, false);
  pointer.composedPath = () => [{
    matches: (selector) => selector === '[flt-semantics-identifier="study-typing-action"]',
  }];
  listeners.pointerdown(pointer);
  assert.equal(prevented, true);

  listeners.click(pointer);
  assert.equal(handled, true);
  assert.equal(input.getAttribute('inputmode'), 'text');
  assert.equal(observers.has(input), false);
});

test('iOS defers suppression until the active IME composition has committed', async () => {
  const {window, document, listeners, calls, timers} = bridge();
  const input = editor();
  document.activeElement = input;
  window.typologueSetIosStudyKeyboardCapture(true);
  listeners.compositionstart(key(input));
  listeners.keydown(key(input, {key: 'Process', keyCode: 229, isComposing: true}));
  calls[0].resolve(true);
  await setImmediate();
  assert.equal(input.getAttribute('inputmode'), null);
  const end = key(input);
  listeners.compositionend(end);
  end.composedPath = () => [];
  assert.equal(input.getAttribute('inputmode'), null);
  timers.shift()();
  assert.equal(input.getAttribute('inputmode'), 'none');
  window.typologueSetIosStudyKeyboardCapture(false);
  assert.equal(input.getAttribute('inputmode'), null);
});

test('iOS discards hardware replies after touch reopening or changing editors', async () => {
  const {window, document, listeners, calls} = bridge();
  const study = editor();
  const form = editor('text');
  document.activeElement = study;
  window.typologueSetIosStudyKeyboardCapture(true);
  listeners.keydown(key(study));
  window.typologueAllowIosStudyKeyboard();
  calls[0].resolve(true);
  await setImmediate();
  assert.equal(study.getAttribute('inputmode'), null);
  listeners.keydown(key(study));
  listeners.focusout(key(study));
  document.activeElement = form;
  window.typologueSetIosStudyKeyboardCapture(false);
  calls[1].resolve(true);
  await setImmediate();
  listeners.keydown(key(form));
  assert.equal(calls.length, 2);
  assert.equal(study.getAttribute('inputmode'), null);
  assert.equal(form.getAttribute('inputmode'), 'text');
});
