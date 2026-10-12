import React from "react";
import { defineComponent } from "@openuidev/react-lang";
import { z } from "zod/v4";

const h = React.createElement;
const seats = z.number().int().min(1).max(100000);
const props = z.object({
  title: z.string().max(8000),
  initialSeats: seats,
  minSeats: seats,
  maxSeats: seats,
  unitPrice: z.number().finite().min(0).max(1000000),
  currency: z.enum(["USD", "CAD", "EUR", "GBP"]),
  caption: z.string().max(8000).describe("Price source, billing period, and whether illustrative"),
}).refine(p => p.minSeats <= p.initialSeats && p.initialSeats <= p.maxSeats, { message: "Initial seats must be within the range" });

function Calculator({ props }) {
  const [selected, setSelected] = React.useState(props.initialSeats);
  const id = React.useId();
  // Streaming may change the bounds. Clamp the visible value without resetting
  // the user's choice when explanatory text or other components arrive.
  const value = Math.max(props.minSeats, Math.min(props.maxSeats, selected));
  const price = new Intl.NumberFormat("en-US", { style: "currency", currency: props.currency }).format(value * props.unitPrice);
  return h("section", { className: "oui-card" },
    h("h3", null, props.title),
    h("label", { htmlFor: id }, `Seats: ${value}`),
    h("input", { id, type: "range", min: props.minSeats, max: props.maxSeats, step: 1, value,
      onChange: event => setSelected(Number(event.target.value)), "aria-label": "Seats" }),
    h("output", { htmlFor: id, "aria-live": "polite" }, price),
    h("p", { className: "oui-text" }, props.caption));
}

export const PricingCalculator = defineComponent({
  name: "PricingCalculator",
  description: "Local seat slider and price estimate. No model call or purchase. Always identify the source and billing period in caption.",
  props,
  component: Calculator,
});
