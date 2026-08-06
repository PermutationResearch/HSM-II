/**
 * The page-side runtime installed before any attunement code runs.
 *
 * It is idempotent: re-injecting it after a reload (or after a live edit) reuses the existing
 * `window.__attune` rather than stacking a second copy. Every attunement gets a lifecycle
 * object whose `dispose` tears down listeners, timers and DOM it created, so a live reload
 * replaces the previous instance cleanly instead of accumulating duplicates.
 */

export const ATTUNE_RUNTIME_VERSION = 1;

export function buildBootstrap(bindingName: string): string {
  return `(() => {
  const BINDING = ${JSON.stringify(bindingName)};
  const VERSION = ${ATTUNE_RUNTIME_VERSION};
  if (window.__attune && window.__attune.version === VERSION) return "reused";

  const pending = new Map();
  let seq = 0;

  const bridge = {
    call(query, params) {
      const send = window[BINDING];
      if (typeof send !== "function") {
        return Promise.reject(new Error("Company OS bridge is not attached"));
      }
      const callId = "c" + ++seq + "-" + Math.random().toString(36).slice(2, 8);
      return new Promise((resolve, reject) => {
        pending.set(callId, { resolve, reject });
        setTimeout(() => {
          if (pending.delete(callId)) reject(new Error("Company OS bridge timed out: " + query));
        }, 30000);
        send(JSON.stringify({ callId, query, params: params || {} }));
      });
    },
    settle(callId, ok, payload) {
      const entry = pending.get(callId);
      if (!entry) return;
      pending.delete(callId);
      if (ok) entry.resolve(payload);
      else entry.reject(new Error(String(payload)));
    },
  };

  const instances = new Map();

  function dispose(name) {
    const instance = instances.get(name);
    if (!instance) return false;
    instances.delete(name);
    try {
      instance.controller.abort();
    } catch (error) {
      console.warn("[attune] abort failed for " + name, error);
    }
    for (const cleanup of instance.cleanups.reverse()) {
      try {
        cleanup();
      } catch (error) {
        console.warn("[attune] cleanup failed for " + name, error);
      }
    }
    if (instance.root && instance.root.parentNode) instance.root.parentNode.removeChild(instance.root);
    return true;
  }

  function register(name) {
    dispose(name);
    const controller = new AbortController();
    const instance = { name, cleanups: [], controller, root: null };
    instances.set(name, instance);
    return {
      name,
      signal: controller.signal,
      read: (query, params) => bridge.call(query, params),
      onCleanup(fn) {
        if (typeof fn === "function") instance.cleanups.push(fn);
      },
      /** A container attached to <body> and removed automatically on dispose. */
      root() {
        if (!instance.root) {
          const element = document.createElement("div");
          element.setAttribute("data-attune-root", name);
          document.body.appendChild(element);
          instance.root = element;
        }
        return instance.root;
      },
      log: (...args) => console.log("[attune:" + name + "]", ...args),
    };
  }

  // A packaged Electron app usually ships a Content-Security-Policy. Under \`style-src 'self'\`
  // an injected <style> element is created and populated but never applied — it looks correct
  // in DevTools while having no effect. Page.setBypassCSP does not lift CSP on an
  // already-committed document, so it cannot rescue this without reloading the host app.
  // Constructable stylesheets are CSSOM, not inline content, so they apply under CSP.
  const sheets = new Map();
  const supportsConstructable = (() => {
    try {
      return typeof CSSStyleSheet === "function" && typeof new CSSStyleSheet().replaceSync === "function";
    } catch (error) {
      return false;
    }
  })();

  function styleElement(name, create) {
    const id = "attune-style-" + name;
    let element = document.getElementById(id);
    if (!element && create) {
      element = document.createElement("style");
      element.id = id;
      element.setAttribute("data-attune", name);
      (document.head || document.documentElement).appendChild(element);
    }
    return element;
  }

  function setStyle(name, css) {
    if (supportsConstructable) {
      let sheet = sheets.get(name);
      if (!sheet) {
        sheet = new CSSStyleSheet();
        sheets.set(name, sheet);
      }
      sheet.replaceSync(css);
      if (!document.adoptedStyleSheets.includes(sheet)) {
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
      }
      return "adopted";
    }
    styleElement(name, true).textContent = css;
    return "style-element";
  }

  function clearStyle(name) {
    const sheet = sheets.get(name);
    if (sheet) {
      sheets.delete(name);
      document.adoptedStyleSheets = document.adoptedStyleSheets.filter((entry) => entry !== sheet);
    }
    const element = styleElement(name, false);
    if (element && element.parentNode) element.parentNode.removeChild(element);
  }

  window.__attune = {
    version: VERSION,
    bridge,
    register,
    dispose,
    setStyle,
    clearStyle,
    active: () => Array.from(instances.keys()),
  };
  return "installed";
})()`;
}

/** Wrap an attunement's source so it receives its own scoped lifecycle object. */
export function wrapAttunementSource(name: string, source: string): string {
  return `(() => {
  const attune = window.__attune.register(${JSON.stringify(name)});
  try {
    (function (attune) {
${source}
    })(attune);
    return "applied";
  } catch (error) {
    window.__attune.dispose(${JSON.stringify(name)});
    throw error;
  }
})()`;
}
