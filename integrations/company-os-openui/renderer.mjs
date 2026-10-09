import React from "react";
import { createRoot } from "react-dom/client";
import { Renderer } from "@openuidev/react-lang";
import { components, library, libraryVersion, style } from "./library.mjs";
import { VisualContext } from "./forms.mjs";
import { validateCompiled } from "./compiler.mjs";
import { validateVisual } from "./validate.mjs";

const h = React.createElement;
const roots = new WeakMap();
class VisualBoundary extends React.Component {
  state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }
  componentDidUpdate(previous) {
    if (this.state.failed && previous.response !== this.props.response) this.setState({ failed: false });
  }
  render() { return this.state.failed ? h("p", { role: "status" }, "Visual unavailable. View the source below.") : this.props.children; }
}

window.CompanyOpenUI = Object.freeze({
  version: libraryVersion,
  renderCompiled(element, compiled, {state={},onState,onSubmit}={}) {
    validateCompiled(compiled);
    if (!document.getElementById("company-openui-style")) {
      const sheet=document.createElement("style"); sheet.id="company-openui-style"; sheet.textContent=style; document.head.prepend(sheet);
    }
    let root=roots.get(element);
    if(!root) { root=createRoot(element); roots.set(element,root); }
    const renderNode=node=>node?h(components.find(c=>c.name===node.typeName).component,{key:node.key,props:node.props,renderNode}):null;
    root.render(h(VisualBoundary,{response:compiled},h(VisualContext.Provider,{value:{state,onState,onSubmit,bindings:compiled.bindings}},renderNode(compiled.root))));
  },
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
      : h(VisualBoundary, { response }, h(Renderer, { response, library, isStreaming, toolProvider: null, publishObservability: false })));
  },
});
