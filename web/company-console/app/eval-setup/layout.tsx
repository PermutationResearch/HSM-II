export default function EvalSetupLayout({ children }: { children: React.ReactNode }) {
  return (
    <div className="min-h-screen bg-[--nd-black] font-sans antialiased">
      {children}
    </div>
  );
}
