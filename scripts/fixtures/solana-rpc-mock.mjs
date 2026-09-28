globalThis.fetch = async (_url, options) => {
  const body = JSON.parse(options.body);
  process.stderr.write(`rpc:${body.method}\n`);
  const address = "9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM";
  const signature = "5".repeat(88);
  let result;
  if (body.method === "getBalance") result = { context: { slot: 123 }, value: 2_000_000_001 };
  else if (body.method === "getTokenAccountsByOwner") result = { value: [{
    pubkey: address,
    account: { data: { parsed: { info: {
      mint: "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
      tokenAmount: { amount: "1500000", decimals: 6, uiAmountString: "1.5" },
    } } } },
  }] };
  else if (body.method === "getSignaturesForAddress") result = [{ signature, err: null, slot: 123 }];
  else if (body.method === "getTransaction") result = {
    slot: 123, blockTime: 456,
    meta: { err: null, fee: 5000, preBalances: [2_000_000_000], postBalances: [1_999_995_000] },
    transaction: { message: { accountKeys: [{ pubkey: address }] } },
  };
  return { ok: true, json: async () => ({ jsonrpc: "2.0", id: body.id, result }) };
};
