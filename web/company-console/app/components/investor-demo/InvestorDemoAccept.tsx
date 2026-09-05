"use client";

import { FormEvent, useState } from "react";
import { isJsonObject, isJsonString, type JsonValue } from "@/app/lib/json-value";

type Props = { initialCode?: string };

const FLOW = [
  {
    number: "01",
    title: "Company context",
    description: "Profile, language, brand, and vocabulary",
  },
  {
    number: "02",
    title: "Work is routed",
    description: "Playbook, owner, next step, and format",
  },
  {
    number: "03",
    title: "A human stays in control",
    description: "Evidence, approval, and an audit trail",
  },
] as const;

const TRUST_POINTS = [
  ["04", "guided scenarios"],
  ["12", "preview actions"],
  ["00", "live side effects"],
] as const;

export function InvestorDemoAccept({ initialCode = "" }: Props) {
  const [code, setCode] = useState(initialCode);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  async function redeem(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = code.trim();
    if (!trimmed) {
      setError("Enter the invite code from your host.");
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
        const message =
          isJsonObject(payload) && isJsonString(payload.error)
            ? payload.error
            : "This invite could not be opened.";
        setError(message);
        return;
      }
      window.history.replaceState({}, "", "/investor-demo/accept");
      window.location.replace("/investor-demo/workspace");
    } catch {
      setError("The walkthrough is temporarily unavailable. Try again in a moment.");
    } finally {
      setLoading(false);
    }
  }

  return (
    <main className="relative min-h-screen overflow-hidden bg-[#141310] text-[#f8f1e6]">
      <div
        className="pointer-events-none absolute inset-0 bg-[radial-gradient(ellipse_at_top_right,rgba(183,139,74,0.2),transparent_45%)]"
        aria-hidden="true"
      />
      <div
        className="pointer-events-none absolute -bottom-48 -left-20 size-[34rem] rounded-full border border-[#b78b4a]/10"
        aria-hidden="true"
      />
      <div
        className="pointer-events-none absolute -bottom-36 -left-8 size-[25rem] rounded-full border border-[#b78b4a]/10"
        aria-hidden="true"
      />

      <div className="relative mx-auto flex min-h-screen max-w-[1440px] flex-col px-5 py-5 sm:px-8 lg:px-12">
        <header className="flex items-center justify-between border-b border-white/10 pb-5">
          <div className="flex items-center gap-3">
            <span className="grid size-8 place-items-center border border-[#d7b77e]/60 bg-[#b78b4a] font-serif text-lg leading-none text-[#171512]">
              C
            </span>
            <div>
              <div className="text-[14px] font-semibold tracking-[-0.01em]">Company OS</div>
              <div className="font-mono text-[9px] uppercase tracking-[0.16em] text-[#b9b1a4]">
                Operating layer for companies
              </div>
            </div>
          </div>
          <div className="flex items-center gap-3 font-mono text-[9px] uppercase tracking-[0.14em] text-[#b9b1a4]">
            <span className="hidden sm:inline">Private product walkthrough</span>
            <span className="flex items-center gap-2 border border-[#799d7c]/40 bg-[#799d7c]/10 px-2.5 py-1.5 text-[#b8d3b9]">
              <span className="size-1.5 rounded-full bg-[#8fb895]" />
              Synthetic sandbox
            </span>
          </div>
        </header>

        <div className="grid flex-1 items-center gap-12 py-14 md:grid-cols-[1.07fr_0.93fr] md:gap-8 md:py-16 lg:gap-20 lg:py-24">
          <section className="max-w-2xl">
            <div className="flex items-center gap-3 font-mono text-[10px] uppercase tracking-[0.16em] text-[#d7b77e]">
              <span className="h-px w-8 bg-[#b78b4a]" />
              A private product walkthrough
            </div>
            <h1 className="mt-7 max-w-2xl font-serif text-[clamp(3.6rem,7vw,7.2rem)] leading-[0.86] tracking-[-0.045em] text-[#fff8ed]">
              Make the company legible to AI.
            </h1>
            <p className="mt-8 max-w-xl text-[16px] leading-7 text-[#c6beb1] sm:text-[18px] sm:leading-8">
              Company OS gives AI the company profile, memory, playbooks,
              document standards, and approval rules it needs to do useful work
              without inventing authority.
            </p>

            <div className="mt-12 grid gap-0 border-y border-white/10 sm:grid-cols-3 sm:divide-x sm:divide-white/10">
              {FLOW.map((item) => (
                <div
                  key={item.number}
                  className="border-b border-white/10 py-4 last:border-b-0 sm:border-b-0 sm:px-4 sm:first:pl-0 sm:last:pr-0"
                >
                  <div className="font-mono text-[10px] tracking-[0.14em] text-[#d7b77e]">
                    {item.number}
                  </div>
                  <div className="mt-3 text-[13px] font-semibold text-[#f7f0e5]">
                    {item.title}
                  </div>
                  <div className="mt-1.5 max-w-[15rem] text-[12px] leading-5 text-[#9f978c]">
                    {item.description}
                  </div>
                </div>
              ))}
            </div>

            <div className="mt-10 flex flex-wrap items-center gap-x-5 gap-y-3 text-[12px] text-[#a9a095]">
              <span className="text-[#f1e6d4]">One engine, adapted to each company.</span>
              <span className="h-1 w-1 rounded-full bg-[#b78b4a]" />
              <span>Starting with a property-management example</span>
            </div>
          </section>

          <section className="relative mx-auto w-full max-w-xl md:max-w-none">
            <div className="absolute -right-3 -top-5 hidden rotate-2 border border-[#d7b77e]/30 bg-[#2a251d] px-4 py-3 font-mono text-[9px] uppercase tracking-[0.13em] text-[#d7b77e] shadow-2xl sm:block">
              <div className="text-[#9f978c]">Pack manifest</div>
              <div className="mt-1 text-[#f2ddba]">property-management / 1.0.0</div>
            </div>
            <div className="border border-[#e3d3b8] bg-[#f6efe4] p-2 text-[#1d1b17] shadow-[0_24px_80px_rgba(0,0,0,0.32)]">
              <div className="border border-[#d9cbb8]">
                <div className="flex items-start justify-between border-b border-[#d9cbb8] px-5 py-4 sm:px-7">
                  <div>
                    <div className="font-mono text-[9px] uppercase tracking-[0.16em] text-[#827566]">
                      Company OS / investor access
                    </div>
                    <h2 className="mt-5 max-w-sm font-serif text-4xl leading-[0.92] tracking-[-0.035em] text-[#171512] sm:text-5xl">
                      See the operating layer.
                    </h2>
                  </div>
                  <div
                    className="grid size-9 shrink-0 place-items-center border border-[#c4ad8b] text-[#9b7138]"
                    aria-hidden="true"
                  >
                    ↗
                  </div>
                </div>

                <div className="px-5 py-6 sm:px-7 sm:py-8">
                  <p className="max-w-md text-[14px] leading-6 text-[#655d52]">
                    Use the one-time invite from your host. Inside, choose a
                    realistic work request and watch Company OS assemble the
                    right context, produce a result, and show the boundary
                    around it.
                  </p>

                  <div className="mt-7 grid grid-cols-3 border-y border-[#d9cbb8] py-4">
                    {TRUST_POINTS.map(([value, label]) => (
                      <div
                        key={label}
                        className="border-r border-[#d9cbb8] pl-3 first:pl-0 last:border-r-0"
                      >
                        <div className="font-serif text-2xl leading-none text-[#9b7138]">
                          {value}
                        </div>
                        <div className="mt-2 font-mono text-[8px] uppercase leading-4 tracking-[0.12em] text-[#827566]">
                          {label}
                        </div>
                      </div>
                    ))}
                  </div>

                  <form className="mt-7" onSubmit={redeem}>
                    <label
                      htmlFor="investor-demo-code"
                      className="font-mono text-[9px] uppercase tracking-[0.16em] text-[#827566]"
                    >
                      One-time invite code
                    </label>
                    <input
                      id="investor-demo-code"
                      value={code}
                      onChange={(event) => setCode(event.target.value)}
                      autoComplete="one-time-code"
                      spellCheck={false}
                      placeholder="cos_demo_…"
                      aria-describedby="investor-demo-code-help"
                      className="mt-2 w-full border border-[#bdad99] bg-[#fffaf2] px-3.5 py-3.5 font-mono text-[13px] tracking-[0.03em] text-[#1d1b17] outline-none transition-[border-color,box-shadow] placeholder:text-[#ada094] focus:border-[#9b7138] focus:ring-2 focus:ring-[#b78b4a]/20"
                    />
                    {error ? (
                      <p
                        role="alert"
                        className="mt-3 border-l-2 border-[#a94b3e] pl-3 text-[12px] leading-5 text-[#934036]"
                      >
                        {error}
                      </p>
                    ) : null}
                    <button
                      type="submit"
                      disabled={loading}
                      className="group mt-4 flex w-full items-center justify-between bg-[#1d1b17] px-4 py-3.5 text-left text-[13px] font-semibold text-[#fff8ed] transition-[background-color,transform] hover:bg-[#3b342a] active:translate-y-px focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#9b7138] focus-visible:ring-offset-2 focus-visible:ring-offset-[#f6efe4] disabled:cursor-wait disabled:opacity-60"
                    >
                      <span>{loading ? "Opening the walkthrough…" : "Enter the walkthrough"}</span>
                      <span
                        className="text-[#d7b77e] transition-transform group-hover:translate-x-1"
                        aria-hidden="true"
                      >
                        →
                      </span>
                    </button>
                    <p id="investor-demo-code-help" className="mt-4 text-[11px] leading-5 text-[#827566]">
                      No setup or installation. The session expires automatically
                      and can be revoked by the Company OS administrator.
                    </p>
                  </form>
                </div>

                <div className="flex flex-wrap items-center justify-between gap-3 border-t border-[#d9cbb8] bg-[#eee4d5] px-5 py-3.5 font-mono text-[8px] uppercase tracking-[0.12em] text-[#827566] sm:px-7">
                  <span className="flex items-center gap-2">
                    <span className="size-1.5 rounded-full bg-[#799d7c]" />
                    Synthetic data only
                  </span>
                  <span>Private data blocked · sends blocked</span>
                </div>
              </div>
            </div>
          </section>
        </div>

        <footer className="flex flex-col gap-3 border-t border-white/10 pt-5 font-mono text-[9px] uppercase tracking-[0.14em] text-[#81796e] sm:flex-row sm:items-center sm:justify-between">
          <span>Company OS / provider-neutral operating layer</span>
          <span>Context · workflows · approvals · evidence</span>
        </footer>
      </div>
    </main>
  );
}
