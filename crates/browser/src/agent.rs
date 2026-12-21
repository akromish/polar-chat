use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Snapshot,
    Click {
        reference: String,
    },
    Type {
        reference: String,
        text: String,
        submit: bool,
    },
    Press {
        key: String,
    },
    Scroll {
        pixels: i64,
    },
    WaitFor {
        text: String,
        timeout_ms: u64,
    },
    Selection,
}

pub(crate) const PRELUDE: &str = r#"
const state = (globalThis.__polar ??= { refs: new Map(), ids: new WeakMap(), next: 1 });
function refFor(element) {
  let reference = state.ids.get(element);
  if (!reference) {
    reference = "e" + state.next++;
    state.ids.set(element, reference);
    state.refs.set(reference, new WeakRef(element));
  }
  return reference;
}
function find(reference) {
  const element = state.refs.get(reference)?.deref();
  if (!element || !element.isConnected) {
    throw new Error("There is no element " + reference + " on the page now. Take a new snapshot.");
  }
  return element;
}
function centre(element) {
  element.scrollIntoView({ block: "center", inline: "center" });
  const box = element.getBoundingClientRect();
  return { clientX: box.left + box.width / 2, clientY: box.top + box.height / 2 };
}
function key(target, name) {
  const init = { key: name, bubbles: true, cancelable: true, composed: true };
  const allowed = target.dispatchEvent(new KeyboardEvent("keydown", init));
  target.dispatchEvent(new KeyboardEvent("keyup", init));
  if (allowed && name === "Enter" && target.form && target.tagName !== "TEXTAREA") {
    target.form.requestSubmit ? target.form.requestSubmit() : target.form.submit();
  }
}
"#;

