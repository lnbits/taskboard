'use strict'
const { h, ref, createApp } = Vue
const { call, request, followTheme } = window.portBridge
const origin = new URL(location.href).origin
const page = ref({}),
  busy = ref(false),
  error = ref(''),
  view = ref('loading')
const editor = ref(null),
  filter = ref(''),
  confirm = ref(null)
const stages = { todo: 'To do', doing: 'Doing', done: 'Done' }
const boards = ref({ search: '', sort: 'updated', desc: true, offset: 0 })
const tasks = ref({ search: '', sort: 'updated', desc: true, offset: 0 })
const boardCache = ref({})
let key, dragged
const url = (id) => origin + '/ext/taskboard/p/' + id
const card = (...children) =>
  h('section', { class: 'q-card q-pa-md q-mb-md' }, children)
const note = (text) => h('p', text)
const heading = (text) => h('h2', { class: 'text-h6 q-my-sm' }, text)
async function run(fn) {
  if (busy.value) return
  busy.value = true
  error.value = ''
  try {
    await fn()
  } catch (e) {
    error.value = e.message || 'Operation failed'
  } finally {
    busy.value = false
  }
}
const button = (label, fn, kind = 'primary') =>
  h(
    'button',
    {
      type: 'button',
      class: kind,
      disabled: busy.value,
      onClick: () => run(fn),
    },
    label,
  )
