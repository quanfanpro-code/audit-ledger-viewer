import assert from 'node:assert/strict'
import { setTimeout as delay } from 'node:timers/promises'
export async function run({ p, ready, grid, cell, cdp, frames, n, app }) {
  const nav = (name) => p.locator('nav').getByText(name, { exact: true })
  const button = (name) => p.getByRole('button', { name, exact: true }).first()
  const track = async (fn) => {
    const t = performance.now()
    await fn()
    return +(performance.now() - t).toFixed(2)
  }
  const present = () =>
    p.evaluate(
      () =>
        new Promise((ok) =>
          requestAnimationFrame(() => requestAnimationFrame(() => ok(true))),
        ),
    )
  console.log('实账首屏', n, await p.evaluate(() => performance.now()))
  await p.screenshot({
    path: 'node_modules/.msvc/查账-' + app.pid + '.png',
    scale: 'css',
  })
  await grid.focus()
  await p.keyboard.press('End')
  await cell(n - 1, 1).waitFor()
  await p.waitForFunction(
    (n) =>
      document.querySelector('[data-row="' + (n - 1) + '"] [data-col="1"]')
        ?.textContent !== '…',
    n,
  )
  assert.equal(
    await cell(n - 1, 1).innerText(),
    '记-' + String(Math.min(n, 500000) / 2 - 1).padStart(7, '0'),
  )
  await p.keyboard.press('Home')
  await ready(n)
  await cell(0, 2).click()
  await p.keyboard.press('Control+c')
  await p.waitForFunction(
    () => window.copied?.first === '001' && window.copied.html,
  )
  console.log('前导零 TSV', await p.evaluate(() => window.copied.first))
  await cell(0, 6).click()
  await cell(4, 6).click({ modifiers: ['Shift'] })
  await cell(0, 1).dblclick()
  await ready(2)
  await button('返回').click()
  await ready(n)
  assert.equal(await p.locator('[aria-selected=true]').count(), 5)
  console.log('跨行选区联查恢复通过')
  const times = []
  for (let i = 0; i < 6; i++) {
    const voucher = await track(async () => {
      await cell(0, 1).dblclick()
      await ready(2)
      await present()
    })
    assert.equal(await cell(1, 2).innerText(), '6001')
    await button('返回').click()
    await ready(n)
    const detail = await track(async () => {
      await nav('科目余额表').click()
      await p.waitForFunction(
        () => document.querySelector('[data-col="0"]')?.textContent === '001',
      )
      await cell(0, 0).dblclick()
      await ready(n / 2)
      await present()
    })
    await nav('序时账').click()
    await ready(n)
    const filter = await track(async () => {
      await p.locator('.filters select').first().selectOption('借')
      await ready(n / 2)
      await p.locator('.header button').nth(7).click()
      await p.waitForFunction(
        () =>
          document.querySelector('[data-row="0"] [data-col="6"]')
            ?.textContent === '1.00' &&
          document.querySelector('.header')?.textContent.includes('↑'),
      )
      await present()
    })
    await button('重置').click()
    await ready(n)
    times.push({ voucher, detail, filter })
    console.log('操作毫秒', i, times.at(-1))
  }
  await cell(0, 20).click()
  await nav('分录清单').click()
  await ready(1)
  await cell(0, 20).click()
  await p.locator('.grid[aria-rowcount="0"]').waitFor()
  await nav('序时账').click()
  await ready(n)
  const input = p.getByPlaceholder('摘要包含')
  await input.focus()
  await cdp.send('Input.imeSetComposition', {
    text: 'xiao',
    selectionStart: 4,
    selectionEnd: 4,
  })
  await delay(600)
  assert.equal(await grid.getAttribute('aria-rowcount'), String(n))
  await cdp.send('Input.insertText', { text: '不存在' })
  await p.locator('.grid[aria-rowcount="0"]').waitFor()
  await button('重置').click()
  await ready(n)
  console.log('末行、复制、勾选清单、输入法和凭证返回通过')
  if (n === 50000) {
    await nav('导入结构映射').click()
    await p.getByText('模板 1', { exact: false }).first().click()
    await p.getByText(/重导所选 1/).click()
    await p.getByText('更新重叠月份并补新').waitFor()
    await p.screenshot({
      path: 'node_modules/.msvc/重导-' + app.pid + '.png',
      scale: 'css',
    })
    await button('取消').click()
    await ready(n)
    console.log('包内原表、模板、重叠试算与取消通过')
  }
  if (process.argv[5] !== '快速') await frames(10)
  const reload = []
  for (let i = 0; i < 5; i++) {
    reload.push(
      await track(async () => {
        await p.reload()
        await ready(n)
        await present()
      }),
    )
  }
  console.log('窗口重载毫秒', JSON.stringify(reload))
  await button('关闭').click()
  await p.getByText('打开账套，开始查账').waitFor()
}
