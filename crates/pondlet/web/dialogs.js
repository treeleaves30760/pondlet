// Dialogs: a confirmation (every destructive action asks first and says
// what will happen, in the future tense), an input (message, channel, run,
// board), the keys, the layouts, "save as", and a terminal's history. All
// in a modal <dialog>: focus stays inside, Esc cancels with "cancelled".

import { h, keyButton, t } from './dom.js';
import { submit } from './model.js';
import { idFrom, isLayoutId } from './layout.js';

let current = null;

export function isOpen() {
  return current != null;
}

function open(app, { title, label, body, buttons, onKey, wide, focus }) {
  close();
  const dialog = h(
    'dialog',
    { class: `dlg${wide ? ' dlg-wide' : ''}`, aria: { labelledby: 'dlg-title' } },
    h('div', { class: 'dlg-head' }, h('h2', { id: 'dlg-title' }, title), label ? t('dlg-label', label) : null),
    h('div', { class: 'dlg-body' }, body),
    buttons ? h('div', { class: 'dlg-buttons' }, buttons) : null,
  );
  const cancel = (event) => {
    if (event) event.preventDefault();
    close();
    app.flash('info', 'cancelled');
  };
  dialog.addEventListener('cancel', cancel);
  dialog.addEventListener('keydown', (event) => {
    if (onKey && onKey(event)) {
      event.preventDefault();
      event.stopPropagation();
    }
  });
  dialog.addEventListener('click', (event) => {
    // A click on the backdrop (outside the dialog's box) cancels.
    if (event.target === dialog) cancel(event);
  });
  document.body.append(dialog);
  current = { dialog, cancel, previous: document.activeElement };
  dialog.showModal();
  const first = focus ? dialog.querySelector(focus) : null;
  if (first) first.focus();
  return { dialog, cancel };
}

export function close() {
  if (!current) return;
  const { dialog, previous } = current;
  current = null;
  dialog.close();
  dialog.remove();
  if (previous && previous.isConnected && typeof previous.focus === 'function') previous.focus();
}

/**
 * How a confirmation starts: a destructive one (`danger`, the flag that
 * makes its button red) with the focus on cancel, so Enter does nothing
 * harmful; `y` confirms, as in the TUI.
 */
export function confirmPlan(spec) {
  return { focus: spec.danger ? 'cancel' : 'confirm' };
}

/**
 * A key in a confirmation, with the focus on `focused` (`cancel` or
 * `confirm`): `yes`, `cancel`, or null (the browser's: Tab moves on).
 * Enter and Space act on the focused button.
 */
export function confirmKey(key, focused) {
  if (key === 'y' || key === 'Y') return 'yes';
  if (key === 'n' || key === 'N' || key === 'q' || key === 'Q' || key === 'Escape') return 'cancel';
  if (key === 'Enter' || key === ' ') return focused === 'confirm' ? 'yes' : 'cancel';
  return null;
}

/** Asks before a destructive action: y does it; n / q / Esc, or Enter on cancel, cancel. */
export function confirm(app, spec) {
  const yes = () => {
    close();
    app.job(spec.yes);
  };
  const plan = confirmPlan(spec);
  const { cancel } = open(app, {
    title: spec.title,
    body: h('ul', { class: 'dlg-lines' }, spec.body.map((text) => h('li', null, text))),
    buttons: [
      keyButton('esc', 'cancel', (event) => cancel(event), { cls: 'kb-quiet dlg-cancel' }),
      keyButton('y', spec.confirm || 'yes', yes, { danger: spec.danger, cls: 'kb-primary dlg-confirm' }),
    ],
    focus: plan.focus === 'cancel' ? '.dlg-cancel' : '.dlg-confirm',
    onKey: (event) => {
      const active = document.activeElement;
      const focused = active && active.classList.contains('dlg-confirm') ? 'confirm' : 'cancel';
      const outcome = confirmKey(event.key, focused);
      if (outcome === 'yes') yes();
      else if (outcome === 'cancel') cancel(event);
      return outcome != null;
    },
  });
}

