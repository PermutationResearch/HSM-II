import Link from "next/link";

/** Keep the operator's intent beside the output, without implying it was achieved. */
export function WorkDirectionSummary({ brief, taskId }: { brief: string; taskId: string }) {
  return (
    <section aria-label="Your direction for this work" className="mt-5 border-y border-[color:var(--apple-separator)] py-4">
      <h3 className="text-[12px] font-semibold text-[color:var(--apple-label)]">Your direction</h3>
      <p className="mt-2 whitespace-pre-wrap break-words text-[12px] leading-5 text-[color:var(--apple-secondary-label)]">{brief}</p>
      <p className="mt-2 text-[11px] leading-5 text-[color:var(--apple-secondary-label)]">Compare the result with your brief. Evidence and verification help you decide whether it meets your goal.</p>
      {taskId ? (
        <div className="mt-3 flex flex-wrap gap-4 text-[11px] font-medium text-primary">
          <Link className="underline underline-offset-4" href={`/workspace/issues?focus=${encodeURIComponent(taskId)}`}>Review task and priorities</Link>
          <Link className="underline underline-offset-4" href="/workspace/approvals">Review pending approvals</Link>
        </div>
      ) : null}
    </section>
  );
}
