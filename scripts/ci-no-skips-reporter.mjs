// Install through NODE_OPTIONS so nested package-owned Node runners inherit it.
// Keep Node's normal failure diagnostics; reject a green but incomplete run.
import { compose, Readable } from "node:stream";
import { spec } from "node:test/reporters";

export default async function* report(source) {
  async function* requireComplete(events) {
    let summary = false;
    let declared = 0;
    for await (const event of events) {
      // Node counts an empty test file as a passing synthetic test. Only
      // explicitly named cases establish that a selection actually ran tests.
      if (
        event.type === "test:enqueue" &&
        event.data.name !== event.data.file &&
        event.data.type !== "suite"
      )
        declared += 1;
      if (event.type === "test:summary" && !event.data.file) {
        summary = true;
        const { tests, skipped, todo, cancelled } = event.data.counts;
        if (!tests || !declared || skipped || todo || cancelled) {
          throw new Error(
            `Incomplete test run: tests=${tests}, declared=${declared}, skipped=${skipped}, todo=${todo}, cancelled=${cancelled}`,
          );
        }
      }
      yield event;
    }
    if (!summary) throw new Error("Test runner produced no final test summary");
  }
  yield* compose(Readable.from(source), requireComplete, spec());
}
