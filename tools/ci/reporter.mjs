// Use structured events. TAP text, child stdout and skip reasons are not proof.
import { tap } from "node:test/reporters";
import { coverage, suiteName } from "./regressions.mjs";

export default async function* reporter(events) {
  const files = process.argv
    .slice(1)
    .filter((arg) => arg.endsWith(".mjs"))
    .map(suiteName);
  if (!files.length) throw new Error("Supply explicit test files to the regression reporter");
  const proof = coverage(files);
  async function* observed() {
    for await (const event of events) {
      const { type, data } = event;
      if ((type === "test:pass" || type === "test:fail") && data.file) {
        const status =
          type === "test:fail" ? "failed" : data.skip || data.todo ? "skipped" : "passed";
        proof.record(suiteName(data.file), data.name, status);
      }
      if (process.env.BLOOD_REQUIRE_COMPLETE === "1" && type === "test:summary" && !data.file) {
        const { tests, skipped, cancelled, todo } = data.counts;
        if (!tests || skipped || cancelled || todo)
          throw new Error("Incomplete native fixture run");
      }
      yield event;
    }
  }
  yield* tap(observed());
  yield `# Historical cases passed: ${proof.check()}\n`;
}
