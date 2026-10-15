import React from "react";
import { defineComponent } from "@openuidev/react-lang";
import { catalogByName } from "./catalog.mjs";

const h = React.createElement;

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
  ...catalogByName.get("PricingCalculator"), component: Calculator,
});
