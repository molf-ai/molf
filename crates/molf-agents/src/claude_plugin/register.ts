// molf's plugin for Claude Code (D200): reports the conversation to molf's
// daemon so that a tab can show it as a chat, and carries the chat's
// messages, answers and commands back in. The terminal stays the agent's.
//
// Everything goes over one Unix socket the daemon names in MOLF_CHAT_SOCKET,
// as small HTTP requests: the plugin has no way to listen, so what the daemon
// wants to say waits for the plugin's next long poll. Without the variable —
// a session started with `agents.chat` off, or claude run outside molf — the
// plugin does nothing at all.
//
// The engine's validator wants `$` handed only to functions declared at the
// top of this file, and environment variables named by literals.

import type { EngineInterface, Register } from 'claude-code'

type Item =
  | { kind: 'user'; text: string }
  | { kind: 'assistant'; text: string }
  | { kind: 'tool'; id: string; name: string; input: unknown }
  | { kind: 'result'; id: string; text: string; error: boolean }

// Requests leave in the order they were made: the daemon builds the
// conversation from them, and two in flight at once could swap.
let queue: Promise<unknown> = Promise.resolve()
let polling = false
// The running turn, which an interrupt from the chat ends.
let turnId: string | undefined

async function where($: EngineInterface) {
  const socketPath = await $.env.get('MOLF_CHAT_SOCKET')
  if (!socketPath) return undefined
  return {
    socketPath,
    session: Number(await $.env.get('MOLF_SESSION')),
    incarnation: Number(await $.env.get('MOLF_INCARNATION')),
    run: (await $.env.get('MOLF_AGENT_RUN')) ?? '',
  }
}

async function post($: EngineInterface, route: string, body: object) {
  const to = await where($)
  if (!to) return undefined
  const { socketPath, ...who } = to
  return $.http.fetch(`http://molf/${route}`, {
    method: 'POST',
    socketPath,
    body: JSON.stringify({ ...who, ...body }),
  })
}

function send($: EngineInterface, route: string, body: object) {
  queue = queue.then(() => post($, route, body)).catch(() => undefined)
}

function text(content: unknown): string {
  if (typeof content === 'string') return content
  if (!Array.isArray(content)) return ''
  return content
    .filter((block: any) => block?.type === 'text' && typeof block.text === 'string')
    .map((block: any) => block.text)
    .join('\n')
}

