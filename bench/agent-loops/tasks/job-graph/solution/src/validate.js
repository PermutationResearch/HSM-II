export function validate(jobs) {
  for (const [name, { needs = [] }] of Object.entries(jobs)) {
    for (const need of needs) {
      if (!Object.hasOwn(jobs, need)) throw new Error(`${name} needs unknown job ${need}`);
    }
  }
  const state = {};
  const visit = (name) => {
    if (state[name] === "done") return;
    if (state[name] === "open") throw new Error(`jobs depend on each other: ${name}`);
    state[name] = "open";
    for (const need of jobs[name].needs ?? []) visit(need);
    state[name] = "done";
  };
  Object.keys(jobs).forEach(visit);
}
