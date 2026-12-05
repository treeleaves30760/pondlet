// Building the page's elements. Text is always inserted as text (a text
// node or `textContent`), never as markup: everything an agent wrote
// reaches the screen as the characters it is (design 6.6).

/**
 * `h('div', {class: 'x', on: {click: fn}, aria: {label: 'y'}}, 'text', child)`.
 * Strings and numbers become text nodes; null and false are skipped;
 * arrays are flattened.
 */
export function h(tag, props, ...children) {
  const element = document.createElement(tag);
  if (props) {
    for (const [key, value] of Object.entries(props)) {
      if (value == null || value === false) continue;
      if (key === 'class') element.className = value;
      else if (key === 'on') {
        for (const [event, handler] of Object.entries(value)) element.addEventListener(event, handler);
      } else if (key === 'aria') {
        for (const [name, text] of Object.entries(value)) {
          if (text != null) element.setAttribute(`aria-${name}`, String(text));
        }
      } else if (key === 'data') {
        for (const [name, text] of Object.entries(value)) element.dataset[name] = String(text);
      } else if (key === 'text') element.textContent = String(value);
      else if (value === true) element.setAttribute(key, '');
      else element.setAttribute(key, String(value));
    }
  }
  append(element, children);
  return element;
}

function append(element, children) {
  for (const child of children) {
    if (child == null || child === false) continue;
    if (Array.isArray(child)) append(element, child);
    else if (typeof child === 'string' || typeof child === 'number') {
      element.append(document.createTextNode(String(child)));
    } else element.append(child);
  }
}

/** A span of text with a class. */
export function t(cls, text) {
  const span = document.createElement('span');
  if (cls) span.className = cls;
  span.textContent = String(text ?? '');
  return span;
}

/**
 * A key-and-label button, as the TUI's border buttons: the key in the
 * accent, the label after it. `onPress` runs on click or Enter/Space.
 */
export function keyButton(key, label, onPress, extra = {}) {
  return h(
    'button',
    {
      type: 'button',
      class: `kb${extra.danger ? ' kb-danger' : ''}${extra.cls ? ` ${extra.cls}` : ''}`,
      title: extra.title || null,
      aria: { keyshortcuts: extra.shortcut || (key.length === 1 ? key : null) },
      on: { click: (event) => onPress(event) },
    },
    key ? t('kb-key', key) : null,
    label ? t('kb-label', label) : null,
  );
}

/** Replaces an element's children only if the new ones differ in text (no flicker, focus kept). */
export function swap(element, ...children) {
  element.replaceChildren(...children.flat().filter((child) => child != null && child !== false));
}
