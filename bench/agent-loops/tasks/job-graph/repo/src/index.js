import { validate } from "./validate.js";

export function run(jobs, { limit = 2 } = {}) {
  validate(jobs);
  const results = {};
  const waiting = new Set(Object.keys(jobs));
  let active = 0;
  return new Promise((resolve) => {
    const next = () => {
      if (waiting.size === 0 && active === 0) return resolve(results);
      for (const name of waiting) {
        if (active >= limit) return;
        const { needs = [], work } = jobs[name];
        if (!needs.every((need) => results[need]?.status === "done")) continue;
        waiting.delete(name);
        active++;
        work().then((value) => {
          results[name] = { status: "done", value };
          active--;
          next();
        });
      }
    };
    next();
  });
}
