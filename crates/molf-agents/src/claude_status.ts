import type { EngineInterface, Register } from 'claude-code'

let queue: Promise<unknown> = Promise.resolve()

async function post($: EngineInterface, event: string, payload: object) {
  const socketPath = await $.env.get('MOLF_SOCKET')
  const session = await $.env.get('MOLF_SESSION')
  const incarnation = await $.env.get('MOLF_INCARNATION')
  const run = await $.env.get('MOLF_AGENT_RUN')
  if (!socketPath || !session || !incarnation || !run) return
  const header = JSON.stringify({
    v: 2,
    agent: 'claude',
    event,
    session: Number(session),
    incarnation: Number(incarnation),
    run,
  })
  await $.http.fetch('http://molf/hook', {
    method: 'POST',
    socketPath,
    body: `${header}\n${JSON.stringify(payload)}`,
  })
}

function report($: EngineInterface, event: string, payload: object) {
  queue = queue.then(() => post($, event, payload)).catch(() => undefined)
}

export const register: Register = on => {
  on('turn.start', async ($, e, next) => {
    if (!(e as any).agentId) report($, 'turn.start', {})
    return next(e)
  })

  on('turn.complete', async ($, e, next) => {
    const answer = await next(e)
    if (!(e as any).agentId) report($, 'turn.complete', { reason: e.reason })
    return answer
  })

  on('tool.call', async ($, e, next) => {
    if (!(e as any).agentId) report($, 'tool.call', {})
    return next(e)
  })
}
