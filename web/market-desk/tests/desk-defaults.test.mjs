// What a workspace starts and offers without being asked (desk-defaults.mjs).
import test from 'node:test';
import assert from 'node:assert/strict';
import { deskDefaults } from '../research/desk-defaults.mjs';

const NAMES = ['flowScreener', 'dream', 'warmKalshi', 'learningTools', 'meteredFallback'];
const on = defaults => NAMES.filter(name => defaults[name]);

test('a fresh install runs no background loop, offers no learning tools and never moves to a metered key', () => {
  assert.deepEqual(Object.keys(deskDefaults({})).sort(), [...NAMES].sort());
  assert.deepEqual(on(deskDefaults({})), []);
  assert.deepEqual(on(deskDefaults({ RESEARCH_DREAM: '', RESEARCH_FLOW_SCREENER: 'true' })), [], 'only 1 turns a switch on');
});

test('one switch turns on one thing', () => {
  assert.deepEqual(on(deskDefaults({ RESEARCH_DREAM: '1' })), ['dream']);
  assert.deepEqual(on(deskDefaults({ RESEARCH_FLOW_SCREENER: '1', RESEARCH_METERED_FALLBACK: '1' })), ['flowScreener', 'meteredFallback']);
});

test('the owner\'s desk keeps everything it had, and a 0 still turns one thing off', () => {
  assert.deepEqual(on(deskDefaults({ RESEARCH_OWNER_DESK: '1' })), NAMES);
  assert.deepEqual(on(deskDefaults({ RESEARCH_OWNER_DESK: '1', RESEARCH_FLOW_SCREENER: '0', RESEARCH_WARM_KALSHI: '0' })), ['dream', 'learningTools', 'meteredFallback']);
  assert.deepEqual(on(deskDefaults({ RESEARCH_OWNER_DESK: 'yes' })), [], 'only 1 marks the owner\'s desk');
});
