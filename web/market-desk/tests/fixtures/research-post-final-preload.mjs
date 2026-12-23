import {registerHooks} from 'node:module';
registerHooks({load(url, context, nextLoad) {
  const result = nextLoad(url, context);
  if (!url.endsWith('/research/local-workspace-server.mjs')) return result;
  const source = String(result.source), needle = 'learning.afterTurn({threadId:';
  if (source.split(needle).length !== 2) throw Error('Post-final fixture could not locate the finalization boundary');
  return {...result, source: source.replace(needle, "throw Error('scripted post-final failure');" + needle)};
}});
