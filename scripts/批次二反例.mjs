import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

export async function verify({
  book,
  DatabaseSync,
  p,
  call,
  nav,
  btn,
  page,
  label,
  ready,
  dir,
  py,
  dialog,
  pid,
}) {
  const failures = []
  const test = async (id, fn) => {
    await p.reload()
    await ready()
    try {
      await fn()
      console.log(id, '通过')
    } catch (e) {
      console.log(
        id,
        String(e).slice(0, 280),
        (await page.innerText({ timeout: 200 }).catch(() => '')).slice(0, 130),
      )
      failures.push(id)
    }
  }
  p.setDefaultTimeout(4000)
  const report = () =>
    call('reports', { from: 202601, to: 202612, readOnly: true })
  const patch = async (item) => {
    const { baseRev, version } = await report()
    return call('patchMapping', {
      year: 2026,
      version,
      baseRev,
      patch: { 6001: item },
    })
  }
  const drawer = async (year) => {
    await nav('财务报表')
    await nav('利润表')
    await page
      .locator('[data-item="营业收入"][data-year="' + year + '"]')
      .dblclick()
    await page.locator('dialog summary').first().click()
  }
  const revision = () =>
    p.evaluate(() => window.dispatchEvent(new Event('ledger-revision')))
  await test('Y06', async () => {
    await drawer(2024)
    await btn('核对结转').click()
    assert.equal(await label('起始月份').inputValue(), '2024-01')
    assert.equal(await label('截止月份').inputValue(), '2024-09')
    assert.equal(await label('科目或编码').inputValue(), '6001')
    await btn('返回查账').click()
    await page.locator('[data-year="2024"][data-item="营业收入"]').waitFor()
  })
  await test('R05', async () => {
    const rule = { item: '营业收入', side: -1, show: -1, add: -1, kind: '收入' }
    await patch(rule)
    try {
      const before = await report()
      assert.equal(
        before.income.find((r) => r[0] === '营业收入')[1],
        '-72078.00',
      )
      await drawer(2026)
      await btn('改归属').click()
      await label('归入项目').selectOption('营业外收入')
      await page.getByText('高级设置', { exact: true }).click()
      await page.getByLabel('取数方向').selectOption('1')
      await page.getByLabel('列示方向').selectOption('-1')
      await page.getByLabel('参与合计').selectOption('0')
      await btn('确认修改').click()
      await btn('撤销修改').waitFor()
      const changed = (await report()).settings.maps['6001']
      assert.equal(changed.item, '营业外收入')
      assert.deepEqual([changed.side, changed.show, changed.add], [1, -1, 0])
      await btn('撤销修改').click()
      await btn('撤销修改').waitFor({ state: 'hidden' })
      const after = await report()
      assert.deepEqual(after.settings.maps['6001'], rule)
      assert.deepEqual(after.income, before.income)
    } finally {
      await patch(null)
    }
  })
  await test('R06', async () => {
    await nav('映射与规则中心')
    await page.getByRole('button', { name: '财务报表', exact: true }).click()
    await page.locator('summary').filter({ hasText: '自定义报表公式' }).click()
    await p.getByPlaceholder('新增公式项目').fill('复核项目')
    await page.locator('details select').first().selectOption('营业收入')
    await btn('预览公式').click()
    await btn('确认修改').waitFor()
    await patch('营业外收入')
    try {
      await revision()
      await delay(450)
      await btn('确认修改').click()
      await page
        .getByText(/重新预览/)
        .first()
        .waitFor()
      assert.equal((await report()).settings.maps['6001'].item, '营业外收入')
    } finally {
      await patch(null)
    }
  })
  const analysis = async (title) => {
    await nav('财务分析')
    await nav(title)
    await page.locator('.chart svg').first().waitFor()
  }
  await test('R07', async () => {
    await analysis('趋势及异常波动分析')
    const align = [{ code: '1002', year: 2023, name: '复核' }]
    await call('analysisPrefs', { save: true, align })
    await revision()
    await delay(450)
    await p.evaluate(() => {
      const invoke = window.ledgerInvoke
      window.__TAURI_INTERNALS__.invoke = (cmd, args) => {
        if (args.op === 'analysisPrefs' && args.a.save)
          window.savedPrefs = Object.keys(args.a).sort()
        return invoke(cmd, args)
      }
    })
    await label('异常提示').uncheck()
    await page
      .getByText(/已保存到账套/)
      .first()
      .waitFor()
    const x = await call('analysisPrefs')
    assert.deepEqual(await p.evaluate(() => window.savedPrefs), [
      'alerts',
      'baseRev',
      'save',
    ])
    assert.deepEqual(x.align, align)
    assert.equal(x.alerts, false)
  })
  await test('Y08', async () => {
    await analysis('趋势及异常波动分析')
    await label('分析类别').selectOption('收入成本分析')
    assert.equal(
      await p.locator('[role=tab][aria-selected=true]').innerText(),
      '收入成本分析',
    )
  })
  await test('Y01', async () => {
    await analysis('收入成本分析')
    await label('比较方式').selectOption('分月分季度')
    await label('截止月份').fill('2026-01')
    await page.locator('[data-month="202601"]').waitFor()
    assert.match(
      await page.locator('.chart title').first().textContent(),
      /202601.*6,001.00/,
    )
    assert.match(await page.innerText(), /93.32%/)
    assert.doesNotMatch(await page.innerText(), /72,078.00/)
    await label('截止月份').fill('2026-02')
    await page.locator('[data-month="202602"]').waitFor()
    await page.locator('.chart [data-series="0"] rect').nth(1).click()
    assert.match(await page.locator('.trace').innerText(), /202602/)
  })
  await test('Y01自定义期间', async () => {
    await analysis('收入成本分析')
    await label('比较方式').selectOption('自定义期间')
    await label('期间1始').fill('2025-02')
    await label('期间1终').fill('2025-03')
    await label('期间2始').fill('2026-02')
    await label('期间2终').fill('2026-03')
    const row = page.locator('tr[data-month="202603"]')
    await row.waitFor()
    assert.match(await row.innerText(), /202602–202603[\s\S]*12,005.00/)
    assert.match(
      (await page.locator('.chart title').allTextContents()).join(' '),
      /202602–202603.*12,005.00/,
    )
    assert.doesNotMatch(await page.innerText(), /72,078.00/)
  })
  await test('调整期原文联查', async () => {
    await nav('勾稽体检')
    await btn('调整期核验').click()
    await page.getByText('2026-AA', { exact: true }).dblclick()
    await btn('查明细').click()
    const grid = p.locator('main.front .grid:visible')
    await grid.locator('[data-row-id]').first().waitFor()
    assert.equal(await grid.getAttribute('aria-rowcount'), '1')
    assert.match(await grid.innerText(), /记-9/)
    await btn('原始期间 2026-AA ×').waitFor()
  })
  await test('Y07', async () => {
    await analysis('往来及集中度分析')
    await label('比较方式').selectOption('分月分季度')
    await p.evaluate(() => {
      window.rankQueries = []
      window.__TAURI_INTERNALS__.invoke = (cmd, args) => {
        if (args.op === 'finance') window.rankQueries.push(args.a.tabId)
        return window.ledgerInvoke(cmd, args)
      }
    })
    await label('排名口径').selectOption('per_year')
    await page.locator('.ranking').waitFor()
    assert.equal(
      new Set(
        (
          await page
            .locator('.ranking tbody tr td:first-child')
            .allTextContents()
        ).map((x) => x.slice(0, 6)),
      ).size,
      12,
    )
    assert.equal(await p.evaluate(() => window.rankQueries.length), 1)
    const path = join(dir, '十表.xlsx')
    await btn('十表合并导出（末期排名）').click()
    await promisify(execFile)(
      py,
      ['-X', 'utf8', '-c', dialog, String(pid), path],
      { windowsHide: true },
    )
    await page
      .getByText(/已导出/)
      .first()
      .waitFor({ timeout: 15000 })
    await promisify(execFile)(py, [
      '-c',
      'import sys,openpyxl;w=openpyxl.load_workbook(sys.argv[1]);assert len(w.sheetnames)==15 and w.sheetnames[:5]==["资产结构","负债结构","权益结构","资本结构","损益结构"] and w.sheetnames[-1]=="计算基准";assert any(c.data_type=="f" for r in w["收入成本分析"] for c in r)',
      path,
    ])
  })
  await test('Y04', async () => {
    await nav('月度分析')
    await btn('添加对比项目').click()
    await label('辅助对象').check()
    await page
      .locator('dialog [data-code="1002"]')
      .filter({ hasText: '甲' })
      .first()
      .click()
    assert.equal(
      await page
        .locator('[data-period="202601"] [data-value]')
        .nth(1)
        .innerText(),
      '5,500.00',
    )
  })
  await test('Y05', async () => {
    await nav('月度分析')
    for (const [i, side] of [
      [1, '借'],
      [2, '贷'],
    ]) {
      await page
        .locator('[data-period="202612"] [data-value]')
        .nth(i)
        .dblclick()
      await ready()
      assert.equal(await label('借贷方向').inputValue(), side)
      assert.equal(
        await p.locator('.grid:visible').getAttribute('aria-rowcount'),
        '1',
      )
      await btn('‹ 返回').click()
    }
  })
  await test('R08', async () => {
    await nav('已勾选清单')
    await page
      .getByText(/合同编号三/)
      .first()
      .waitFor()
    assert.match(await page.innerText(), /待复核/)
    assert.match(await page.innerText(), /签名改变/)
    await label('查找目标凭证').fill('901')
    await btn('查找分录').click()
    await label('关联目标').selectOption({ index: 1 })
    await btn('确认恢复').click()
    await page.locator('tbody input').first().waitFor()
    assert.equal(await label('审计备注').inputValue(), '合同编号三')
    assert.equal(await label('审计标签').inputValue(), '待复核')
    assert.equal((await call('pendingMarks')).length, 0)
  })
  async function checkAmount(name, amount) {
    const path = join(dir, name + '.xlsx')
    await btn('导出 XLSX').click()
    await promisify(execFile)(
      py,
      ['-X', 'utf8', '-c', dialog, String(pid), path],
      { windowsHide: true },
    )
    await p
      .locator('main.front')
      .getByText(/已导出/)
      .first()
      .waitFor({ timeout: 15000 })
    await promisify(execFile)(py, [
      '-c',
      'import sys,openpyxl; s=openpyxl.load_workbook(sys.argv[1],data_only=True).active; assert [r[0] for r in s.values if isinstance(r[0],(int,float))]==[float(sys.argv[2])]',
      path,
      String(amount),
    ])
  }
  for (const cross of [false, true])
    await test('Y16' + (cross ? '跨科目' : '展开辅助'), async () => {
      const grid = p.locator('.grid:visible')
      if (cross) {
        await nav('辅助账')
        await ready()
        await btn('跨科目汇总').click()
        await label('搜索辅助项').fill('远航机电')
        await label('辅助具体项').selectOption('远航机电')
        await grid
          .locator('[data-field=code][title="11220101"]')
          .first()
          .waitFor()
      } else {
        for (const code of ['1122', '112201', '11220101'])
          await btn('展开 ' + code).click()
        await label('辅助维度').selectOption('客户')
      }
      const cell = cross
        ? grid
            .locator(
              '[data-row]:has([data-field=code][title="11220101"]) [data-field=closingDr]',
            )
            .first()
        : grid
            .locator('[data-row-kind=aux]')
            .filter({ hasText: '远航机电' })
            .first()
            .locator('[data-field=dr]')
      await cell.click()
      const amount = Number((await cell.innerText()).replaceAll(',', ''))
      assert.ok(amount > 0)
      await checkAmount('局部' + cross, amount)
    })
  await test('R03辅助贷方', async () => {
    await nav('辅助账')
    await ready()
    await btn('方向 + 余额').click()
    await ready()
    const cell = p
      .locator(
        '.grid:visible [data-row]:has([data-field=code][title="2202"]) [data-field=closing]',
      )
      .first()
    await cell.click()
    const amount = Number((await cell.innerText()).replaceAll(',', ''))
    assert.ok(amount < 0)
    await checkAmount('辅助贷方', amount)
  })
  await test('R03凭证复制', async () => {
    await nav('凭证查阅')
    await p.locator('.voucher-paper:visible').waitFor()
    await p.evaluate(() => {
      navigator.clipboard.write = async ([item]) => {
        window.paperText = await (await item.getType('text/plain')).text()
      }
      navigator.clipboard.writeText = async (value) => {
        window.paperText = value
      }
    })
    await btn('复制').click()
    await p.waitForFunction(() => window.paperText?.includes('购销业务'))
  })
  await test('Y09', async () => {
    const db = new DatabaseSync(book.path)
    db.exec(
      "UPDATE entries SET name='同名科目' WHERE code IN ('6001','6401','6602')",
    )
    db.close()
    await nav('对方科目分析')
    await btn('本方科目').click()
    const account = page.getByPlaceholder('搜索科目编码或名称')
    await account.fill('1002')
    await account.press('Enter')
    await btn('开始全量拆分').click()
    await page
      .getByText(/已完成/)
      .first()
      .waitFor()
    const rows = page.locator('tbody tr').filter({ hasText: '同名科目' })
    await rows.first().waitFor()
    assert.equal(await rows.count(), 3)
    await rows.filter({ hasText: '6401' }).dblclick()
    await page.locator('tbody tr').first().waitFor()
    assert.equal(await page.locator('tbody tr').count(), 45)
    assert.doesNotMatch(
      await page.locator('tbody').innerText(),
      /记-901|记-903/,
    )
  })
  await test('Y03', async () => {
    const db = new DatabaseSync(book.path)
    for (const [n, v] of [
      [202412, 100],
      [202501, 120],
      [202512, 120],
      [202601, 180],
    ])
      db.prepare(
        "INSERT INTO entries(k,p,rawp,firstp,cover,code,name,dims,opening,dr,cr,closing,src,line,qty,unit,price) VALUES('B',?,?,?,?,'1001','现金','',?,0,0,?,1,?,'','','')",
      ).run(n, String(n), n, n, v * 10000, v * 10000, n)
    db.close()
    await p.reload()
    await ready()
    await btn('查看 1001 跨年衔接').click()
    const dialog = p.locator('dialog[open]')
    assert.match(await dialog.innerText(), /2025.*20.00/)
    assert.match(await dialog.innerText(), /2026.*60.00/)
    assert.equal(await dialog.locator('article').count(), 4)
  })
  assert.deepEqual(failures, [])
}
