"use client";

import { NewsDigestPanel } from "@/app/components/console/NewsDigestPanel";

export default function NewsPage() {
  return (
    <div className="mx-auto w-full max-w-4xl px-4 py-6">
      <header className="mb-4">
        <h1 className="text-[17px] font-semibold text-gray-100">News digest</h1>
        <p className="text-[12px] text-gray-500 mt-0.5">
          On-demand AI-news digests synthesized from the company&apos;s configured feed, with
          receipts for every fetch and run.
        </p>
      </header>
      <NewsDigestPanel />
    </div>
  );
}
