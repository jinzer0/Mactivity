let state = {
  generation: 0,
  queued: false,
  writing: false,
  onDisk: false,
  visible: false,
  recording: true,
  erase: false,
  disabled: false,
  diskConsent: true,
  complete: false,
  failed: false,
  restarted: false,
}

// append: one pre-boundary event is enough to test the stale-write race.
export function enqueue() {
  if (state.generation !== 0 || state.writing || state.visible) return
  state.queued = true
}

// next_work: claim the write, then release the mailbox while doing I/O.
export function claim() {
  if (!state.queued) return
  state.queued = false
  state.writing = true
}

// set_preferences / clear: invalidate both the view and unclaimed input.
export function invalidate(mode: "clear" | "disable") {
  if (state.generation !== 0) return
  state.generation = 1
  state.queued = false
  state.visible = false
  state.recording = false
  state.disabled = mode === "disable"
  state.erase = true
}

// finish: a claimed OS write can finish late, but cannot publish stale state.
export function finishWrite() {
  if (!state.writing) return
  state.writing = false
  state.onDisk = true
  if (state.generation === 0) state.visible = true
}

// apply_settings: persist off before deleting, restore consent only after success.
export function finishErase(outcome: "ok" | "ioError") {
  if (state.writing || !state.erase) return
  state.diskConsent = false
  state.erase = false
  if (outcome === "ioError") {
    state.failed = true
    return
  }
  state.onDisk = false
  state.diskConsent = !state.disabled
  state.recording = !state.disabled
  state.complete = true
}

export function retry() {
  if (!state.failed) return
  state.failed = false
  state.erase = true
}

// open: no old data is visible after acknowledged deletion or durable opt-out.
export function restart() {
  if ((!state.complete && !state.failed) || state.restarted) return
  state.restarted = true
  state.visible = state.onDisk && state.diskConsent
}

export function oldViewIsHidden() {
  return state.generation === 0 || (!state.queued && !state.visible)
}

export function completionMeansErased() {
  return !state.complete || (!state.onDisk && !state.writing)
}

export function pendingOrFailedStopsRecording() {
  return !(state.erase || state.failed) || !state.recording
}

export function completedDisableStaysOff() {
  return !(state.complete && state.disabled) || (!state.recording && !state.diskConsent)
}
