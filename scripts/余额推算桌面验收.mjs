import { output, connect } from './桌面环境.js'
// 传入“三年调整期与两种结转”通过 LEDGER_ROLLING_SAMPLE 另存的样本。
import { chromium } from 'playwright-core'
import { spawn, execFileSync } from 'node:child_process'
import { createServer } from 'node:net'
import { setTimeout as wait } from 'node:timers/promises'
import { resolve } from 'node:path'
import { copyFileSync, constants } from 'node:fs'
import assert from 'node:assert/strict'

const book = resolve(output, '余额推算-' + Date.now() + '.auditbook')
copyFileSync(resolve(process.argv[2]), book, constants.COPYFILE_EXCL)
const exe = resolve(
  process.argv[3] || 'src-tauri/target/debug/audit-ledger-viewer.exe',
)
console.log(book)
for (const restart of [false, true]) {
  const server = createServer()
  await new Promise((ok) => server.listen(0, '127.0.0.1', ok))
  const port = server.address().port
  await new Promise((ok) => server.close(ok))
  const app = spawn(exe, [book], {
    windowsHide: true,
    env: {
      ...process.env,
      WEBVIEW2_USER_DATA_FOLDER: book + '.WebView',
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=' + port,
    },
  })
  let browser, p
  const errors = []
  try {
    const url = 'http://127.0.0.1:' + port
    for (let i = 0; i < 150; i++) {
      try {
        if ((await fetch(url + '/json/version')).ok) break
      } catch {}
      await wait(100)
    }
    browser = await connect(chromium, url)
    const ctx = browser.contexts()[0]
    p = ctx.pages()[0] ?? (await ctx.waitForEvent('page'))
    p.setDefaultTimeout(8500)
    p.on('pageerror', (e) => errors.push(String(e)))
    const btn = (name) => p.getByRole('button', { name, exact: true }).first()
    const nav = (name) =>
      p.locator('nav').getByRole('button', { name: name, exact: true }).click()
    const toggle = p.locator('dialog .estimate-switch input')
    const more = async () =>
      p
        .getByRole('button', { name: /更多筛选/ })
        .first()
        .click()
    const settings = async () => {
      await btn('账套操作').click()
      await btn('单位与辅助维度').click()
    }
    const notice = p.locator('.estimate-notice:visible').first()
    const cell = async (code, col, value) => {
      const el = p
        .locator('.grid:visible .row')
        .filter({ has: p.locator('[data-field=code][title="' + code + '"]') })
        .locator('[data-field=' + (col === 5 ? 'opening' : 'closing') + ']')
        .first()
      await el.waitFor()
      for (let i = 0; i < 40; i++) {
        const v = await el.getAttribute('title')
        if (
          value
            ? parseFloat(v) === +value
            : ['无发生', '未提供', ''].includes(v)
        )
          return
        await wait(80)
      }
      assert.fail(
        code +
          ' ' +
          col +
          ' 应为 ' +
          value +
          ' 实际 ' +
          (await el.getAttribute('title')),
      )
    }
    const range = async (from, to) => {
      await btn('选择期间').click()
      for (const [k, v] of [
        ['起始月份', from],
        ['截止月份', to],
      ])
        await p.getByLabel(k, { exact: true }).selectOption(v.replace('-', ''))
      await btn('确定').click()
    }
    await nav('科目余额表')
    await p.getByLabel('科目级次').selectOption('99')
    await more()
    assert.equal(await toggle.isChecked(), restart)
    assert.match(
      await p.locator('dialog .estimate-switch').getAttribute('title'),
      /默认关闭.*真实余额表/,
    )
    await p.keyboard.press('Escape')
    if (!restart) {
      assert.equal(await p.locator('html').getAttribute('data-theme'), '经典蓝')
      await p.getByText('尚无余额表', { exact: true }).waitFor()
      await cell('112201', 5, '')
      await more()
      await toggle.click()
      await p.keyboard.press('Escape')
      await p.locator('strong.estimate-switch').waitFor()
      await cell('1122', 9, '100.00')
      await range('2024-01', '2024-12')
      await cell('1122', 5, '80.00')
      await cell('1122', 9, '110.00')
      await cell('6001', 5, '0.00')
      await cell('4104', 5, '80.00')
      await p
        .locator('span[title*="假设期初为0由序时账推算"]')
        .first()
        .waitFor()
      await p.screenshot({ path: book + '-浅色.png' })
      await btn('深色模式').click()
      assert.equal(await p.locator('html').getAttribute('data-theme'), '深色')
      await nav('辅助账')
      await range('2024-01', '2024-12')
      await cell('112201', 5, '80.00')
      await more()
      assert.ok(await toggle.isChecked())
      await p.keyboard.press('Escape')
      await p.screenshot({ path: book + '-深色.png' })
      await more()
      await toggle.click()
      await p.keyboard.press('Escape')
      await cell('112201', 5, '')
      await settings()
      const setting = p.locator('input[name="estimate"]')
      await setting.check()
      await btn('保存').click()
      await cell('112201', 5, '80.00')
      await more()
      assert.ok(await toggle.isChecked())
      await p.keyboard.press('Escape')
      await nav('财务报表')
      await nav('资产负债表')
      await notice.waitFor()
      const report = (n, y) =>
        p.locator('[data-item="' + n + '"][data-year="' + y + '"]')
      for (const [year, a, b] of [
        [2025, 110, 110],
        [2024, 80, 110],
      ]) {
        for (const [n, x, y] of [
          ['未分配利润', a, b],
          ['平衡差额', 0, 0],
        ]) {
          const td = report(n, year)
          assert.equal(
            parseFloat((await td.getAttribute('title')).split(' ')[1]),
            x,
          )
          assert.equal(+(await td.getAttribute('data-value')), y)
        }
      }
      for (const [year, b] of [
        [2023, 80],
        [2024, 110],
        [2025, 100],
      ])
        assert.equal(
          +(await report('应收账款', year).getAttribute('data-value')),
          b,
        )
      await p.getByText('含推算余额 · 未重分类', { exact: true }).waitFor()
      await p
        .locator('.statements [title*="请结合建账时点核实期初"]')
        .first()
        .waitFor()
      await report('平衡差额', 2024).scrollIntoViewIfNeeded()
      await p.screenshot({ path: book + '-报表.png' })
      await nav('月度分析')
      await notice.waitFor()
      await p.getByLabel('年度', { exact: true }).selectOption('2024')
      await btn('添加对比项目').click()
      await p.locator('[data-code="1122"]').click()
      await p.locator('.monthly .band button').first().click()
      const feb = p.locator('tr[data-period="202402"] td[data-value]')
      await feb.nth(3).waitFor()
      assert.deepEqual(
        await feb.evaluateAll((ts) =>
          ts.slice(0, 4).map((c) => +c.dataset.value),
        ),
        [80, 0, 0, 80],
      )
      assert.match(
        await feb.first().getAttribute('title'),
        /假设期初为0由序时账推算.*跨年.*调整期/,
      )
      await nav('往来重分类')
      await notice.waitFor()
      await nav('财务分析')
      await nav('报表结构分析')
      await notice.waitFor()
      await p.getByText('覆盖与取数说明', { exact: true }).click()
      await p
        .locator('.rulebox')
        .getByText(/请结合建账时点核实期初/)
        .first()
        .waitFor()
      await nav('勾稽体检')
      await p.getByText('体检总览', { exact: true }).waitFor()
      const summary = await p.locator('.stage:visible').innerText()
      assert.match(summary, /纯序时账，账表核对未执行/)
      assert.doesNotMatch(summary, /账表发生核对[^\n]*已相符|账表已相符/)
      await p
        .getByText(/未与原余额表核对/)
        .first()
        .waitFor()
    } else {
      await cell('1122', 9, '100.00')
      await settings()
      const setting = p.locator('input[name="estimate"]')
      assert.ok(await setting.isChecked())
      await setting.uncheck()
      await btn('保存').click()
      await cell('112201', 9, '')
      await more()
      assert.equal(await toggle.isChecked(), false)
      console.log('重启保留及关闭恢复通过')
    }
    assert.deepEqual(errors, [])
  } catch (e) {
    if (p) {
      console.log((await p.locator('body').innerText()).slice(0, 1000))
      await p.screenshot({ path: book + '-异常.png' })
    }
    console.error(e)
    throw e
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
            '$OutputEncoding = [Console]::OutputEncoding = [Text.Encoding]::UTF8; Add-Type -AssemblyName UIAutomationClient; $root=[Windows.Automation.AutomationElement]::RootElement; $w=$root.FindFirst([Windows.Automation.TreeScope]::Children, [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ProcessIdProperty, ' +
              app.pid +
              ')); $w.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()',
          ],
          { windowsHide: true },
        )
        for (let i = 0; i < 100 && app.exitCode === null; i++) await wait(50)
        assert.equal(app.exitCode, 0)
        console.log('正常退出', app.pid)
      } finally {
        if (app.exitCode === null) app.kill()
        await done
      }
    }
    await wait(700)
  }
}
