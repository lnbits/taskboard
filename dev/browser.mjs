import assert from 'node:assert/strict'
import { createRequire } from 'node:module'

const { chromium } = createRequire(
  process.env.LNBITS_CORE_PATH + '/package.json',
)('playwright')
const config = createRequire(import.meta.url)('../config.json')
const { BASE_URL: base, ADMIN_TOKEN: token, ENTRY_ID: id } = process.env
assert.equal(new URL(base).hostname, '127.0.0.1')
const browser = await chromium.launch()
const errors = []

async function visit(path, width, owner, exercise) {
  const context = await browser.newContext({
    viewport: { width, height: width === 390 ? 844 : 960 },
  })
  try {
    if (owner)
      await context.addCookies([
        { name: 'cookie_access_token', value: token, url: base },
        { name: 'is_lnbits_user_authorized', value: 'true', url: base },
      ])
    await context.route('**/*', (route) =>
      new URL(route.request().url()).origin === base
        ? route.continue()
        : route.abort(),
    )
    const page = await context.newPage()
    page.setDefaultTimeout(20000)
    await page.addInitScript(() => {
      if (window === window.top)
        localStorage.setItem('lnbits.disclaimerShown', 'true')
    })
    page.on('pageerror', (err) => errors.push(err.message))
    page.on('console', (msg) => {
      if (/content security policy|violates.*directive/i.test(msg.text()))
        errors.push(msg.text())
    })
    await page.goto(base + path + '?dark=' + (width === 390))
    const frame = page.frameLocator('iframe.wasm-extension-frame')
    await exercise(frame, width, page)
    await frame
      .locator('body')
      .evaluate(() => document.fonts.ready.then(() => true))
    assert.ok(
      await frame
        .locator('html')
        .evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      'Horizontal overflow at ' + width,
    )
    assert.equal(await frame.getByRole('alert').count(), 0)
    if (process.env.SCREENSHOTS)
      await page.screenshot({
        path: 'dist/' + (owner ? 'owner' : 'public') + '-' + width + '.png',
      })
  } finally {
    await context.close()
  }
}

async function management(frame, width) {
  await frame.getByText('Fixture', { exact: true }).first().waitFor()
  await frame
    .getByRole('button', { name: 'Pause', exact: true })
    .first()
    .click()
  await frame
    .getByRole('button', { name: 'Resume', exact: true })
    .first()
    .click()
  await frame
    .getByRole('button', { name: 'Pause', exact: true })
    .first()
    .waitFor()
  await frame.getByRole('button', { name: 'New task' }).click()
  const modal = frame.getByRole('dialog')
  await modal.locator('input[name=task]').fill('Owner task ' + width)
  await modal.getByRole('button', { name: 'Save task' }).click()
  await frame
    .getByText('Owner task ' + width, { exact: true })
    .first()
    .waitFor()
  await frame.getByText('Payment', { exact: true }).first().waitFor()
}

async function customer(frame, width) {
  await frame.getByRole('button', { name: 'Add task' }).click()
  const modal = frame.getByRole('dialog')
  const name = 'Guest task ' + width
  await modal.locator('input[name=task]').fill(name)
  await modal.getByRole('button', { name: 'Save task' }).click()
  const task = frame.locator('article').filter({ hasText: name })
  await task.getByRole('button', { name: 'Edit task' }).click()
  await modal.locator('select[name=stage]').selectOption('doing')
  await modal.locator('[name=assignee]').fill('Reviewer')
  await modal.getByRole('button', { name: 'Save task' }).click()
  await task.getByText('Reviewer', { exact: true }).waitFor()
  const doing = frame.locator('section').filter({ hasText: 'Doing' })
  assert.equal(await doing.getByText(name, { exact: true }).count(), 1)
  await task.getByRole('button', { name: 'Delete' }).click()
  await modal.getByRole('button', { name: 'Confirm' }).click()
  await task.waitFor({ state: 'detached' })
  await frame.getByText('Fixture', { exact: true }).first().waitFor()
}

try {
  for (const width of [1440, 390]) {
    const prefix = '/ext/' + config.id
    await visit(prefix, width, true, management)
    if (config.ui_routes.some((route) => route.path.includes('/p/')))
      await visit(prefix + '/p/' + id, width, false, customer)
  }
  assert.deepEqual(errors, [])
  console.log('Verified desktop and mobile LNbits frames', config.id)
} finally {
  await browser.close()
}
