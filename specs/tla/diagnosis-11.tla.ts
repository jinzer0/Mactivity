// Check three consent generations, including a reply queued across off/on.
type Id = 1 | 2 | 3
let state = {
  token: 0,
  pending: 0,
  granted: 0,
  optedIn: false,
  closed: false,
  epoch: 0,
  eventEpoch: -1,
  eventGrant: 0,
  dispatched: false,
  badSend: false,
}

// Consent::notify_change, followed by request_authorization.
export function optIn() {
  if (state.closed || state.optedIn || state.token === 3) return
  state.optedIn = true
  state.token++
  state.pending = state.token
}

// AlertDelivery::invalidate before removing the user's preference.
export function optOut() {
  if (state.closed || !state.optedIn) return
  state.optedIn = false
  state.pending = 0
  state.granted = 0
}

// authorization_reply, after its native async gap (including an old grant).
export function reply(id: Id) {
  if (state.closed || id !== state.pending || id > state.token) return
  state.pending = 0
  if (state.optedIn) state.granted = id
}

// Permission denied by a fresh OS read or send result.
export function revoke() {
  if (state.closed || state.granted === 0) return
  state.granted = 0
  state.eventGrant = 0
}

// Events::observe; simulated stored event captured with its active permission.
export function observe() {
  if (state.closed || state.granted === 0) return
  state.eventGrant = state.granted
  state.eventEpoch = state.epoch
  state.dispatched = false
}

// LiveSession::wake resets the history and event generation.
export function wake() {
  if (state.closed || state.epoch !== 0) return
  state.epoch = 1
}

// dispatch_alerts, after a separate OS authorization read (OS reply modeled above).
export function dispatch() {
  if (state.closed || !state.optedIn || state.granted === 0 || state.dispatched) return
  if (state.eventEpoch !== state.epoch || state.eventGrant !== state.granted) return
  state.dispatched = true
  if (state.eventGrant !== state.token || state.pending !== 0) state.badSend = true
}

// MonitorSession::finish.
export function close() {
  if (state.closed) return
  state.closed = true
  state.optedIn = false
  state.pending = 0
  state.granted = 0
}

export function latestConsentOnly() {
  return state.granted === 0 ||
    (state.optedIn && !state.closed && state.granted === state.token && state.pending === 0)
}

export function noStaleDispatch() {
  return !state.badSend
}