/** An input: one line (or a channel / workflow and a line). Enter sends. */
export function input(app, spec) {
  const { purpose } = spec;
  const fields = [];
  let choice = null;
  if (purpose.kind === 'channel' || purpose.kind === 'run') {
    const options = purpose.kind === 'channel' ? purpose.channels : purpose.workflows;
    choice = h(
      'select',
      { class: 'field-select', id: 'dlg-choice', aria: { label: purpose.kind === 'channel' ? 'channel' : 'workflow' } },
      options.map((name) => h('option', { value: name }, purpose.kind === 'channel' ? `#${name}` : name)),
    );
    fields.push(h('label', { class: 'field', for: 'dlg-choice' }, t('field-label', purpose.kind === 'channel' ? 'channel' : 'workflow'), choice));
  }
  const multiline = purpose.kind === 'message' || purpose.kind === 'run';
  const text = h(multiline ? 'textarea' : 'input', {
    class: 'field-text',
    id: 'dlg-text',
    rows: multiline ? '3' : null,
    type: multiline ? null : 'text',
    autocomplete: 'off',
    spellcheck: 'true',
    aria: { describedby: 'dlg-hint dlg-error' },
  });
  const label = { message: 'message', channel: 'message', run: 'task', board: 'line' }[purpose.kind];
  fields.push(h('label', { class: 'field', for: 'dlg-text' }, t('field-label', label), text));
  const error = h('div', { class: 'dlg-error', id: 'dlg-error', role: 'alert' });
  const send = () => {
    const outcome = submit(purpose, {
      text: text.value,
      channel: choice && purpose.kind === 'channel' ? choice.value : null,
      workflow: choice && purpose.kind === 'run' ? choice.value : null,
    });
    if (outcome.error) {
      error.textContent = outcome.error;
      text.focus();
      return;
    }
    close();
    app.job(outcome.job);
  };
  text.addEventListener('input', () => {
    error.textContent = '';
  });
  const { cancel } = open(app, {
    title: spec.title,
    body: [fields, h('p', { class: 'dlg-hint', id: 'dlg-hint' }, spec.hint), error],
    buttons: [
      keyButton('esc', 'cancel', (event) => cancel(event), { cls: 'kb-quiet' }),
      keyButton('⏎', purpose.kind === 'run' ? 'start' : purpose.kind === 'board' ? 'append' : 'send', send, { cls: 'kb-primary' }),
    ],
    focus: '#dlg-text',
    onKey: (event) => {
      // Enter sends; Shift+Enter is a new line in a message.
      if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
        send();
        return true;
      }
      return false;
    },
  });
}

const HELP_LEFT = [
  ['↑ ↓  j k', 'move, or scroll a box'],
  ['PgUp PgDn', 'a page up / down'],
  ['Home End', 'the top / the end (g G)'],
  ['tab', 'the next control (shift-tab back)'],
  ['1-9', 'switch tab'],
  ['w', 'next panel in a box'],
  ['v', 'inbox / reports'],
  ['L', 'next layout'],
  ['?', 'these keys'],
];

const HELP_RIGHT = [
  ['⏎  a', 'attach: its terminal, full size (Ctrl-] returns)'],
  ['m', 'message the agent'],
  ['c', 'message a #channel'],
  ['s', 'stop / start the agent'],
  ['x', 'remove the agent'],
  ['u  d', 'up / down the team'],
  ['r  R', 'start / stop a run'],
  ['b', 'append to the board'],
  ['S', 'stop the daemon'],
  ['i', 'write a starter team file'],
  ['M', "a mod's actions for the selection"],
];

export function help(app) {
  const column = (items) =>
    h(
      'dl',
      { class: 'keys' },
      items.map(([key, what]) => [h('dt', null, t('k', key)), h('dd', null, what)]),
    );
  open(app, {
    title: 'keys',
    label: 'any key closes',
    wide: true,
    body: [
      h('div', { class: 'keys-cols' }, column(HELP_LEFT), column(HELP_RIGHT)),
      h(
        'p',
        { class: 'dlg-hint' },
        'Every key shown in a box is a button too. Destructive keys ask first; esc, n or q cancel. ' +
          'In a terminal you clicked, keys go to its program: Ctrl-] gives them back to the page.',
      ),
    ],
    buttons: [keyButton('esc', 'close', () => close(), { cls: 'kb-quiet' })],
    focus: '.kb',
    onKey: (event) => {
      if (event.key.length === 1 || event.key === 'Enter' || event.key === 'Escape') {
        close();
        return true;
      }
      return false;
    },
  });
}

