import assert from 'node:assert/strict'
const fmt = await import('../src/format.ts').catch((e) => {
  if (e.code !== 'ERR_MODULE_NOT_FOUND') throw e
  return {}
})
assert.equal(typeof fmt.amount, 'function', '缺少统一金额格式化工具')
const { amount, percent, points, uppercase } = fmt
assert.equal(fmt.voucherText('[202503,"记","10"]'), '2025年3月 记-10')
assert.equal(fmt.voucherText('["2026-AA","记","10"]'), '2026-AA 记-10')
assert.equal(fmt.checkText('差额 11234.0050'), '差额 11,234.0050')
assert.equal(fmt.checkText('客户:1001.01 待核'), '客户:1001.01 待核')
assert.equal(fmt.checkText('35703 行，保留原记录'), '35,703 行，保留原记录')
assert.equal(amount(1234567.895).text, '1,234,567.90')
assert.deepEqual(
  ['元', '万元', '百万元', '亿元'].map(
    (金额单位) => amount(123456789, { 金额单位 }).text,
  ),
  ['123,456,789.00', '12,345.68', '123.46', '1.23'],
)
assert.equal(
  amount('123456789012345.6789', { 小数位: '4' }).text,
  '123,456,789,012,345.6789',
)
assert.equal(percent(0.1234), '12.34%')
assert.equal(points(0.05), '+5.00 个百分点')
assert.equal(points(-0.02), '-2.00 个百分点')
assert.equal(amount(0).text, '—')
assert.equal(amount(0, { 零值: '数字' }).text, '0.00')
assert.equal(amount('').text, '')
assert.equal(amount(null).text, '未提供')
assert.equal(amount(NaN).text, '')
assert.match(amount(NaN).title, /无法计算/)
assert.equal(amount(-5).red, true)
assert.equal(amount(-5, { 负数红字: '关闭' }).red, false)
assert.equal(amount(-5, {}, true).red, false)
assert.equal(amount(-5, { 负数: '括号' }).text, '(5.00)')
const tiny = amount('0.0001', { 金额单位: '万元' })
assert.equal(tiny.text, '0.00')
assert.match(tiny.title, /0\.0001 元/)
assert.match(tiny.title, /非零小额，按当前单位舍入/)
const negativeTiny = amount('-4999.9999', { 金额单位: '百万元' })
assert.equal(negativeTiny.text, '-0.00')
assert.match(negativeTiny.title, /-4999\.9999 元.*非零小额，按当前单位舍入/)
assert.equal(amount(0, { 金额单位: '亿元' }).title, '0 元')
assert.equal(amount(500000, { 金额单位: '亿元' }).text, '0.01')
assert.equal(amount(500000, { 金额单位: '亿元' }).title, '500000 元')
assert.equal(uppercase(0), '零元整')
assert.equal(uppercase(-10001.02), '负壹万零壹元零贰分（红字）')
assert.equal(uppercase('100010001.50'), '壹亿零壹万零壹元伍角')
assert.match(uppercase(-0.0049), /零元整.*红字.*分以下尾差/)
assert.match(uppercase('1.0050'), /^壹元零壹分.*分以下尾差/)
assert.match(uppercase(9.9999), /^壹拾元整.*分以下尾差/)
assert.throws(() => uppercase('abc'))
console.log(
  '通过：千分符、小数、四档金额单位、百分比、百分点、四态、红字、小额舍入提示、人民币大写',
)
