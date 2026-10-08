import React from "react";
import { createRoot } from "react-dom/client";
import { Renderer } from "@openuidev/react-lang";
import { library, libraryVersion, style } from "./library.mjs";
import { validateVisual } from "./validate.mjs";

const h = React.createElement;
const roots = new WeakMap();
class VisualBoundary extends React.Component {
  state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }
  render() { return this.state.failed ? h("p", { role: "status" }, "Visual unavailable. View the source below.") : this.props.children; }
}

window.CompanyOpenUI = Object.freeze({
  version: libraryVersion,
  render(element, response, { isStreaming = false } = {}) {
    if (!document.getElementById("company-openui-style")) {
      const sheet = document.createElement("style");
      sheet.id = "company-openui-style";
      sheet.textContent = style;
      document.head.prepend(sheet);
    }
    let root = roots.get(element);
    if (!root) { root = createRoot(element); roots.set(element, root); }
    let error;
    try { validateVisual(response, isStreaming); } catch (cause) { error = cause.message; }
    root.render(error
      ? h("div", { className: "oui-error", role: "status" }, error, h("details", null, h("summary", null, "View visual source"), h("pre", null, response)))
      : h(VisualBoundary, { key: response }, h(Renderer, { response, library, isStreaming, toolProvider: null, publishObservability: false })));
  },
});
