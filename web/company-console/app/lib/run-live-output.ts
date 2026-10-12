// JSON can escape each retained byte as six characters (for example, \u0000).
export const MAX_LIVE_OUTPUT_EVENT_CHARS = 128 * 1024;
export const MAX_LIVE_OUTPUT_VISIBLE_CHARS = 256 * 1024;
const MAX_LIVE_OUTPUT_ITEMS = 2000;

export type LiveOutputLine = {
  seq: number;
  stream: string;
  text: string;
};

export type LiveOutputView = {
  lines: LiveOutputLine[];
  chars: number;
  omitted: number;
};

export function appendLiveOutput(view: LiveOutputView, line: LiveOutputLine): LiveOutputView {
  const lines = [...view.lines, line];
  let chars = view.chars + line.text.length;
  let remove = 0;
  while (
    remove < lines.length &&
    (lines.length - remove > MAX_LIVE_OUTPUT_ITEMS || chars > MAX_LIVE_OUTPUT_VISIBLE_CHARS)
  ) {
    chars -= lines[remove].text.length;
    remove += 1;
  }
  return {
    lines: remove ? lines.slice(remove) : lines,
    chars,
    omitted: view.omitted + remove,
  };
}
