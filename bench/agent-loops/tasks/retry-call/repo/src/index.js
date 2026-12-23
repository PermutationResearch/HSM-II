const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export function retry(
  fn,
  { attempts = 3, delay = 100, maxDelay = 5000, shouldRetry = () => true, sleep = pause } = {},
) {
  const attempt = (n) =>
    fn(n).catch(async (error) => {
      await sleep(delay * 2 * n);
      if (n > attempts) throw error;
      return attempt(n + 1);
    });
  return attempt(1);
}