// One stored row of the conversation as items: only what a person reads.
// Reminders, attachments and notices are the engine's own bookkeeping.
function commandItems(content: unknown): Item[] {
  const body = text(content)
  const name = /<command-name>\/?([^<]*)<\/command-name>/.exec(body)
  if (name) {
    const args = /<command-args>([\s\S]*?)<\/command-args>/.exec(body)?.[1].trim()
    return [{ kind: 'user', text: `/${name[1]}${args ? ` ${args}` : ''}` }]
  }
  const output = /<local-command-stdout>([\s\S]*?)<\/local-command-stdout>/.exec(body)?.[1]
  const plain = output?.replace(/\u001b\[[0-9;?]*[A-Za-z]/g, '').trim()
  return plain ? [{ kind: 'assistant', text: plain }] : []
}

function itemsOf(door: string, content: unknown): Item[] {
  const blocks: any[] = Array.isArray(content) ? content : [{ type: 'text', text: content }]
  const items: Item[] = []
  for (const block of blocks) {
    if (door === 'prompt' && block?.type === 'text' && block.text) {
      items.push({ kind: 'user', text: block.text })
    } else if (door === 'response' && block?.type === 'text' && block.text) {
      items.push({ kind: 'assistant', text: block.text })
    } else if (door === 'response' && block?.type === 'tool_use') {
      items.push({ kind: 'tool', id: block.id, name: block.name, input: block.input })
    } else if (door === 'tool-result' && block?.type === 'tool_result') {
      items.push({ kind: 'result', id: block.tool_use_id, text: text(block.content), error: !!block.is_error })
    }
  }
  return items
}

// The conversation so far, for a run that resumed one: loads are not appends.
async function history($: EngineInterface): Promise<Item[]> {
  const items: Item[] = []
  for (const message of await $.session.messages()) {
    if (message.role === 'user' && message.text) items.push({ kind: 'user', text: message.text })
    if (message.role === 'assistant' && message.text) items.push({ kind: 'assistant', text: message.text })
    for (const use of message.toolUses ?? []) {
      items.push({ kind: 'tool', id: use.tool_use_id, name: use.tool, input: use.input })
      if (use.text !== undefined) items.push({ kind: 'result', id: use.tool_use_id, text: use.text, error: !!use.isError })
    }
  }
  return items
}

async function status($: EngineInterface) {
  send($, 'status', { model: await $.session.model() })
}

async function commands($: EngineInterface) {
  const listed = await $.command.list()
  send($, 'commands', { commands: listed.map(c => ({ name: c.name, description: c.description })) })
  return listed
}

async function prompt($: EngineInterface, text: string) {
  const slash = /^\/(\S+)\s*([\s\S]*)$/.exec(text.trim())
  if (slash && (await commands($)).some(c => c.name === slash[1])) {
    await $.command.run({ command: slash[1], args: slash[2] })
    await status($)
    return
  }
  await $.prompt.submit({ text, asUser: true })
}

// One long poll: the daemon holds it until it has something for us.
async function poll($: EngineInterface) {
  if (polling) return
  polling = true
  try {
    const answer = await post($, 'poll', {})
    if (!answer?.ok || !answer.text) return
    const order = JSON.parse(answer.text)
    if (order.kind === 'prompt') {
      await prompt($, order.text)
    } else if (order.kind === 'command') {
      await $.command.run({ command: order.command, args: order.args })
      await status($)
    } else if (order.kind === 'interrupt' && turnId) {
      await $.turn.abort({ turnId })
    }
  } catch {
    // The daemon went away or the order failed: the next poll tries again.
  } finally {
    polling = false
  }
}

async function permission($: EngineInterface, id: string, tool: string, input: unknown) {
  // The daemon answers within half a minute: `wait` means ask again, so
  // no deadline of the engine's or the HTTP stack's is ever in play.
  for (;;) {
    const answer = await post($, 'ask', { id, tool, input })
    const word = answer?.ok ? answer.text.trim() : 'ask'
    if (word !== 'wait') return word
  }
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    if (await where($)) {
      send($, 'start', { model: await $.session.model(), items: await history($) })
      await commands($)
      $.clock.every(250, () => void poll($))
    }
    return next(e)
  })

  on('session.end', async ($, e, next) => {
    send($, 'end', {})
    return next(e)
  })

  on('session.append', async ($, e, next) => {
    const stored = await next(e)
    // A subagent's rows stay its own: the chat shows the call that started it.
    if (!(e as any).agentId) {
      const framed = e.origin.kind === 'plugin' && !e.origin.asUser
      const items =
        e.door === 'command' ? commandItems(e.message.content) : framed ? [] : itemsOf(e.door, e.message.content)
      if (items.length) send($, 'items', { items })
    }
    return stored
  })

  on('turn.start', async ($, e, next) => {
    turnId = e.turnId
    send($, 'turn', { active: true })
    return next(e)
  })

  on('turn.complete', async ($, e, next) => {
    const answer = await next(e)
    turnId = undefined
    send($, 'turn', { active: false })
    return answer
  })

  on('turn.step', async function* ($, e, next) {
    const stream = next(e)
    for (;;) {
      const piece = await stream.next()
      if (piece.done) return piece.value
      const chunk: any = piece.value
      if (!e.agentId && chunk.kind === 'text' && chunk.text) send($, 'delta', { text: chunk.text })
      yield piece.value
    }
  })

  on('tool.check', async ($, e, next) => {
    const verdict = await next(e)
    if (verdict.decision !== 'ask' || !e.tool_use_id || !(await where($))) return verdict
    const word = await permission($, e.tool_use_id, e.tool, e.input)
    if (word === 'allow' || word === 'deny') return { decision: word, reason: 'Answered in molf.' }
    return verdict
  })

  // The permission mode reaches plugins only through the settings hooks'
  // payloads; the chat shows it and never sets it.
  on('classic.UserPromptSubmit', async ($, e, next) => {
    send($, 'status', { mode: (e as any).permission_mode })
    return next(e)
  })
}
