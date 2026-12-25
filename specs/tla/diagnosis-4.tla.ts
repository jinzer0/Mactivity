type Request = "first" | "next"
type Phase = "new" | "active" | "released"

let phase: Record<Request, Phase> = { first: "new", next: "new" }
let queued = { first: false, next: false }
let cancelled = { first: false, next: false }
let deliveries = { first: 0, next: 0 }
let deliveredAfterRelease = false
let closed = false

// MacStatus registers each completion under a fresh token.
export function register(id: Request) {
  if (phase[id] !== "new" || closed) return
  phase[id] = "active"
}

// The native completion handler queues a token, not a Rust reference.
export function enqueue(id: Request) {
  if (phase[id] === "new" || queued[id]) return
  queued[id] = true
}

// Dropping a NotificationRequest removes only its own registration.
export function cancel(id: Request) {
  if (phase[id] !== "active") return
  phase[id] = "released"
  cancelled[id] = true
}

// MacStatus drops the rest of its registrations at shutdown.
export function close() {
  closed = true
  cancel("first")
  cancel("next")
}

// The main-queue trampoline takes a one-shot registration before calling it.
export function dispatch(id: Request) {
  if (!queued[id]) return
  queued[id] = false
  if (phase[id] !== "active") return
  deliveredAfterRelease = deliveredAfterRelease || closed || cancelled[id]
  phase[id] = "released"
  if (deliveries[id] < 2) deliveries[id]++
}

export const noDeliveryAfterRelease = () => !deliveredAfterRelease
export const oneDeliveryPerRequest = () => deliveries.first <= 1 && deliveries.next <= 1
export const noRegistrationsAfterClose = () =>
  !closed || (phase.first !== "active" && phase.next !== "active")
