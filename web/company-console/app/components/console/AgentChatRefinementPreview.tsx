"use client";

type AgentChatRefinementPreviewProps = {
  original: string;
  refined: string;
  model?: string;
  onAccept: () => void;
  onCancel: () => void;
};

export function AgentChatRefinementPreview({
  original,
  refined,
  model,
  onAccept,
  onCancel,
}: AgentChatRefinementPreviewProps) {
  return (
    <section
      aria-label="Intent refinement preview"
      className="mb-2 border border-[#363638] bg-[#151517] px-3 py-2.5"
    >
      <div className="flex items-start justify-between gap-3">
        <div>
          <p className="font-mono text-[10px] uppercase tracking-[0.16em] text-[#8d8d92]">
            Intent refinement · preview only
          </p>
          <p className="mt-1 font-sans text-[11px] leading-4 text-[#68686d]">
            Nothing runs until you accept the rewrite and press Send{model ? ` · ${model}` : ""}.
          </p>
        </div>
        <button
          type="button"
          onClick={onCancel}
          className="shrink-0 font-sans text-[11px] text-[#77777c] hover:text-[#c7c7cb]"
        >
          Keep original
        </button>
      </div>

      <div className="mt-2 grid gap-px overflow-hidden border border-[#2c2c2e] bg-[#2c2c2e] sm:grid-cols-2">
        <div className="min-w-0 bg-[#111113] p-2.5">
          <p className="font-mono text-[9px] uppercase tracking-[0.14em] text-[#5f5f64]">Original</p>
          <p className="mt-1.5 max-h-24 overflow-y-auto whitespace-pre-wrap font-sans text-[12px] leading-5 text-[#85858a]">
            {original}
          </p>
        </div>
        <div className="min-w-0 bg-[#171a1d] p-2.5">
          <p className="font-mono text-[9px] uppercase tracking-[0.14em] text-[#6f9ac9]">Refined</p>
          <p className="mt-1.5 max-h-24 overflow-y-auto whitespace-pre-wrap font-sans text-[12px] leading-5 text-[#d1d7dd]">
            {refined}
          </p>
        </div>
      </div>

      <div className="mt-2 flex items-center justify-end gap-3">
        <button
          type="button"
          onClick={onCancel}
          className="font-sans text-[11px] text-[#77777c] hover:text-[#c7c7cb]"
        >
          Cancel
        </button>
        <button
          type="button"
          onClick={onAccept}
          className="bg-[#d9e7f5] px-3 py-1.5 font-sans text-[11px] font-medium text-[#111820] hover:bg-[#eef6ff]"
        >
          Use refinement
        </button>
      </div>
    </section>
  );
}
