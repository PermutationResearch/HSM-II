const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export async function retry(
  fn,
  { attempts = 3, delay = 100, maxDelay = 5000, shouldRetry = () => true, sleep = pause } = {},
) {
  if (!(attempts >= 1)) throw new RangeError("attempts must be at least 1");
  for (let n = 1; ; n++) {
    try {
      return await fn(n);
    } catch (error) {
      if (n >= attempts || !shouldRetry(error)) throw error;
      await sleep(Math.min(delay * 2 ** (n - 1), maxDelay));
    }
  }
}