const SNAPSHOT: &str = r#"
const lines = [];
const limit = 24000;
let size = 0;
const clip = (text, length) => {
  text = text.replace(/\s+/g, " ").trim();
  return text.length > length ? text.slice(0, length - 1) + "…" : text;
};
const hidden = (element) => {
  const style = getComputedStyle(element);
  if (style.display === "none" || style.visibility === "hidden" || element.hidden) return true;
  const box = element.getBoundingClientRect();
  return box.width === 0 && box.height === 0 && style.position !== "fixed";
};
const labelOf = (element) => {
  const aria = element.getAttribute("aria-label");
  if (aria) return aria;
  const by = element.getAttribute("aria-labelledby");
  if (by) {
    const text = by.split(/\s+/).map((id) => document.getElementById(id)?.innerText ?? "").join(" ");
    if (text.trim()) return text;
  }
  if (element.labels && element.labels.length) return element.labels[0].innerText;
  return element.getAttribute("alt") || element.getAttribute("title") || element.getAttribute("placeholder") || element.innerText || element.value || "";
};
const roleOf = (element) => {
  const explicit = element.getAttribute("role");
  if (explicit) return explicit;
  const tag = element.tagName.toLowerCase();
  if (tag === "a" && element.hasAttribute("href")) return "link";
  if (tag === "button" || tag === "summary") return "button";
  if (tag === "select") return "combobox";
  if (tag === "textarea") return "textbox";
  if (tag === "img") return "img";
  if (/^h[1-6]$/.test(tag)) return "heading";
  if (tag === "input") {
    const type = (element.getAttribute("type") || "text").toLowerCase();
    if (type === "hidden") return null;
    if (["button", "submit", "reset", "image"].includes(type)) return "button";
    if (type === "checkbox" || type === "radio") return type;
    return "textbox";
  }
  if (element.isContentEditable && !element.parentElement?.isContentEditable) return "textbox";
  return null;
};
const interactive = new Set(["link", "button", "textbox", "checkbox", "radio", "combobox", "searchbox", "menuitem", "tab", "switch", "option", "slider", "spinbutton"]);
const emit = (depth, text) => {
  if (size > limit) return;
  const line = "  ".repeat(depth) + "- " + text;
  size += line.length + 1;
  lines.push(line);
};
const walk = (node, depth) => {
  for (const child of node.childNodes) {
    if (size > limit) return;
    if (child.nodeType === Node.TEXT_NODE) {
      const text = clip(child.textContent, 200);
      if (text) emit(depth, "text: " + JSON.stringify(text));
      continue;
    }
    if (child.nodeType !== Node.ELEMENT_NODE) continue;
    if (["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "SVG"].includes(child.tagName.toUpperCase())) continue;
    if (hidden(child)) continue;
    const role = roleOf(child);
    if (role && (interactive.has(role) || role === "heading" || role === "img")) {
      let line = role + " " + JSON.stringify(clip(labelOf(child), 80));
      if (role === "heading") line += " [level=" + (child.tagName[1] || child.getAttribute("aria-level") || "") + "]";
      if (role === "link") line += " [href=" + clip(child.getAttribute("href"), 100) + "]";
      if (role === "textbox" || role === "combobox") line += " [value=" + JSON.stringify(clip(child.value ?? child.innerText ?? "", 80)) + "]";
      if (role === "checkbox" || role === "radio") line += child.checked ? " [checked]" : "";
      if (child.disabled) line += " [disabled]";
      if (interactive.has(role)) line += " [ref=" + refFor(child) + "]";
      emit(depth, line);
      continue;
    }
    walk(child, depth);
  }
};
walk(document.body ?? document.documentElement, 0);
const header = "Page: " + document.title + "\nURL: " + location.href + "\n";
return header + lines.join("\n") + (size > limit ? "\n- (the page goes on; scroll and take another snapshot)" : "");
"#;

const CLICK: &str = r#"
const element = find(input.reference);
const point = centre(element);
const init = { bubbles: true, cancelable: true, composed: true, button: 0, ...point };
element.dispatchEvent(new PointerEvent("pointerdown", init));
element.dispatchEvent(new MouseEvent("mousedown", init));
element.focus?.({ preventScroll: true });
element.dispatchEvent(new PointerEvent("pointerup", init));
element.dispatchEvent(new MouseEvent("mouseup", init));
element.click();
return "Clicked " + input.reference + ".";
"#;

const TYPE: &str = r#"
const element = find(input.reference);
centre(element);
element.focus();
if (element.isContentEditable) {
  document.execCommand("selectAll");
  document.execCommand("insertText", false, input.text);
} else {
  element.value = input.text;
  element.dispatchEvent(new InputEvent("input", { bubbles: true, data: input.text, inputType: "insertText" }));
  element.dispatchEvent(new Event("change", { bubbles: true }));
}
if (input.submit) key(element, "Enter");
return "Typed into " + input.reference + (input.submit ? " and pressed Enter." : ".");
"#;

const PRESS: &str = r#"
key(document.activeElement ?? document.body, input.key);
return "Pressed " + input.key + ".";
"#;

const SCROLL: &str = r#"
window.scrollBy({ top: input.pixels, behavior: "instant" });
return "Scrolled to " + Math.round(window.scrollY) + " of " + Math.round(document.documentElement.scrollHeight - innerHeight) + ".";
"#;

const WAIT_FOR: &str = r#"
const deadline = Date.now() + input.timeout_ms;
while (Date.now() < deadline) {
  if ((document.body?.innerText ?? "").includes(input.text)) return "The page shows " + JSON.stringify(input.text) + ".";
  await new Promise((resolve) => setTimeout(resolve, 100));
}
throw new Error("The page did not show " + JSON.stringify(input.text) + " within " + input.timeout_ms + " ms.");
"#;

const SELECTION: &str = r#"
return String(getSelection() ?? "");
"#;

impl Action {
    pub(crate) fn script(&self) -> (&'static str, Value) {
        match self {
            Action::Snapshot => (SNAPSHOT, json!({})),
            Action::Click { reference } => (CLICK, json!({ "reference": reference })),
            Action::Type {
                reference,
                text,
                submit,
            } => (
                TYPE,
                json!({ "reference": reference, "text": text, "submit": submit }),
            ),
            Action::Press { key } => (PRESS, json!({ "key": key })),
            Action::Scroll { pixels } => (SCROLL, json!({ "pixels": pixels })),
            Action::WaitFor { text, timeout_ms } => {
                (WAIT_FOR, json!({ "text": text, "timeout_ms": timeout_ms }))
            }
            Action::Selection => (SELECTION, json!({})),
        }
    }
}

pub(crate) fn function_body(script: &str) -> String {
    format!(
        "const input = JSON.parse(raw);\n{PRELUDE}\nconst output = await (async () => {{\n{script}\n}})();\nreturn typeof output === \"string\" ? output : JSON.stringify(output ?? null);"
    )
}
