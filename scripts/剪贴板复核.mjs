import assert from 'node:assert/strict'
import test from 'node:test'
import { writeTable } from '../src/ledger.ts'

test('复制值保护公式、编码和负金额，单元格内换行制表不串列', async () => {
  let item
  globalThis.ClipboardItem = class {
    constructor(data) {
      Object.assign(this, data)
    }
  }
  Object.defineProperty(navigator, 'clipboard', {
    value: {
      write: async ([entry]) => {
        item = entry
      },
    },
  })
  await writeTable('=1+1\t-1+2\t-12.34\t0001\t @甲\t<乙>')
  const plain = await item['text/plain'].text()
  assert.equal(plain, "'=1+1\t'-1+2\t-12.34\t0001\t' @甲\t<乙>")
  const html = await item['text/html'].text()
  assert.equal(html.match(/mso-number-format/g)?.length, 4)
  assert.ok(html.includes('&lt;乙&gt;'))
  await writeTable([
    ['甲\t乙\r\n丙', '0001'],
    ['丁', '2'],
  ])
  assert.deepEqual(
    (await item['text/plain'].text())
      .split('\r\n')
      .map((r) => r.split('\t').length),
    [2, 2],
  )
  await writeTable([
    ['疑点', '核对合同'],
    ['函证', '001'],
  ])
  assert.equal(await item['text/plain'].text(), '疑点\t核对合同\r\n函证\t001')
  navigator.clipboard.write = async () => {
    throw Error('拒绝写入')
  }
  await assert.rejects(writeTable('甲'), /拒绝写入/)
})
