// Two requests, one live update, and expiry of each requested sample.
type RequestId = 1 | 2
let state = {
  issued: 0,
  active: 0,
  shown: 0,
  live: 0,
  frozen: 0,
  openedAt: 0,
  expired: { 1: false, 2: false },
}

// open_history / request_history: replacing the request keeps its range end.
export function request() {
  if (state.issued === 2) return
  if (state.active === 0) {
    state.frozen = state.live
    state.openedAt = state.live
  }
  state.issued++
  state.active = state.issued
  state.shown = 0
}

// DashboardView::update_snapshot while an inspection is open.
export function publish() {
  state.live = 1
}

// LiveSession::request_history checks generation and expiry before apply_history.
export function reply(id: RequestId) {
  if (id > state.issued || state.active !== id || state.expired[id]) return
  state.shown = id
}

// The selected sample's expiry timer, which cannot clear a replacement sample.
export function expire(id: RequestId) {
  if (id > state.issued) return
  state.expired[id] = true
  if (state.shown === id) state.shown = 0
}

// Tab switch, cancel, and epoch reset all remove the inspection.
export function cancel() {
  state.active = 0
  state.shown = 0
}

export function latestOnly() {
  return state.shown === 0 || state.shown === state.active
}

export function noExpiredSample() {
  return (state.shown !== 1 || !state.expired[1]) && (state.shown !== 2 || !state.expired[2])
}

export function frozenEndpoint() {
  return state.active === 0 || state.frozen === state.openedAt
}
