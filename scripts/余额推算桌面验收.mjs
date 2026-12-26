// 传入“三年调整期与两种结转”通过 LEDGER_ROLLING_SAMPLE 另存的样本。
import { chromium } from 'playwright-core'
import { spawn, execFileSync } from 'node:child_process'
import { createServer } from 'node:net'
import { setTimeout as wait } from 'node:timers/promises'
import { resolve } from 'node:path'
import { copyFileSync, constants } from 'node:fs'
import assert from 'node:assert/strict'

const book = resolve(
  'src-tauri/target',
  '余额推算-' + Date.now() + '.auditbook',
)
copyFileSync(resolve(process.argv[2]), book, constants.COPYFILE_EXCL)
const exe = resolve('src-tauri/target/debug/audit-ledger-viewer.exe')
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
    browser = await chromium.connectOverCDP(url)
    const ctx = browser.contexts()[0]
    p = ctx.pages()[0] ?? (await ctx.waitForEvent('page'))
    p.setDefaultTimeout(8500)
    p.on('pageerror', (e) => errors.push(String(e)))
    const btn = (name) => p.getByRole('button', { name, exact: true }).first()
    const nav = (name) =>
      p.locator('nav').getByText(name, { exact: true }).click()
    const toggle = p.locator('.filters .estimate-switch input')
    const notice = p.locator('.estimate-notice')
    const cell = (code, col, value) =>
      p
        .locator('.row')
        .filter({ has: p.locator('[data-col="0"][title="' + code + '"]') })
        .locator('[data-col="' + col + '"][title="' + value + '"]')
        .waitFor()
    const range = async (from, to) => {
      await p.getByLabel('起始月份', { exact: true }).fill(from)
      await p.getByLabel('截止月份', { exact: true }).fill(to)
    }
    await nav('科目余额表')
    await toggle.waitFor()
    assert.equal(await toggle.isChecked(), restart)
    assert.match(
      await p.locator('.estimate-switch').getAttribute('title'),
      /默认关闭.*真实余额表/,
    )
    if (!restart) {
      assert.equal(await p.locator('html').getAttribute('data-theme'), '经典蓝')
      await p.getByText(/尚无科目余额表/).waitFor()
      await cell('112201', 5, '')
      await toggle.click()
      await notice.waitFor()
      await cell('1122', 9, '100.00')
      await range('2024-01', '2024-12')
      await cell('1122', 5, '80.00')
      await cell('1122', 9, '110.00')
      await cell('6001', 5, '0.00')
      await cell('4104', 5, '80.00')
      await p
        .locator('[data-col="13"][title*="假设期初为0由序时账推算"]')
        .first()
        .waitFor()
      await p.screenshot({ path: book + '-浅色.png' })
      await btn('深色模式').click()
      assert.equal(await p.locator('html').getAttribute('data-theme'), '深色')
      await nav('辅助余额表')
      await cell('112201', 5, '80.00')
      assert.ok(await toggle.isChecked())
      await p.screenshot({ path: book + '-深色.png' })
      await toggle.click()
      await cell('112201', 5, '')
      await nav('单位与辅助维度')
      const setting = p.locator('input[name="estimate"]')
      await setting.check()
      await btn('保存').click()
      await cell('112201', 5, '80.00')
      assert.ok(await toggle.isChecked())
      await nav('财务报表')
      const check = async (year, open, close) => {
        await notice.waitFor()
        await p.locator('th').filter({ hasText: year }).waitFor()
        for (const [name, a, b] of [
          ['未分配利润', open, close],
          ['平衡差额', '0.00', '0.00'],
        ]) {
          const tr = p
            .locator('tr')
            .filter({ has: p.locator('td[title="' + name + '"]') })
          if (!(await tr.count()) && (await btn('下一页').isEnabled()))
            await btn('下一页').click()
          await tr.waitFor()
          const values = await tr
            .locator('td')
            .evaluateAll((cells) => cells.map((c) => c.title))
          assert.deepEqual(values.slice(1, 3), [a, b])
          console.log(year, values)
          if (await btn('上一页').isEnabled()) await btn('上一页').click()
        }
      }
      await check('202501', '110.00', '110.00')
      await btn('多年比较').click()
      const compare = p
        .locator('tr')
        .filter({ has: p.locator('td[title="应收账款"]') })
      await compare.locator('td[title="80.00"]').waitFor()
      assert.deepEqual(
        (
          await compare
            .locator('td')
            .evaluateAll((cells) => cells.map((c) => c.title))
        ).slice(3, 5),
        ['80.00', '100.00'],
      )
      await range('2024-01', '2024-12')
      await check('202412', '80.00', '110.00')
      await p.getByText('含推算余额 · 未重分类', { exact: true }).waitFor()
      await p
        .locator('summary')
        .filter({ hasText: '请结合建账时点核实期初' })
        .waitFor()
      if (!(await p.locator('td[title="平衡差额"]').count()))
        await btn('下一页').click()
      await p.locator('td[title="平衡差额"]').scrollIntoViewIfNeeded()
      await p.screenshot({ path: book + '-报表.png' })
      for (const page of ['月间分析', '往来重分类', '财务分析']) {
        await nav(page)
        await notice.waitFor()
        if (page === '月间分析') {
          const feb = p
            .locator('tr')
            .filter({ has: p.locator('td[title="1122"]') })
            .filter({ has: p.locator('td[title="202402"]') })
          await feb.waitFor()
          const values = await feb
            .locator('td')
            .evaluateAll((cells) => cells.map((c) => c.title))
          assert.deepEqual(
            [5, 6, 7, 10].map((i) => Number(values[i])),
            [80, 0, 0, 80],
          )
          assert.match(values[11], /假设期初为0由序时账推算.*跨年.*调整期/)
        }
      }
      await p.getByText('覆盖与取数说明', { exact: true }).click()
      await p
        .locator('.rulebox')
        .getByText(/请结合建账时点核实期初/)
        .first()
        .waitFor()
      await nav('账套勾稽体检')
      await p
        .getByText(/未与原余额表核对/)
        .first()
        .waitFor()
    } else {
      await cell('1122', 9, '100.00')
      await nav('单位与辅助维度')
      const setting = p.locator('input[name="estimate"]')
      assert.ok(await setting.isChecked())
      await setting.uncheck()
      await btn('保存').click()
      await cell('112201', 9, '')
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
