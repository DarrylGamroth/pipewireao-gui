# Proposed live simulator controls

## Scope

Phase 1 reads the source's acknowledged acquisition state and immutable model
metadata. The four lifecycle buttons send the same verified RTC session requests
as the Session panel. They affect every source in that session. No dashboard
gesture writes to a plant or bypasses the session owner.

This proposal adds runtime plant adjustments. It requires work in the simulator
owner, RTC and native PipeWire bindings before the clients can enable edits.
The names below are proposed names. The current source-control v1 run, reset,
query and rejection formats stay unchanged.

## Ownership and discovery

1. The deployment binds each controllable simulated source to an optional
   companion PipeWire node on the same private core. The owner advertises
   `pipewireao.simulator-control/1`, the source instance, owner identity and a
   capability revision. The RTC verifies these against the exact deployment,
   source, connection and object serial. No matching node means read-only.
2. The companion advertises scalar controls through `SPA_PARAM_PropInfo` and
   publishes applied values and the current revision in `SPA_PARAM_Props`.
   Use existing named `SPA_PROP_params` fields with a versioned descriptor for
   units, component identity, bounds, allowed states and coupled fields.
   Units, reference conditions and precision come from the plant. Missing or
   contradictory descriptors disable editing. Multiple layers, sensors or
   mirrors have distinct stable component IDs.
3. The RTC supervisor is the sole authorized writer. Enforce that restriction
   with core permissions and owner admission. Keep both the companion and the
   acquisition protocol out of generic direct engineering writes. Expose a
   typed RTC read and an explicit conditional update through the native client
   and the host-managed browser bridge. Keep the restricted browser profile
   read-only. A verified session alone does not grant write access.
4. Build one shared client model for discovery, unit conversion, validation,
   drafts and readback. Both renderers offer observed and proposed values,
   Apply and Discard. Edits remain local until Apply. Don't persist values
   with layouts or replay drafts on attach. A changed descriptor or revision
   marks a draft stale and requires a fresh review.

## First candidates

| Control group | Required definition | Condition for live admission |
| --- | --- | --- |
| Detector noise | Enabled state and read noise in electrons RMS per read | Source can switch at a frame boundary with a defined random stream policy |
| Guide source | Photon rate, reference band and collecting area, or a magnitude with its zero point | Photometry and calibrated gain are unambiguous |
| Atmospheric strength | Fried parameter in metres at the declared reference wavelength | Prepared phase screens can be rescaled consistently |
| Layer wind | Signed velocity components in m/s with axes and layer identity | Advection remains continuous at the change |
| Vibration | Axis, amplitude convention and units, frequency in Hz, phase convention | Owner validates sampled frequency, limits and phase continuity |

Start with one independently adjustable, owner-supported scalar such as read
noise. Advertise only the controls each backend can actually implement. Changes
to geometry, model cadence, graph topology, calibration, seed initialization
and backend selection remain deployment operations. Treat exposure as fixed
until the owner defines timing and detector metadata changes together.

## Update and acknowledgement

- The client submits a bounded group of proposed values in native units with
  the verified session identity, source instance, acquisition generation,
  capability revision, expected settings revision and a fresh request token.
  The RTC admits one pending update per source. It rejects concurrent or stale
  requests and unsupported combinations before writing. A grouped change is
  all-or-nothing within one source. There is no cross-source atomicity.
- The owner validates type, finite values, bounds, dependencies and current
  acquisition state. Its PipeWire callback copies a bounded request into
  preallocated storage. The simulation thread adopts a prepared configuration
  between completed exchanges before generating the next frame. Keep allocation,
  compilation, I/O and blocking waits out of the frame path. A paused source
  either accepts a documented next-frame change or reports that it must run.
- Publish an acknowledgement containing the token, identity, outcome,
  revision, effective acquisition generation and first affected sequence.
  Return the values actually adopted. A transport write or an old matching
  value is insufficient. If the outcome is unknown after timeout, disconnect,
  reset or replacement, retire the pending edit and require a new read.
  Never retry automatically or redirect an in-flight change to a new owner.
- Retain request and outcome in RTC request history. Log the applied revision,
  values, units and effective frame for replay. Tie recorded frames to that
  revision. Define whether each setting survives reset, publish the resulting
  observed revision and invalidate all outstanding drafts.

## Validation before enabling writes

Use private cores and the CPU simulator first. Exercise a second instrument
with different capabilities, multiple sources, a hardware-only profile, stale
tokens, duplicate writers, disconnection, owner restart, reset, malformed
descriptors and read-only sessions. Verify actual frame effects with seeded
inputs on both sides of the reported boundary. Check GUI, TUI and browser
produce equivalent requests and never issue writes when controls are hidden
or disabled. Compare command latency, dropped samples and allocations with
controls idle and under bounded updates. Repeat for each supported accelerator
before enabling that backend.
