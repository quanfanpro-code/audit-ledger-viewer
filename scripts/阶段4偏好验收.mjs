import { output, connect } from './桌面环境.js'
import { chromium } from 'playwright-core'
import { spawn, execFileSync } from 'node:child_process'
import { createServer } from 'node:net'
import { setTimeout as wait } from 'node:timers/promises'
import { resolve } from 'node:path'
import { writeFileSync, copyFileSync, constants } from 'node:fs'
import assert from 'node:assert/strict'
const server = createServer()
await new Promise((ok) => server.listen(0, '127.0.0.1', ok))
const port = server.address().port
await new Promise((ok) => server.close(ok))
const book = resolve(output, '阶段4偏好-' + Date.now() + '.auditbook')
copyFileSync(resolve(process.argv[2]), book, constants.COPYFILE_EXCL)
const exe = resolve(
  process.argv[3] || 'src-tauri/target/debug/audit-ledger-viewer.exe',
)

const profile = book + '.WebView'
let width
for (const pass of [1, 2]) {
  const app = spawn(exe, [book], {
    windowsHide: true,
    env: {
      ...process.env,
      WEBVIEW2_USER_DATA_FOLDER: profile,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=' + port,
    },
  })
  let browser, p
  const errors = []
  try {
    const url = 'http://127.0.0.1:' + port
    for (let i = 0; i < 120; i++) {
      try {
        if ((await fetch(url + '/json/version')).ok) break
      } catch {}
      await wait(100)
    }
    browser = await connect(chromium, url)
    const ctx = browser.contexts()[0]
    p = ctx.pages()[0] ?? (await ctx.waitForEvent('page'))
    p.setDefaultTimeout(12000)
    p.on('pageerror', (e) => errors.push(String(e)))
    p.on('request', (r) => {
      if (
        /^https?:/.test(r.url()) &&
        !r.url().includes('tauri.localhost') &&
        !r.url().includes('ipc.localhost')
      )
        errors.push(r.url())
    })
    const btn = (s) => p.getByRole('button', { name: s, exact: true }).first()
    const nav = (s) =>
      p.locator('nav').getByRole('button', { name: s, exact: true }).click()

    await nav('序时账')
    const cell = p.locator('[data-row="0"] [data-field="dr"]')
    await cell.waitFor()
    const column = p.locator('[role="columnheader"][data-field=day]').first()
    const size = async () => Math.round((await column.boundingBox()).width)
    if (pass === 1) {
      const initial = await size()
      const edge = await column.locator('i').boundingBox()
      await p.mouse.move(edge.x + 2, edge.y + 10)
      await p.mouse.down()
      await p.mouse.move(edge.x + 42, edge.y + 10, { steps: 4 })
      await p.mouse.up()
      width = await size()
      assert.ok(width > initial, [width, initial])
    } else {
      assert.equal(await p.locator('html').getAttribute('data-theme'), '深色')
      assert.equal(
        await p
          .locator('html')
          .evaluate((e) => getComputedStyle(e).colorScheme),
        'dark',
      )
      await btn('浅色模式').click()
      assert.equal(await p.locator('html').getAttribute('data-theme'), '青绿')
      assert.equal(
        await p
          .locator('html')
          .evaluate((e) => getComputedStyle(e).colorScheme),
        'light',
      )
      assert.equal(await size(), width)
      assert.equal(await cell.innerText(), '100.000')
    }
    await nav('显示偏好')
    const settings = {
      字体: '宋体',
      字号: '16',
      主题: '青绿',
      金额单位: '万元',
      小数位: '3',
      零值: '横线',
      负数: '括号',
      操作提示: '关闭',
    }
    for (const [key, value] of Object.entries(settings)) {
      const input = p.getByLabel(key, { exact: true })
      if (pass === 1) await input.selectOption(value)
      else assert.equal(await input.inputValue(), value)
    }
    await btn('完成').click()
    assert.equal(await cell.innerText(), '100.000')
    assert.equal((await cell.getAttribute('title')).split(' ')[0], '1000000.00')
    assert.equal(
      await p.locator('[data-row="0"] [data-field="cr"]').innerText(),
      '—',
    )
    assert.equal(
      await p.locator('[data-row="2"] [data-field="dr"]').innerText(),
      '(5.000)',
    )
    assert.equal(await p.locator('.real').getAttribute('data-theme'), '青绿')
    assert.equal(
      await p
        .locator('footer')
        .getByText(/双击凭证字号/)
        .count(),
      0,
    )
    assert.match(
      await p
        .locator('[data-row="0"] [data-field=memo]')
        .evaluate((e) => getComputedStyle(e).fontFamily),
      /宋体|SimSun/,
    )
    assert.equal(
      await cell.evaluate((e) => getComputedStyle(e).fontSize),
      '16px',
    )
    if (pass === 1) {
      await btn('深色模式').click()
      await nav('显示偏好')
      const theme = p.getByLabel('主题', { exact: true })
      assert.equal(await theme.inputValue(), '深色')
      await theme.selectOption('青绿')
      await theme.selectOption('深色')
      await btn('完成').click()
      await btn('浅色模式').waitFor()
    }
    assert.deepEqual(errors, [])
    console.log(
      '轮',
      pass,
      'PID',
      app.pid,
      '列宽',
      width,
      '显示',
      await cell.innerText(),
      '八项设置通过',
    )
  } finally {
    await browser?.close().catch(() => {})
    if (app.exitCode === null) {
      const done = new Promise((ok) => app.once('exit', ok))
      try {
        execFileSync(
          'C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe',
          [
            '-NoProfile',
            '-NonInteractive',
            '-Command',
            '$OutputEncoding = [Console]::OutputEncoding = [Text.Encoding]::UTF8; (Get-Process -Id ' +
              app.pid +
              ').CloseMainWindow()',
          ],
          { windowsHide: true },
        )
        for (let i = 0; i < 100 && app.exitCode === null; i++) await wait(50)
        assert.equal(app.exitCode, 0)
        console.log('正常关闭', app.pid)
      } finally {
        if (app.exitCode === null) app.kill()
        await done
      }
    }
    await wait(700)
  }
}