/** The layouts: pick one for this tab (nothing is written), or save the current one. */
export function layouts(app) {
  const list = h('div', { class: 'choices', role: 'radiogroup', aria: { label: 'layouts' } });
  for (const layout of app.layouts) {
    const chosen = layout.id === app.layout.id;
    list.append(
      h(
        'button',
        {
          type: 'button',
          class: `choice${chosen ? ' chosen' : ''}`,
          role: 'radio',
          aria: { checked: chosen ? 'true' : 'false' },
          on: {
            click: () => {
              close();
              app.useLayout(layout.id);
            },
          },
        },
        h('span', { class: 'choice-head' }, t('choice-name', layout.name), t('choice-id', layout.id)),
        layout.description ? t('choice-desc', layout.description) : null,
        h(
          'span',
          { class: 'choice-meta' },
          `${layout.from}${layout.id === app.activeId ? ' · active' : ''}${
            layout.shadows && layout.shadows.length ? ` · wins over ${layout.shadows.join(', ')}` : ''
          } · ${layout.tabs.map((tab) => tab.title).join(', ')}`,
        ),
      ),
    );
  }
  // *(step 12)* The official templates, apart and marked: choosing one tries
  // it in this tab without copying it (as `pondlet tui --layout <id>`);
  // "add to my layouts" is `pondlet layout apply <id>`.
  const templates = h('div', { class: 'choices', role: 'radiogroup', aria: { label: 'templates' } });
  for (const template of app.templates || []) {
    const chosen = template.id === app.layout.id && app.layout.from === 'template';
    templates.append(
      h(
        'div',
        { class: 'choice-row' },
        h(
          'button',
          {
            type: 'button',
            class: `choice choice-template${chosen ? ' chosen' : ''}`,
            role: 'radio',
            aria: { checked: chosen ? 'true' : 'false' },
            on: {
              click: () => {
                close();
                app.useLayout(template.id);
                app.flash(
                  'info',
                  template.copied
                    ? `layout ${template.id} - ${template.name} (yours: added before)`
                    : `trying the template ${template.id} in this tab; nothing was copied - L, then "add to my layouts", keeps it`,
                );
              },
            },
          },
          h('span', { class: 'choice-head' }, t('choice-name', template.name), t('choice-id', template.id), t('choice-tag', 'template')),
          template.description ? t('choice-desc', template.description) : null,
          h(
            'span',
            { class: 'choice-meta' },
            `${template.copied ? 'in your layouts' : 'not in your layouts'} · ${template.tabs.map((tab) => tab.title).join(', ')}`,
          ),
        ),
        template.copied
          ? null
          : keyButton('', 'add to my layouts', () => {
              close();
              app.addTemplate(template.id);
            }, { cls: 'kb-quiet choice-add', title: `copy ${template.id} into your layouts and make it active (pondlet layout apply ${template.id})` }),
      ),
    );
  }
  open(app, {
    title: 'layouts',
    label: 'switching changes this tab only',
    wide: true,
    body: [
      list,
      templates.childElementCount
        ? [h('h3', { class: 'choice-group' }, 'templates'), h('p', { class: 'dlg-hint' }, 'Not in the L cycle: try one here, or add it to your layouts.'), templates]
        : null,
      app.layoutErrors.length
        ? h('div', { class: 'dlg-error' }, app.layoutErrors.map((text) => h('div', null, text)))
        : null,
    ],
    buttons: [
      keyButton('esc', 'close', () => close(), { cls: 'kb-quiet' }),
      keyButton('', 'save this arrangement as…', () => saveAs(app), { cls: 'kb-primary' }),
    ],
    focus: '.choice.chosen',
    onKey: (event) => {
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        const items = [...list.querySelectorAll('.choice'), ...templates.querySelectorAll('.choice')];
        const at = items.indexOf(document.activeElement);
        const next = items[(at + (event.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length];
        if (next) next.focus();
        return true;
      }
      return false;
    },
  });
}

/** "Save as": the layout with the sizes dragged in this tab, as one of the user's. */
export function saveAs(app) {
  const name = h('input', { class: 'field-text', id: 'dlg-name', type: 'text', autocomplete: 'off', value: `${app.layout.name} (mine)` });
  const id = h('input', { class: 'field-text mono', id: 'dlg-id', type: 'text', autocomplete: 'off', value: idFrom(`${app.layout.id}-mine`) });
  const replace = h('input', { type: 'checkbox', id: 'dlg-replace' });
  const error = h('div', { class: 'dlg-error', role: 'alert' });
  let idTouched = false;
  name.addEventListener('input', () => {
    if (!idTouched) id.value = idFrom(name.value);
  });
  id.addEventListener('input', () => {
    idTouched = true;
    error.textContent = '';
  });
  const save = async () => {
    const wanted = id.value.trim();
    if (!isLayoutId(wanted)) {
      error.textContent = 'an id is 1-40 of a-z, 0-9 and "-", not starting with "-"';
      id.focus();
      return;
    }
    const outcome = await app.saveLayout(wanted, name.value.trim() || wanted, replace.checked);
    if (outcome.error) {
      error.textContent = outcome.error;
      return;
    }
    close();
  };
  open(app, {
    title: 'save this arrangement as a layout',
    body: [
      h('label', { class: 'field', for: 'dlg-name' }, t('field-label', 'name'), name),
      h('label', { class: 'field', for: 'dlg-id' }, t('field-label', 'id (its file name)'), id),
      h('label', { class: 'check', for: 'dlg-replace' }, replace, t('', 'replace one of mine with that id')),
      h(
        'p',
        { class: 'dlg-hint' },
        'It is written to your layouts folder, with the splits as you dragged them, and becomes this tab’s layout. ' +
          '`pondlet layout apply <id>` makes it the TUI’s too.',
      ),
      error,
    ],
    buttons: [
      keyButton('esc', 'cancel', (event) => {
        event.preventDefault();
        close();
        app.flash('info', 'cancelled');
      }, { cls: 'kb-quiet' }),
      keyButton('⏎', 'save', save, { cls: 'kb-primary' }),
    ],
    focus: '#dlg-name',
    onKey: (event) => {
      if (event.key === 'Enter' && event.target.tagName === 'INPUT' && event.target.type === 'text') {
        save();
        return true;
      }
      return false;
    },
  });
}

/**
 * *(step 12)* `M`: the mod actions that apply to the selection, numbered as
 * in the TUI; a digit, Enter or a click runs one, Esc / q cancel.
 */
export function modActions(app, title, items) {
  const list = h('div', { class: 'choices', role: 'listbox', aria: { label: 'mod actions' } });
  const run = (item) => {
    close();
    app.runModAction(item);
  };
  items.forEach((item, index) => {
    list.append(
      h(
        'button',
        { type: 'button', class: 'choice choice-action', role: 'option', on: { click: () => run(item) } },
        h(
          'span',
          { class: 'choice-head' },
          index < 9 ? t('k', String(index + 1)) : null,
          t('choice-name', item.title),
          t('choice-id', `${item.mod} · ${item.context}`),
        ),
      ),
    );
  });
  open(app, {
    title,
    label: 'a digit or Enter runs one',
    body: list,
    buttons: [keyButton('esc', 'cancel', (event) => current && current.cancel(event), { cls: 'kb-quiet' })],
    focus: '.choice',
    onKey: (event) => {
      const buttons = [...list.querySelectorAll('.choice')];
      if (/^[1-9]$/.test(event.key)) {
        const item = items[Number(event.key) - 1];
        if (item) run(item);
        return true;
      }
      if (event.key === 'q' || event.key === 'Q') {
        current.cancel(event);
        return true;
      }
      if (['ArrowDown', 'ArrowUp', 'j', 'k'].includes(event.key)) {
        const at = buttons.indexOf(document.activeElement);
        const down = event.key === 'ArrowDown' || event.key === 'j';
        const next = buttons[Math.max(0, Math.min(buttons.length - 1, at + (down ? 1 : -1)))];
        if (next) next.focus();
        return true;
      }
      return false;
    },
  });
}

/** What scrolled off an agent's screen: `peek`'s lines, as text. */
export function history(app, agent, lines) {
  const pre = h('pre', { class: 'history', tabindex: '0' }, lines.join('\n') || '(nothing yet)');
  open(app, {
    title: `${agent} - its last ${lines.length} lines`,
    label: 'as `pondlet peek` reads them',
    wide: true,
    body: pre,
    buttons: [keyButton('esc', 'close', () => close(), { cls: 'kb-quiet' })],
    focus: '.history',
  });
  pre.scrollTop = pre.scrollHeight;
}
