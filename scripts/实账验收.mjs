import { output } from './桌面环境.js'
import assert from 'node:assert/strict'
import { setTimeout as delay } from 'node:timers/promises'
export async function run({ p, ready, grid, cell, cdp, frames, n, app }) {
  const field = (i, k) =>
    grid.locator('[data-row="' + i + '"] [data-field="' + k + '"]')
  const reset = async () => {
    await p.getByRole('button', { name: /^更多筛选/ }).click()
    await button('重置').click()
    await p.keyboard.press('Escape')
    await ready(n)
  }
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
    path: output + '/查账-' + app.pid + '.png',
    scale: 'css',
  })
  await grid.focus()
  await p.keyboard.press('End')
  await field(n - 1, 'no').waitFor()
  await p.waitForFunction(
    (n) =>
      document.querySelector('[data-row="' + (n - 1) + '"] [data-field="no"]')
        ?.textContent !== '…',
    n,
  )
  assert.equal(
    await field(n - 1, 'no').innerText(),
    '记-' + String(Math.min(n, 500000) / 2 - 1).padStart(7, '0'),
  )
  await p.keyboard.press('Home')
  await ready(n)
  await button('列设置').click()
  await p.getByLabel('拆分会计科目').check()
  await p.keyboard.press('Escape')
  await ready(n)
  await field(0, 'code').click()
  await p.keyboard.press('Control+c')
  await p.waitForFunction(
    () => window.copied?.first === '001' && window.copied.html,
  )
  console.log('前导零 TSV', await p.evaluate(() => window.copied.first))
  await field(0, 'dr').click()
  await field(4, 'dr').click({ modifiers: ['Shift'] })
  const first = await track(async () => {
    await field(0, 'no').filter({ hasText: /记-/ }).dblclick()
    await ready(2)
    await present()
  })
  console.log('首张凭证双击到绘制毫秒', n, first)
  assert.ok(first < 1000, '首张凭证超出一秒')
  assert.equal(
    await p.locator('.voucher-account .digits').first().innerText(),
    '001',
  )
  await button('‹ 返回').click()
  await ready(n)
  assert.equal(await grid.locator('[aria-selected=true]').count(), 5)
  console.log('跨行选区联查恢复通过')
  const times = []
  for (let i = 0; i < 6; i++) {
    const voucher = await track(async () => {
      await field(0, 'no').dblclick()
      await ready(2)
      await present()
    })
    assert.equal(
      await p.locator('.voucher-account .digits').nth(1).innerText(),
      '6001',
    )
    await button('‹ 返回').click()
    await ready(n)
    const detail = await track(async () => {
      await nav('科目余额表').click()
      if (await button('‹ 返回').isEnabled()) await button('‹ 返回').click()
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
      await p.locator('main.front').getByLabel('借贷方向').selectOption('借')
      await ready(n / 2)
      await grid.locator('[role=columnheader][data-field=dr] button').click()
      await p.waitForFunction(
        () =>
          document.querySelector('[data-row="0"] [data-field="dr"]')
            ?.textContent === '1.00' &&
          document.querySelector('.header')?.textContent.includes('↑'),
      )
      await present()
    })
    await reset()
    await ready(n)
    times.push({ voucher, detail, filter })
    console.log('操作毫秒', i, times.at(-1))
  }
  await field(0, 'entryMark').locator('input').click()
  await field(0, 'entryMark').locator('input:checked').waitFor()
  await nav('已勾选清单').click()
  await p.locator('.stage:visible tbody tr').first().waitFor()
  assert.equal(await p.locator('.stage:visible tbody tr').count(), 1)
  await button('取消勾选').click()
  await p.locator('.stage:visible tbody tr').waitFor({ state: 'hidden' })
  await nav('序时账').click()
  await ready(n)
  const input = p.locator('main.front').getByLabel('摘要关键词')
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
  await reset()
  await ready(n)
  console.log('末行、复制、勾选清单、输入法和凭证返回通过')
  if (n === 50000) {
    await button('账套菜单').click()
    await button('导入结构映射').click()
    await p.getByText('模板 1', { exact: false }).first().click()
    await p.getByText(/重导所选 1/).click()
    await p.getByText('更新重叠月份并补新').waitFor()
    await p.screenshot({
      path: output + '/重导-' + app.pid + '.png',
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
        await nav('序时账').click()
        await ready(n)
        await present()
      }),
    )
  }
  console.log('窗口重载毫秒', JSON.stringify(reload))
  await button('账套菜单').click()
  await button('关闭账套').click()
  await p.getByText('打开账套，开始查账').waitFor()
}
