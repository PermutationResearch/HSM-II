export function validate(jobs) {
  for (const [name, { needs = [] }] of Object.entries(jobs)) {
    for (const need of needs) {
      if (!jobs[need]) throw new Error(`${name} needs unknown job ${need}`);
    }
  }
}
