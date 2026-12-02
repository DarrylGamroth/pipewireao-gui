# Shared typed native backend and POD adapter

Independent protocol modules use `backend::Backend`. Its public API accepts
existing typed requests and returns owned graph/property/sample DTOs and typed
results. It requires no `BinaryTransport`, POD packet, HTTP request or WebSocket.

| Boundary | Owns |
| --- | --- |
| `backend` | Native resources and immutable selections; typed observation, RTC, management and discovery sessions; identity, payload and capability admission |
| `backend::ObservationSession` | Exact metadata/engineering connection, source/rate/port validation, monotonic sample credit and terminal deadlines |
| `service` / `async_service` / `pod_controls` / `wire` | POD decoding/encoding, endpoint negotiation, chunk framing and projection of native parameter records |
| `server` / WebSocket adapter | TCP/HTTP, authentication and Origin checks, global connection budgets, framing and IO deadlines |
| PipeWire module / standalone host | Typed startup options, server/module lifetime, failure propagation and signals |

A protocol-independent consumer can inspect and subscribe using ordinary Rust
values. The same backend can also be passed to the existing POD adapter:

```rust,ignore
use pipewireao_bridge::backend::{Backend, Config, Profile};
use pipewireao_bridge::service::Service;
use std::sync::Arc;

let mut config = Config::default();
config.remote = selected_remote;
config.load_views(operator_views_path)?;
let backend = Backend::start(config)?;
let observation = backend.observation_session(Profile::Restricted)?;
let registry = observation.registry()?;
let pod = Service::from_backend(Arc::clone(&backend))?;
```

The typed entry points are:

- `observation_session`: registry and parsed property inspection, exact-source
  subscriptions, and explicitly enabled full-profile engineering requests.
- `open_rtc`: typed RTC requests and polled responses; each attachment starts
  read-only and retains fresh native identity and unknown-outcome handling.
- `open_management`: artifacts, prepared resources and simulator workflows using
  the existing typed management contract and native capability fences.
- `open_sessions`: typed discovery/configuration choices. `Backend::select`
  resolves an admitted immutable attachment; a discovery record is never authority.

Reuse the existing request/event contracts from `pipewireao_gui`; their codecs
are not invoked by typed backend calls. Native proxies, workers and leases stay
private. Metadata uses the common client DTOs, and samples use `SampleSnapshot`
with owned copied bytes, shape, dtype, layout, source header and acquisition facts.
The POD adapter alone constructs its metadata/chunk envelopes. Its private native
parameter projection preserves existing Props/PropInfo bytes; typed consumers
receive parsed node/control observations.

One observation session owns delivery IDs and one outstanding sample credit.
`SampleSubscription::poll` returns a `SampleDelivery`; acknowledge its exact ID
before another delivery. Dropping/replacing a subscription cannot reset pending
credit or reuse IDs. Invalidation and timeout remain observable while credit is
occupied. The host must service polling and enforce connection deadlines and
concurrency budgets; the web host keeps its 128 total / 64 sample connection
limits. Native readiness, operator intent and request fencing remain backend
checks. Delivery failure never authorizes replay or rebinding unknown requests.

`BinaryTransport` is only an IO interface used by the existing POD protocol
consumer. Another POD transport may reuse it. A different protocol module calls
the typed backend directly and uses its own methods/properties/serialization.
There is no universal command language or new transport implementation here.

The web host starts with `server::Options` → `Config::from_options` →
`Bridge::configured`. `service::ServiceConfig` remains a compatibility alias for
`backend::Config`. Listener failure is observed on the loading context loop;
all native/client work retires before shared-module unloading.

The web host uses Axum HTTP/WebSockets on one owned Tokio current-thread runtime.
Hyper drives individual HTTP connections so fatal listener errors propagate to
the module owner. Connections use async tasks, with 128 total / 64 sample
admissions. Existing native sessions keep their worker threads. Native operations
run one at a time per session on a blocking pool capped at eight threads; no
blocking protocol loop occupies a worker for a connection's entire lifetime.
The async POD driver reuses existing codecs and typed backend operations.

Each root `Backend` owns a sixteen-worker RTC budget, shared by restricted/full
profiles and immutable selected contexts. Active, waiting and retiring workers
hold their slot until native destruction completes. The direct native GUI keeps
its separate two-worker budget. Initial read-only session verification and the
first native Status wait for the existing shared operation admission. Each keeps
its original 30-second deadline, including waiting; detach cancels an unsent
verification or Status. Mutation admission still rejects busy before sending
and never queues or retries a mutation. A full budget rejects the
attachment explicitly; the WebSocket adapter sends a bounded Policy close reason
which the browser displays without asserting a verified session.

HTTP headers retain their two-second deadline and bounded header count/buffer;
HTTP socket write stalls retain their 200 ms timeout. The bridge opens static
assets in nonblocking mode, validates the open descriptor, and streams regular
files up to 64 MiB in 64 KiB chunks. After an upgrade, ordinary WebSocket
writes have a two-second deadline. Sample writes use the deadline already set
by sample admission and shared with acknowledgement.
Ordinary HTTP responses close their connection; WebSocket upgrades preserve
the required Upgrade headers and retain admission until session retirement.

Shutdown stops admission, cancels connections and drains accepted upgrades.
Native operation/destructor jobs finish before the runtime thread joins.
Selected backend destruction also runs off the network loop, including failed
HTTP/upgrade and canceled-selection paths; its connection admission stays held
until cleanup finishes. Runtime shutdown never uses a timeout that detaches
blocking work. The synchronous `Service::serve`/`BinaryTransport` entry remains
available for existing POD consumers and regression fixtures.

Portable schemas/DTOs remain in `pipewireao-gui`; shared native adapter source
also serves the direct native GUI. This package owns no egui application/window.
The workspace uses one lockfile. The [repository build and test commands](../../README.md#build-and-test)
cover native fixtures, module option tests and the external typed-consumer tests.
