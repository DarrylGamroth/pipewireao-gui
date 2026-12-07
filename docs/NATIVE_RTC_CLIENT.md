# Native RTC session attachment

The desktop and bridge use the same native session client. The
[RTC repository](https://github.com/DarrylGamroth/pipewireao-rtc) owns the
session discovery, request, completion and readback contracts.

## Listing, selection and controls

A discovery entry describes a candidate. Before submitting a write, the GUI
verifies the exact session on its native endpoint. Choosing a lifecycle or loop
action, applying a mirror edit, or submitting a staged transaction authorizes
that operation in the desktop and terminal clients. Attaching, editing a draft,
and background polling do not authorize writes. A deferred action expires on
loss of verification. Connection generations prevent cached node IDs and replies
from being rebound to a replacement session. Timeout and disconnect preserve
unknown mutation outcomes. Completion and readback are correlated to the
original request and session.

Optional management operations use the RTC-owned local endpoint. They do not
grant authority to edit the PipeWire graph.

## Instrument definitions

A verified RTC can publish an instrument definition. Configured panels select
components from that definition by key. Mirror shape controls use the
published actuator positions, command units, limits and basis definitions.
Image overlays use advertised sensor and region definitions. Display settings
belong to the panel and are stored independently of owner metadata.

## Scientific artifact loading

An artifact must match the declared target schema, dimensions, layout and
units before the adapter can stage it for the owner. Browser handles refer to
opaque prepared artifacts. Native files and their lifetimes stay on the host.
The RTC decides whether an admitted update applies.

See the [client interface](CLIENT_INTERFACE.md) for event and request
ownership and the [bridge guide](BRIDGE_IMPLEMENTATION.md) for transport
limits.
