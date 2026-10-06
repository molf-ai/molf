import type { EngineInterface, Register } from 'claude-code'

// Spike only: post every event of interest to a Unix socket and log what
// comes back, so we learn what the engine really delivers.
async function post($: EngineInterface, kind: string, body: unknown) {
  const socketPath = await $.env.get('MOLF_PROBE_SOCKET')
  if (!socketPath) return undefined
  const sid = await $.session.id()
  return $.http.fetch(`http://molf/${kind}`, {
    method: 'POST',
    socketPath,
    body: JSON.stringify({ sid, body }),
  })
}

export const register: Register = on => {

  on('session.start', async ($, e, next) => {
    // Inbound channel: a long poll the daemon answers with a prompt to submit.
    let polling = false
    $.clock.every(500, () => {
      if (polling) return
      polling = true
      void (async () => {
        try {
          const r = await post($, 'poll', null)
          const text = r?.ok ? r.text : ''
          if (text) {
            await post($, 'submitting', text)
            const res = await $.prompt.submit({ text, asUser: true })
            await post($, 'submitted', res)
          }
        } catch (err) {
          await post($, 'poll-error', String(err))
        } finally {
          polling = false
        }
      })()
    })
    await post($, 'start', { cwd: await $.session.cwd(), model: await $.session.model() })
    await post($, 'commands', (await $.command.list()).map(c => c.name))
    await post($, 'config', (await $.config.list()).map(r => [r.key, (r as any).value]))
    return next(e)
  })

  on('session.append', async ($, e, next) => {
    const r = await next(e)
    void post($, 'append', { door: e.door, agentId: (e as any).agentId, message: e.message, uuid: r.uuid })
    return r
  })

  on('turn.step', async function* ($, e, next) {
    const it = next(e)
    let n = 0
    for (;;) {
      const r = await it.next()
      if (r.done) return r.value
      const c: any = r.value
      if (c.kind !== 'engine') void post($, 'chunk', { n: n++, agentId: e.agentId, chunk: c })
      yield c
    }
  })

  on('tool.check', async ($, e, next) => {
    const v = await next(e)
    if (v.decision !== 'ask') return v
    const r = await post($, 'ask', { tool: (e as any).tool, input: (e as any).input })
    const answer = r?.ok ? r.text.trim() : ''
    return answer === 'allow' || answer === 'deny' ? { decision: answer, reason: 'answered in molf' } : v
  })

  on('turn.complete', async ($, e, next) => {
    const r = await next(e)
    void post($, 'complete', { reason: (e as any).reason })
    return r
  })
}
