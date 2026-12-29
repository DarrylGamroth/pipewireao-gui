# First Link during grouped sample collection

On 29 December 2026 the [GUI #14](https://github.com/DarrylGamroth/pipewireao-gui/issues/14)
test reproduced a request for a replacement Port under the old metadata
on GUI `bdd1f4b` and SDK 5.0.0+0. One ready group enabled 1 ms collection
between presentations. The pending group's source Node stayed at 10.
The worker selected output 20 with serial 10 before the input was ready.
After the output changed to 24 with serial 100, the original worker
obtained a Link proxy before the next presentation could retire the stream.

The [worker](../crates/native/src/pipewire_worker/sample_observation.rs)
now requires the selected output ID, known serial, parent and direction
before requesting the first Link. The existing unique Port checks still
reject ambiguity. On the same schedule neither Port 24 nor a replacement
at 20 with serial 100 obtained a proxy. The next presentation retired
the stream. After both retirement barriers, a fresh observation accepted
serial 100 and could submit. Source removal left the other group intact.

Run with the SDK libraries, tools and configuration on the paths used by
[CI](../.github/workflows/ci.yml).

```sh
cargo test --locked -p pipewireao-gui-native --lib sample_observation
scripts/test-native-registry.sh cargo test --locked --workspace --lib --
```

The [regression](../crates/native/src/pipewire_worker/sample_observation/tests.rs)
uses real worker selection, stream creation, proxy submission and private
core sync replies. Registry snapshots, group readiness and the order of
events are controlled inputs. A proxy proves submission. The test does
not claim that a server registered the wrong Link or delivered a stale frame.

## Factory decision

[PipeWireAO #18](https://github.com/DarrylGamroth/PipeWireAO/issues/18)
asked whether a consumer needs a guarantee before any Link becomes visible.
The five probe cases produced the same results on SDK 5.0.0+0 and the
5.0.1 candidate. Reusing numeric IDs after processing the replacement
registered a Link to the successor. Before processing it the stale request
registered none. The valid, missing Node and local index requests each
registered once. No Links remained after disconnect.

The GUI and [RTC receiver](https://github.com/DarrylGamroth/pipewireao-rtc/blob/6997ad8a6a957026ba2e46c107acd6824772c5ab/docs/validation/selected-links-20261228.md)
both lost an earlier selection before submission. Keeping that selection
prevents the reproduced requests. Keep the standard factory. Client checks
cannot cover replacement between submission and creation on the server.
Revisit atomic serial checks if that window causes a supported client
to register an unintended Link, or a consumer requires zero transient
registrations even in that window.

The clean `codex/gui-port14` worktree excluded unrelated profiling changes.
Rust 1.101.0 passed workspace tests (1,992), formatting, Clippy with
warnings denied, and the shared WASM check. The instrumented workspace,
registry and engineering selectors passed 2,002 checks across all runs.
LCOV recorded 92,964 of 102,429 workspace lines, including all 24 changed
production lines. These runs exclude browser and hardware qualification.
