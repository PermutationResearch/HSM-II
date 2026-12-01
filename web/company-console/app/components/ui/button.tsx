"use client";

import * as React from "react"
import { cva, type VariantProps } from "class-variance-authority"
import { Slot } from "@radix-ui/react-slot"

import { cn } from "../../lib/utils"

const buttonVariants = cva(
  "inline-flex items-center justify-center gap-2 whitespace-nowrap rounded-lg text-[13px] font-semibold transition-[color,background-color,border-color,opacity] duration-[120ms] disabled:pointer-events-none disabled:opacity-50 active:opacity-80 [&_svg]:pointer-events-none [&_svg:not([class*='size-'])]:size-4 shrink-0 [&_svg]:shrink-0 outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[color:color-mix(in_srgb,var(--ring)_65%,transparent)] aria-invalid:border-destructive",
  {
    variants: {
      variant: {
        default: "bg-primary text-primary-foreground hover:opacity-90",
        destructive:
          "border border-[color:var(--negative-line)] bg-[color:var(--negative-soft)] text-[color:var(--negative)] hover:bg-[color:color-mix(in_srgb,var(--negative)_18%,transparent)]",
        outline:
          "border border-border bg-card text-foreground hover:bg-fill",
        secondary:
          "border border-border bg-secondary text-secondary-foreground hover:bg-[color:var(--hover-fill)]",
        ghost:
          "text-muted-foreground hover:bg-fill hover:text-foreground",
        link: "text-primary underline-offset-4 hover:underline",
      },
      size: {
        default: "h-9 px-4 py-2 has-[>svg]:px-3",
        xs: "h-6 gap-1 rounded-md px-2 text-[11px] font-medium has-[>svg]:px-1.5 [&_svg:not([class*='size-'])]:size-3",
        sm: "h-8 gap-1.5 px-3 text-[12px] has-[>svg]:px-2.5",
        lg: "h-10 px-6 text-[14px] has-[>svg]:px-4",
        icon: "size-9",
        "icon-xs": "size-6 rounded-md [&_svg:not([class*='size-'])]:size-3",
        "icon-sm": "size-8",
        "icon-lg": "size-10",
      },
    },
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  }
)

type ButtonRenderProps = React.HTMLAttributes<HTMLElement> & {
  type?: React.ComponentProps<"button">["type"];
  [key: `data-${string}`]: string | null | undefined;
};

function Button({
  className,
  variant = "default",
  size = "default",
  asChild = false,
  render,
  children,
  type,
  ...props
}: React.ComponentProps<"button"> &
  VariantProps<typeof buttonVariants> & {
    asChild?: boolean
    render?: React.ReactElement
}) {
  if (render) {
    const renderProps: ButtonRenderProps = {
      ...props,
      className: cn(buttonVariants({ variant, size, className }), render.props.className),
      children,
      "data-slot": "button",
      "data-variant": variant,
      "data-size": size,
    }
    if (type) {
      renderProps.type = type
    } else if (render.type === "button") {
      renderProps.type = "button"
    }
    // SAFETY: render is a React element and renderProps contains only HTML attributes for its clone.
    return React.cloneElement(render, {
      ...renderProps,
    } as React.HTMLAttributes<HTMLElement>)
  }

  const Comp = asChild ? Slot : "button"

  return (
    <Comp
      {...(!asChild ? { type: type ?? "button" } : type ? { type } : {})}
      data-slot="button"
      data-variant={variant}
      data-size={size}
      className={cn(buttonVariants({ variant, size, className }))}
      {...props}
    >
      {children}
    </Comp>
  )
}

export { Button, buttonVariants }