function field(obj, name, label, kind = 'text', options) {
  const props = {
    name,
    value: obj[name] ?? '',
    type: kind,
    autocomplete: 'off',
    onInput: (event) => {
      const el = event.target
      obj[name] =
        kind === 'checkbox'
          ? el.checked
          : kind === 'number'
            ? el.valueAsNumber
            : el.value
    },
  }
  if (kind === 'checkbox') props.checked = obj[name] === true
  if (kind === 'number') {
    props.min = 0
    props.max = 100000000
  }
  const input = options
    ? h(
        'select',
        props,
        Object.entries(options).map(([v, t]) => h('option', { value: v }, t)),
      )
    : h(kind === 'textarea' ? 'textarea' : 'input', props)
  return h('label', { class: kind === 'checkbox' ? 'check' : '' }, [
    input,
    h('span', label),
  ])
}
async function reload() {
  if (view.value === 'owner') {
    const a = await call(
      '/dashboard?' + new URLSearchParams({ list: 'boards', ...boards.value }),
    )
    const b = await call(
      '/dashboard?' +
        new URLSearchParams({
          list: 'tasks',
          board: filter.value,
          ...tasks.value,
        }),
    )
    page.value = { ...a, orders: b.orders, tasksTotal: b.tasksTotal }
    for (const entry of a.entries) boardCache.value[entry.id] = entry
  } else {
    const first = await call('/view/' + key)
    for (let offset = 100; offset < first.tasksTotal; offset += 100) {
      const next = await call('/view/' + key + '?offset=' + offset)
      first.tasks.push(...next.tasks)
    }
    page.value = first
  }
}
async function act(payload) {
  const path = view.value === 'owner' ? '/manage' : '/submit/' + key
  let response
  try {
    do {
      response = await call(path, 'POST', payload)
      if (response.cursor) payload.cursor = response.cursor
    } while (response.remaining > 0 || response.cursor)
  } catch (e) {
    if (['pay', 'reconcile'].includes(payload.action)) {
      confirm.value = null
      await reload()
    }
    throw e
  }
  editor.value = null
  confirm.value = null
  if (payload.action === 'remove') {
    delete boardCache.value[payload.id]
    if (filter.value === payload.id) filter.value = ''
  }
  if (payload.action === 'create') boardCache.value[response.id] = response
  await reload()
  if (response.status === 'uncertain')
    error.value =
      'Payment unresolved. Check wallet history before taking any action.'
  if (response.status === 'failed')
    error.value =
      'Reward payment failed. Review the wallet and assignee before a new attempt.'
}
const ask = (message, payload) => {
  confirm.value = { message, payload }
}
const begin = (type, data) => {
  editor.value = { type, data: { ...data } }
}
function editBoard() {
  const data = editor.value.data
  const wallets = Object.fromEntries(
    page.value.wallets.map((w) => [w.id, w.name]),
  )
  return [
    heading(data.id ? 'Edit board' : 'New board'),
    field(data, 'title', 'Board name'),
    field(data, 'description', 'Description', 'textarea'),
    field(data, 'wallet', 'Sending wallet', 'select', wallets),
    field(data, 'publicTasks', 'Anyone can create tasks', 'checkbox'),
    field(data, 'publicEdit', 'Anyone can update stages and notes', 'checkbox'),
    field(data, 'publicAssign', 'Anyone can assign tasks', 'checkbox'),
    field(data, 'publicDelete', 'Anyone can delete open tasks', 'checkbox'),
    button('Save board', () =>
      act({ ...data, action: data.id ? 'edit' : 'create' }),
    ),
  ]
}
function editTask() {
  const data = editor.value.data,
    owner = view.value === 'owner'
  const board = owner ? boardCache.value[data.parent] : page.value
  return [
    heading(data.id ? 'Edit task' : 'New task'),
    owner &&
      !data.id &&
      field(
        data,
        'parent',
        'Board',
        'select',
        Object.fromEntries(
          Object.values(boardCache.value)
            .filter((b) => b.active)
            .map((b) => [b.id, b.title]),
        ),
      ),
    owner || !data.id ? field(data, 'task', 'Task') : heading(data.task),
    (owner || board.publicAssign) &&
      field(
        data,
        'assignee',
        'Assignee (Lightning address or LNURL for rewards)',
      ),
    (owner || !data.id || board.publicEdit) &&
      field(data, 'notes', 'Notes', 'textarea'),
    (owner || (data.id && board.publicEdit)) &&
      field(data, 'stage', 'Stage', 'select', stages),
    owner && field(data, 'reward', 'Reward in sats', 'number'),
    button('Save task', () =>
      act({
        action: data.id ? 'move' : 'add',
        id: owner ? data.parent : undefined,
        taskId: data.id,
        task: data.task,
        notes: data.notes,
        assignee: data.assignee,
        stage: data.stage,
        reward: data.reward,
        version: data.version,
      }),
    ),
  ]
}
function dialog() {
  const pending = confirm.value
  if (!pending && !editor.value) return
  return h('div', { class: 'overlay', role: 'dialog', 'aria-modal': true }, [
    card(
      ...(pending
        ? [
            heading('Confirm action'),
            note(pending.message),
            button('Confirm', () => act(pending.payload)),
          ]
        : editor.value.type === 'board'
          ? editBoard()
          : editTask()),
      button(
        'Cancel',
        () => {
          editor.value = null
          confirm.value = null
          error.value = ''
        },
        'flat',
      ),
      error.value && h('p', { role: 'alert' }, error.value),
    ),
  ])
}
function boardActions(e) {
  if (e.deleting)
    return button(
      'Finish removal',
      () => act({ action: 'remove', id: e.id }),
      'danger',
    )
  return [
    button(
      'Open board',
      () => request({ action: 'navigation.open_new_tab', url: url(e.id) }),
      'flat',
    ),
    button('Edit board', () => begin('board', e), 'flat'),
    button(
      e.active ? 'Pause' : 'Resume',
      () => act({ action: 'toggle', id: e.id }),
      'flat',
    ),
    button(
      'Delete board',
      () =>
        ask('Permanently remove this board and all its tasks?', {
          action: 'remove',
          id: e.id,
        }),
      'danger',
    ),
    h('details', [
      h('summary', 'Share QR'),
      h('div', { class: 'qr' }, [
        h(QrcodeVue.default, { value: url(e.id), size: 180 }),
      ]),
      note(url(e.id)),
    ]),
  ]
}
function taskActions(t, owner) {
  const board = owner ? boardCache.value[t.parent] : page.value
  const payload = {
    id: owner ? t.parent : undefined,
    taskId: t.id,
    version: t.version,
  }
  if (!board) return note('Open the board page for task actions.')
  if (owner && !board.active) return note('Paused')
  const open = t.status === 'open'
  return [
    ((owner && (open || t.status === 'failed')) ||
      (open && (board.publicEdit || board.publicAssign))) &&
      button('Edit task', () => begin('task', t), 'flat'),
    ((owner && t.status !== 'uncertain') || (open && board.publicDelete)) &&
      button(
        'Delete',
        () => ask('Remove this task?', { ...payload, action: 'delete' }),
        'danger',
      ),
    owner &&
      t.stage === 'done' &&
      (open || t.status === 'failed') &&
      (t.reward > 0
        ? t.assignee
          ? button('Pay reward', () =>
              ask(
                'Send ' +
                  t.reward +
                  ' sats to ' +
                  t.assignee +
                  ' from ' +
                  (page.value.wallets.find((w) => w.id === board.wallet)
                    ?.name || board.wallet) +
                  ' for “' +
                  t.task +
                  '”? Verify this address independently. Assignment may be public.',
                {
                  ...payload,
                  action: 'pay',
                  destination: t.assignee,
                  wallet: board.wallet,
                  reward: t.reward,
                },
              ),
            )
          : note('Assign an LNURL or Lightning address first.')
        : button('Complete', () => act({ ...payload, action: 'complete' }))),
    owner &&
      t.status === 'uncertain' && [
        note('Payment unresolved. Do not retry.'),
        note(t.hash),
        button('Reconcile', () => act({ ...payload, action: 'reconcile' })),
      ],
    owner &&
      t.status === 'failed' &&
      note('Payment failed. Verify the destination before retrying.'),
  ]
}
const date = (ts) => (ts ? new Date(ts * 1000).toLocaleString() : '')
function table(isBoard) {
  const query = isBoard ? boards.value : tasks.value
  const rows = isBoard ? page.value.entries : page.value.orders
  const total = isBoard ? page.value.boardsTotal : page.value.tasksTotal
  const cols = isBoard
    ? ['title', 'description', 'updated']
    : ['task', 'assignee', 'stage', 'reward', 'status', 'notes', 'updated']
  const change = async (offset = 0) => {
    query.offset = offset
    await reload()
  }
  const exportRows = () =>
    request({
      action: 'ui.download_csv',
      filename: isBoard ? 'boards.csv' : 'tasks.csv',
      columns: [...cols, 'id'],
      rows: rows.map((row) => [
        ...cols.map((c) => (c === 'updated' ? date(row[c]) : (row[c] ?? ''))),
        row.id,
      ]),
    })
  return [
    heading(isBoard ? 'Boards' : 'Tasks'),
    card(
      h('div', { class: 'toolbar' }, [
        field(
          query,
          'search',
          isBoard ? 'Search boards' : 'Search tasks',
          'search',
        ),
        !isBoard &&
          h('label', [
            h(
              'select',
              {
                value: filter.value,
                onChange: (event) => {
                  filter.value = event.target.value
                  run(() => change())
                },
              },
              [
                h('option', { value: '' }, 'All boards'),
                ...Object.values(boardCache.value).map((b) =>
                  h('option', { value: b.id }, b.title),
                ),
              ],
            ),
            h('span', 'Board'),
          ]),
        button('Search', () => change(), 'flat'),
        isBoard
          ? button('New board', () =>
              begin('board', { wallet: page.value.wallets[0]?.id }),
            )
          : button('New task', () => {
              const parent =
                filter.value ||
                Object.values(boardCache.value).find((b) => b.active)?.id
              if (!parent) throw new Error('Create or resume a board first.')
              begin('task', { parent, reward: 0, stage: 'todo' })
            }),
        button('CSV', exportRows, 'flat'),
      ]),
      h('div', { class: 'scroll' }, [
        h('table', [
          h('thead', [
            h('tr', [
              ...cols.map((c) =>
                h('th', [
                  button(
                    c[0].toUpperCase() +
                      c.slice(1) +
                      (query.sort === c ? (query.desc ? ' ↓' : ' ↑') : ''),
                    () => {
                      query.desc = query.sort === c ? !query.desc : false
                      query.sort = c
                      return change()
                    },
                    'flat',
                  ),
                ]),
              ),
              h('th', 'Actions'),
            ]),
          ]),
          h(
            'tbody',
            rows.map((row) =>
              h('tr', { key: row.id }, [
                ...cols.map((c) =>
                  h(
                    'td',
                    { 'data-label': c },
                    c === 'updated' ? date(row[c]) : String(row[c] ?? ''),
                  ),
                ),
                h(
                  'td',
                  { class: 'actions' },
                  isBoard ? boardActions(row) : taskActions(row, true),
                ),
              ]),
            ),
          ),
        ]),
      ]),
      !rows.length && note('No results'),
      query.offset > 0 &&
        button('Previous', () => change(query.offset - 25), 'flat'),
      query.offset + 25 < total &&
        button('Next', () => change(query.offset + 25), 'flat'),
    ),
  ]
}
function publicBoard() {
  const board = page.value
  return [
    heading(board.title),
    note(board.description),
    board.publicTasks &&
      button('Add task', () => begin('task', { stage: 'todo' })),
    h(
      'div',
      { class: 'columns' },
      Object.entries(stages).map(([stage, label]) =>
        h(
          'section',
          {
            class: 'q-card q-pa-sm',
            onDragover: (e) => e.preventDefault(),
            onDrop: (e) => {
              e.preventDefault()
              const t = dragged
              dragged = null
              if (t && t.stage !== stage)
                run(() =>
                  act({
                    action: 'move',
                    stage,
                    taskId: t.id,
                    version: t.version,
                  }),
                )
            },
          },
          [
            heading(label),
            ...board.tasks
              .filter((t) => t.stage === stage)
              .map((t) =>
                h(
                  'article',
                  {
                    key: t.id,
                    'data-task': t.task,
                    draggable: t.status === 'open' && board.publicEdit,
                    onDragstart: () => {
                      dragged = t
                    },
                    onDragend: () => {
                      dragged = null
                    },
                  },
                  [
                    h('strong', t.task),
                    note(t.notes),
                    t.assignee && h('span', { class: 'badge' }, t.assignee),
                    t.reward > 0 &&
                      h('span', { class: 'badge reward' }, t.reward + ' sats'),
                    t.status !== 'open' && note(t.status),
                    ...taskActions(t, false),
                  ],
                ),
              ),
          ],
        ),
      ),
    ),
  ]
}
createApp({
  render: () =>
    h('main', [
      view.value !== 'public' && heading('Taskboard'),
      error.value &&
        !editor.value &&
        !confirm.value &&
        h('aside', { role: 'alert' }, error.value),
      view.value === 'loading'
        ? note('Connecting…')
        : [
            button('Refresh', reload, 'flat'),
            view.value === 'owner'
              ? [table(true), table(false)]
              : publicBoard(),
          ],
      dialog(),
    ]),
})
  .use(Quasar)
  .mount('#app')
run(async () => {
  const context = await followTheme()
  key = context.routeParams?.id
  if (context.public) {
    await reload()
    view.value = 'public'
    if (typeof setInterval === 'function')
      setInterval(() => {
        if (
          !editor.value &&
          !confirm.value &&
          !dragged &&
          !document.hidden &&
          !error.value
        )
          run(reload)
      }, 5000)
  } else {
    page.value = await call('/dashboard')
    for (const entry of page.value.entries) boardCache.value[entry.id] = entry
    view.value = 'owner'
  }
})
