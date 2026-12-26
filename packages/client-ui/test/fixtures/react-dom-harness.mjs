import { act, createElement } from "react";
import { createRoot } from "react-dom/client";

class FakeNode {
  constructor(nodeType, nodeName) {
    this.nodeType = nodeType;
    this.nodeName = nodeName;
    this.tagName = nodeName;
    this.childNodes = [];
    this.parentNode = null;
    this.ownerDocument = null;
    this.style = {
      setProperty(name, value) {
        this[name] = value == null ? "" : String(value);
      },
      removeProperty(name) {
        delete this[name];
      },
    };
    this._attrs = new Map();
    this._text = undefined;
  }
  get firstChild() {
    return this.childNodes[0] ?? null;
  }
  get lastChild() {
    return this.childNodes[this.childNodes.length - 1] ?? null;
  }
  get nextSibling() {
    const i = this.parentNode?.childNodes.indexOf(this) ?? -1;
    return i >= 0 ? (this.parentNode.childNodes[i + 1] ?? null) : null;
  }
  appendChild(child) {
    if (child.parentNode) child.parentNode.removeChild(child);
    child.parentNode = this;
    child.ownerDocument = this.ownerDocument ?? this;
    this.childNodes.push(child);
    return child;
  }
  insertBefore(child, before) {
    if (!before) return this.appendChild(child);
    if (child.parentNode) child.parentNode.removeChild(child);
    child.parentNode = this;
    child.ownerDocument = this.ownerDocument ?? this;
    const idx = this.childNodes.indexOf(before);
    this.childNodes.splice(idx >= 0 ? idx : this.childNodes.length, 0, child);
    return child;
  }
  removeChild(child) {
    const idx = this.childNodes.indexOf(child);
    if (idx >= 0) this.childNodes.splice(idx, 1);
    child.parentNode = null;
    return child;
  }
  setAttribute(name, value) {
    this._attrs.set(name, String(value));
  }
  removeAttribute(name) {
    this._attrs.delete(name);
  }
  getAttribute(name) {
    return this._attrs.get(name) ?? null;
  }
  contains(target) {
    let cursor = target;
    while (cursor) {
      if (cursor === this) return true;
      cursor = cursor.parentNode ?? null;
    }
    return false;
  }
  addEventListener() {}
  removeEventListener() {}
  set textContent(value) {
    this.childNodes = [];
    this._text = String(value);
  }
  get textContent() {
    return this._text ?? this.childNodes.map((child) => child.textContent).join("");
  }
}

class FakeIFrameElement extends FakeNode {}

let cachedDoc = null;

/** Install a minimal DOM sufficient for React `createRoot` + `act` hook tests in Node. */
export function ensureFakeDom() {
  if (cachedDoc) return cachedDoc;
  const doc = new FakeNode(9, "#document");
  doc.defaultView = globalThis;
  doc.documentElement = new FakeNode(1, "HTML");
  doc.body = new FakeNode(1, "BODY");
  doc.documentElement.ownerDocument = doc;
  doc.body.ownerDocument = doc;
  doc.createElement = (tag) => {
    const node = new FakeNode(1, tag.toUpperCase());
    node.ownerDocument = doc;
    return node;
  };
  doc.createElementNS = (_ns, tag) => {
    const node = new FakeNode(1, tag.toUpperCase());
    node.ownerDocument = doc;
    return node;
  };
  doc.createTextNode = (text) => {
    const node = new FakeNode(3, "#text");
    node.nodeValue = String(text);
    node._text = String(text);
    node.ownerDocument = doc;
    return node;
  };
  doc.createComment = (text) => {
    const node = new FakeNode(8, "#comment");
    node.nodeValue = String(text);
    node.ownerDocument = doc;
    return node;
  };
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  globalThis.window = globalThis;
  globalThis.document = doc;
  globalThis.Node = FakeNode;
  globalThis.Element = FakeNode;
  globalThis.HTMLElement = FakeNode;
  globalThis.HTMLIFrameElement = FakeIFrameElement;
  cachedDoc = doc;
  return doc;
}

function HookHarness({ useHook, props, onValue }) {
  onValue(useHook(props));
  return null;
}

/** Mount a React hook inside a detached fake DOM container with `rerender` and `unmount` helpers. */
export async function mountHook(useHook, initialProps) {
  const doc = ensureFakeDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  let latest;
  const onValue = (value) => {
    latest = value;
  };
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(HookHarness, { useHook, props: initialProps, onValue }));
  });
  return {
    current: () => latest,
    async rerender(nextProps) {
      await act(async () => {
        root.render(createElement(HookHarness, { useHook, props: nextProps, onValue }));
      });
    },
    async flush(fn = async () => {}) {
      await act(async () => {
        await fn();
      });
    },
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    },
  };
}
