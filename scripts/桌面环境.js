import { tmpdir } from 'node:os'
import { resolve } from 'node:path'
import { mkdtempSync } from 'node:fs'
export const output = mkdtempSync(resolve(tmpdir(), '看账验收-'))
export const connect = async (chromium, url) =>
  chromium.connectOverCDP(
    (await (await fetch(url + '/json/version')).json()).webSocketDebuggerUrl,
  )
