#!/usr/bin/env node

import process from 'node:process';
import { spawn } from 'node:child_process';

const READ_ONLY_GATE = 'HSM_LIVE_CREDENTIAL_CHECKS=1';
const SEND_GATE = 'I_UNDERSTAND_REAL_SIDE_EFFECTS';
const args = process.argv.slice(2);
const jsonOutput = args.includes('--json');
const validate = args.includes('--validate');
const send = args.includes('--send');

function hasAny(names) {
  return names.some((name) => typeof process.env[name] === 'string' && process.env[name].trim() !== '');
}

function redactStatus(names) {
  const configured = names.find((name) => process.env[name]?.trim());
  return { configured: Boolean(configured), variable: configured ?? names[0] };
}

function cliProbe(command, probeArgs = ['--version']) {
  return new Promise((resolve) => {
    const child = spawn(command, probeArgs, { stdio: ['ignore', 'pipe', 'pipe'], shell: false });
    let output = '';
    let error = '';
    const timer = setTimeout(() => child.kill('SIGTERM'), 5_000);
    child.stdout.on('data', (chunk) => { output += chunk.toString(); });
    child.stderr.on('data', (chunk) => { error += chunk.toString(); });
    child.on('error', () => {
      clearTimeout(timer);
      resolve({ status: 'unavailable', command, detail: 'not installed or not executable' });
    });
    child.on('close', (code) => {
      clearTimeout(timer);
      resolve({
        status: code === 0 ? 'pass' : 'unavailable',
        command,
        detail: (output || error).trim().split(/\r?\n/)[0].slice(0, 160) || `exit ${code}`,
      });
    });
  });
}

async function readOnlyRequest(name, url, options = {}) {
  try {
    const response = await fetch(url, { ...options, redirect: 'error' });
    const text = await response.text();
    let body = null;
    try { body = JSON.parse(text); } catch { body = { text: text.slice(0, 240) }; }
    return {
      name,
      status: response.ok ? 'pass' : 'fail',
      http_status: response.status,
      identity: body?.result?.username ?? body?.user?.name ?? body?.user?.id ?? body?.username ?? null,
      error: response.ok ? null : body?.description ?? body?.error ?? body?.message ?? 'read-only check failed',
    };
  } catch (error) {
    return { name, status: 'unavailable', http_status: null, identity: null, error: error.message };
  }
}

function configuredResult(name, variables, kind) {
  return { name, kind, status: hasAny(variables) ? 'configured' : 'missing', credentials: redactStatus(variables) };
}

async function validateCredentialedIdentities() {
  if (process.env.HSM_LIVE_CREDENTIAL_CHECKS !== '1') {
    return [{ status: 'blocked', name: 'credential_validation', reason: `set ${READ_ONLY_GATE} to permit read-only network checks` }];
  }
  const checks = [];
  const telegram = process.env.TELEGRAM_BOT_TOKEN;
  if (telegram) checks.push(readOnlyRequest('telegram.getMe', `https://api.telegram.org/bot${telegram}/getMe`));
  const slack = process.env.SLACK_BOT_TOKEN ?? process.env.SLACK_TOKEN;
  if (slack) checks.push(readOnlyRequest('slack.auth.test', 'https://slack.com/api/auth.test', { headers: { authorization: `Bearer ${slack}` } }));
  const discord = process.env.DISCORD_BOT_TOKEN ?? process.env.DISCORD_TOKEN;
  if (discord) checks.push(readOnlyRequest('discord.users.me', 'https://discord.com/api/v10/users/@me', { headers: { authorization: `Bot ${discord}` } }));
  const openrouter = process.env.OPENROUTER_API_KEY;
  if (openrouter) checks.push(readOnlyRequest('openrouter.models', 'https://openrouter.ai/api/v1/models', { headers: { authorization: `Bearer ${openrouter}` } }));
  const openai = process.env.OPENAI_API_KEY;
  if (openai) checks.push(readOnlyRequest('openai.models', 'https://api.openai.com/v1/models', { headers: { authorization: `Bearer ${openai}` } }));
  const anthropic = process.env.ANTHROPIC_API_KEY;
  if (anthropic) checks.push(readOnlyRequest('anthropic.models', 'https://api.anthropic.com/v1/models', { headers: { 'x-api-key': anthropic, 'anthropic-version': '2023-06-01' } }));
  return Promise.all(checks);
}

function sendGateResult() {
  if (!send) return null;
  const channel = args[args.indexOf('--channel') + 1];
  const destination = args[args.indexOf('--destination') + 1];
  const message = args[args.indexOf('--message') + 1];
  if (process.env.HSM_LIVE_SEND_AUTHORIZATION !== SEND_GATE) {
    return { name: 'live_send', status: 'blocked', reason: `set HSM_LIVE_SEND_AUTHORIZATION=${SEND_GATE} only after explicit operator approval` };
  }
  if (!channel || !destination || !message) {
    return { name: 'live_send', status: 'blocked', reason: '--channel, --destination, and --message are required; no send started' };
  }
  return {
    name: 'live_send',
    status: 'admitted_not_run',
    channel,
    destination,
    message_bytes: Buffer.byteLength(message, 'utf8'),
    reason: 'This harness records a separately authorized send request; the caller must invoke the channel worker with its own receipt-producing delivery path.',
  };
}

async function main() {
  const results = [
    configuredResult('telegram', ['TELEGRAM_BOT_TOKEN'], 'platform'),
    configuredResult('discord', ['DISCORD_BOT_TOKEN', 'DISCORD_TOKEN'], 'platform'),
    configuredResult('slack', ['SLACK_BOT_TOKEN', 'SLACK_TOKEN'], 'platform'),
    configuredResult('openrouter', ['OPENROUTER_API_KEY'], 'provider'),
    configuredResult('openai', ['OPENAI_API_KEY'], 'provider'),
    configuredResult('anthropic', ['ANTHROPIC_API_KEY'], 'provider'),
    await cliProbe('claude'),
    await cliProbe('codex'),
    await cliProbe('opencode'),
  ];
  if (validate) results.push(...await validateCredentialedIdentities());
  const sendResult = sendGateResult();
  if (sendResult) results.push(sendResult);
  const report = {
    schema: 'hsm.company_os.live_checks.v1',
    mode: send ? 'send-admission' : validate ? 'read-only-credential-validation' : 'local-preflight',
    side_effects: send ? 'admitted_not_run' : 'none',
    results,
    claim_boundary: 'This report never proves a real outbound delivery unless an independently authorized channel worker emits its governed delivery receipt.',
  };
  if (jsonOutput) console.log(JSON.stringify(report, null, 2));
  else for (const result of results) console.log(`${result.status}\t${result.name}\t${result.detail ?? result.reason ?? result.error ?? ''}`);
  if (results.some((result) => result.status === 'fail')) process.exitCode = 1;
}

main().catch((error) => { console.error(error.message); process.exitCode = 1; });
