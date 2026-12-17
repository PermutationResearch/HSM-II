// A self-contained adapter template. Each pinned command reads one JSON request
// from stdin and returns {response, usage:[...]} on stdout. It must own and join
// all model calls, including its retries and claim repairs. No live desk tools.
import { execFile } from 'node:child_process';

export function createAdapter({ protocol }) {
  async function invoke(stage, request, { pin, onUsage, signal, purpose }) {
    const command = pin.settings.command;
    if (!Array.isArray(command) || !command.length || command.some(x => typeof x !== 'string')) throw Error('Pin a command array in model settings');
    const result = await new Promise((resolve, reject) => {
      const child = execFile(command[0], command.slice(1), {
        signal, timeout: pin.settings.timeout_ms ?? 120_000, killSignal: 'SIGKILL', maxBuffer: 8 * 1024 * 1024,
      }, (error, stdout) => error ? reject(error) : resolve(stdout));
      child.stdin.on('error', () => {});
      child.stdin.end(JSON.stringify({ ...request, pin, purpose, stage }));
    });
    const envelope = JSON.parse(result);
    if (!Array.isArray(envelope.usage)) throw Error('Command must return provider usage for every call');
    for (const usage of envelope.usage) onUsage(usage);
    return envelope.response;
  }
  return {
    identity: { generator: protocol.generator, grader: protocol.grader },
    generate: (input, options) => invoke('generator', {
      system: input.system, question: input.question, history: input.history,
      evidence: input.tools.catalog.map(record => ({ ...record, body: input.tools.get(record.id) })),
      ...(input.repair ? { repair: input.repair } : {}),
    }, options),
    grade: (input, options) => invoke('grader', input, options),
  };
}
