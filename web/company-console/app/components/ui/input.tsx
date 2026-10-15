"use client";

import * as React from "react"

import { cn } from "../../lib/utils"

function Input({ className, type, ...props }: React.ComponentProps<"input">) {
  return (
    <input
      type={type}
      data-slot="input"
      className={cn(
        "file:text-foreground placeholder:text-[color:var(--text-faint)] selection:bg-primary selection:text-primary-foreground border-input h-9 w-full min-w-0 rounded-md border bg-surface-sunk px-3 py-1 text-base text-foreground transition-[color,border-color,box-shadow] duration-[120ms] outline-none file:inline-flex file:h-7 file:border-0 file:bg-transparent file:text-sm file:font-medium disabled:pointer-events-none disabled:cursor-not-allowed disabled:opacity-50 md:text-[13px]",
        "focus-visible:border-[color:color-mix(in_srgb,var(--accent-mint)_75%,var(--border))] focus-visible:shadow-[0_0_0_1px_color-mix(in_srgb,var(--accent-mint)_75%,var(--border))]",
        "aria-invalid:border-destructive",
        className
      )}
      {...props}
    />
  )
}

export { Input }
