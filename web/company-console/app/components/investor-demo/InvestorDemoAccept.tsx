"use client";

import { FormEvent, useState } from "react";
import { isJsonObject, isJsonString, type JsonValue } from "@/app/lib/json-value";

type Props = { initialCode?: string };

export function InvestorDemoAccept({ initialCode = "" }: Props) {
  const [code, setCode] = useState(initialCode);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  async function redeem(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = code.trim();
    if (!trimmed) {
      setError("Paste the invite code to continue.");
      return;
    }
    setError(null);
    setLoading(true);
    try {
      const response = await fetch("/api/investor-demo/redeem", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ code: trimmed }),
      });
      const payload: JsonValue = await response.json().catch(() => null);
      if (!response.ok) {
        const message = isJsonObject(payload) && isJsonString(payload.error)
          ? payload.error
          : "This invite could not be opened.";
        setError(message);
        return;
      }
      window.history.replaceState({}, "", "/investor-demo/accept");
      window.location.replace("/investor-demo/workspace");
    } catch {
      setError("The demo is temporarily unavailable. Try again in a moment.");
    } finally {
      setLoading(false);
    }
  }

  return (
    <main className="min-h-screen bg-[#f6f6f3] px-5 py-8 text-[#1b1a17] sm:px-8">
      <div className="mx-auto flex min-h-[calc(100vh-4rem)] max-w-5xl items-center">
        <section className="grid w-full overflow-hidden border border-[#d7d4ca] bg-[#fffdfa] lg:grid-cols-[1.05fr_0.95fr]">
          <div className="border-b border-[#d7d4ca] px-7 py-9 sm:px-12 sm:py-14 lg:border-b-0 lg:border-r">
            <div className="font-mono text-[11px] uppercase tracking-[0.14em] text-[#6d6a61]">
              Company OS / investor sandbox
            </div>
            <h1 className="mt-8 max-w-lg font-serif text-5xl leading-[0.95] tracking-[-0.03em] text-[#11100d] sm:text-6xl">
              See the operating layer in motion.
            </h1>
            <p className="mt-7 max-w-md text-[15px] leading-7 text-[#666257]">
              This private preview opens a synthetic company workspace shaped by
              a property-management pack. No installation, connector setup, or
              production data is required.
            </p>
            <div className="mt-10 grid max-w-md gap-3 sm:grid-cols-3">
              {[
                ["01", "Use a link", "One-time invite"],
                ["02", "Try workflows", "Synthetic examples"],
                ["03", "See receipts", "Every action bounded"],
              ].map(([number, title, description]) => (
                <div key={number} className="border-t border-[#d7d4ca] pt-3">
                  <div className="font-mono text-[10px] uppercase tracking-[0.12em] text-[#8a857a]">
                    {number}
                  </div>
                  <div className="mt-2 text-[13px] font-semibold text-[#2a2823]">{title}</div>
                  <div className="mt-1 text-[12px] leading-5 text-[#777268]">{description}</div>
                </div>
              ))}
            </div>
          </div>

          <div className="flex flex-col justify-center px-7 py-9 sm:px-12 sm:py-14">
            <div className="inline-flex w-fit items-center gap-2 border border-[#a7c9ad] bg-[#eff7f0] px-3 py-1.5 font-mono text-[10px] uppercase tracking-[0.12em] text-[#2f6f3a]">
              <span className="h-1.5 w-1.5 rounded-full bg-[#4a9e5c]" />
              Synthetic data only
            </div>
            <h2 className="mt-7 font-serif text-3xl tracking-[-0.02em] text-[#11100d]">
              Enter your invite
            </h2>
            <p className="mt-3 text-[13px] leading-6 text-[#6d6a61]">
              The code can be used once. Your session expires automatically and
              can be revoked by the Company OS administrator.
            </p>
            <form className="mt-8" onSubmit={redeem}>
              <label
                htmlFor="investor-demo-code"
                className="font-mono text-[10px] uppercase tracking-[0.12em] text-[#6d6a61]"
              >
                Invite code
              </label>
              <input
                id="investor-demo-code"
                value={code}
                onChange={(event) => setCode(event.target.value)}
                autoComplete="one-time-code"
                spellCheck={false}
                placeholder="cos_demo_…"
                className="mt-2 w-full border border-[#c6c2b8] bg-white px-3 py-3 font-mono text-[13px] tracking-[0.03em] text-[#1b1a17] outline-none transition-colors placeholder:text-[#aaa59a] focus:border-[#2f6fdb] focus:ring-2 focus:ring-[#2f6fdb]/15"
              />
              {error ? (
                <p role="alert" className="mt-3 text-[13px] leading-5 text-[#a33b32]">
                  {error}
                </p>
              ) : null}
              <button
                type="submit"
                disabled={loading}
                className="mt-5 flex w-full items-center justify-between border border-[#1b1a17] bg-[#1b1a17] px-4 py-3 text-left text-[13px] font-semibold text-white transition-colors hover:bg-[#36332d] disabled:cursor-wait disabled:opacity-60"
              >
                <span>{loading ? "Opening sandbox…" : "Open investor sandbox"}</span>
                <span aria-hidden="true">↗</span>
              </button>
            </form>
            <p className="mt-8 border-t border-[#e2dfd7] pt-4 font-mono text-[10px] uppercase leading-5 tracking-[0.08em] text-[#8a857a]">
              No source code · no private pack files · no external effects
            </p>
          </div>
        </section>
      </div>
    </main>
  );
}
