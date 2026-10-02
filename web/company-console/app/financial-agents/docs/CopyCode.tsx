"use client";

import { useState } from "react";
import { Check, Copy } from "lucide-react";
import styles from "./docs.module.css";

export function CopyCode({ code }: { code: string }) {
  const [copied, setCopied] = useState(false);

  async function onCopy() {
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      setCopied(false);
    }
  }

  return <button type="button" className={styles.copyButton} onClick={() => void onCopy()} aria-label={copied ? "Copied code" : "Copy code"}>{copied ? <Check size={14} /> : <Copy size={14} />}{copied ? "Copied" : "Copy"}</button>;
}
