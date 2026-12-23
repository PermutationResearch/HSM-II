import { validate } from "./validate.js";

export async function run(jobs, { limit = 2 } = {}) {
  validate(jobs);
  const results = {};
  const waiting = new Set(Object.keys(jobs));
  let active = 0;
  return new Promise((resolve) => {
    const start = async (name) => {
      active++;
      try {
        results[name] = { status: "done", value: await jobs[name].work() };
      } catch (error) {
        results[name] = { status: "failed", error };
      }
      active--;
      next();
    };
    const next = () => {
      let changed = true;
      while (changed) {
        changed = false;
        for (const name of waiting) {
          const states = (jobs[name].needs ?? []).map((need) => results[need]?.status);
          if (states.some((s) => s === "failed" || s === "skipped")) {
            waiting.delete(name);
            results[name] = { status: "skipped" };
            changed = true;
          } else if (active < limit && states.every((s) => s === "done")) {
            waiting.delete(name);
            start(name);
          }
        }
      }
      if (waiting.size === 0 && active === 0) resolve(results);
    };
    next();
  });
}
