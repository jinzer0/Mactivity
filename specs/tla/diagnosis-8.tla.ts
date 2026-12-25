// One in-flight sweep, two requests, one consent cycle and one reset.
let state = {
  epoch: 0,
  closed: false,
  consent: 0,
  sweep: false,
  published: false,
  queued: false,
  claimed: false,
  stale: false,
  request: 0,
  showing: 0,
}

// Publisher.options: the original sweep has epoch and consent generation zero.
export function collect() {
  if (state.closed || state.epoch !== 0 || state.consent !== 0) return
  state.sweep = true
}

// Mailbox.publish: accept once before replacing the pending view.
export function publish() {
  if (!state.sweep || state.published || state.epoch !== 0 || state.closed) return
  state.published = true
  if (state.consent === 0) state.queued = true
}

// take_alerts: the app may delay dispatch after receiving a candidate.
export function claim() {
  if (!state.queued) return
  state.queued = false
  state.claimed = true
}

// accepts_alert: recheck the ticket after an asynchronous permission result.
export function dispatch() {
  if (!state.claimed || state.closed || state.epoch !== 0 || state.consent !== 0) return
  state.claimed = false
  if (state.consent !== 0) state.stale = true
}

// set_alerts: disable then enable; the original generation never returns.
export function toggle() {
  if (state.closed || state.consent === 2) return
  state.consent++
  state.queued = false
}

// request_history and delivery on the application executor.
export function request() {
  if (state.closed || state.epoch !== 0 || state.request === 2) return
  state.request++
  state.showing = 0
}

export function reply(id: 1 | 2) {
  if (state.closed || state.epoch !== 0 || id !== state.request) return
  state.showing = id
}

// Mailbox.reset / close invalidate the active request and pending candidates.
export function reset() {
  if (state.closed) return
  state.epoch = 1
  state.queued = false
  state.showing = 0
}

export function close() {
  state.closed = true
  state.queued = false
  state.showing = 0
}

export function currentConsentOnly() {
  return !state.stale && (!state.queued || state.consent === 0)
}

export function latestOnly() {
  return state.showing === 0 || state.showing === state.request
}

export function resetPurges() {
  return (!state.closed && state.epoch === 0) || (!state.queued && state.showing === 0)
}
