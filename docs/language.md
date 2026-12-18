# GUI language and binding boundaries

The operator interface uses PipeWire names only for actual PipeWire concepts.
Scientific products and RTC request outcomes retain their owners' terminology.
This vocabulary does not select an AO observation or remote control protocol.

Generic settings use each publisher's display name, description and groups to
distinguish command limits, clipping feedback and supervision. The GUI preserves
the advertised property keys and permissions. Read-only Boolean properties show
**Yes** or **No** with read-only hover help. Unknown or unavailable values
show a dash with the observation state.
Writable Boolean properties retain the existing engineering-access checkbox.

## Operator text

Use sentence case for headings, field names and categorical values in the
desktop GUI, browser and TUI. Keep acronyms such as RTC, CPU, CUDA and RMS
uppercase. Preserve scientific symbols, units, instrument names, profile IDs
and operator-defined titles. Show the same outcome in session activity and
request history. A request can fail before submission, be rejected by the
owner, or fail after acceptance. Report each outcome separately.

Use **Configuration**, **Calibration** and **Contract** for the standard digest
rows. Show SHA-256 values as `sha256:` followed by all 64 lowercase hex digits.
Keep the algorithm with the value so it survives copying. Wrap long terminal
values and keep the complete value available through **Copy value** in the GUI.
Preserve named identities, invalid input, raw property keys and identifiers
that embed a digest in a larger string. Apply formatting only when displaying
properties. Use the original values for verification, configuration and export.

## Identifier preflight

| Identifier / label | Meaning and non-meanings | Authority / layer | Rejected alternative |
| --- | --- | --- | --- |
| File inspection | Format-independent title for the local array viewer; currently supports FITS. Stored panel identity remains `FitsInspection` for workspace compatibility. | User-selected GUI terminology; format-specific decoder names remain accurate | FITS inspection as the permanent panel title |
| `SourceBinding.node_name` / Node name | Exact `node.name` criterion; not a stable RTC identity | PipeWire identifying properties; adopted external boundary in GUI configuration | Agent, provider, target |
| `SourceBinding.media_name` / Media name | Exact `media.name` criterion; not `port.name` or acquired sample identity | PipeWire identifying properties; adopted external boundary in GUI configuration | Sample, port |
| `PreviewBinding.component`, `product` / Component, Product | GUI-only declarations naming the illustrative component and product; no native resolution or owner-published scientific identity | GUI-owned component-panel design and explicit preview scope | Applying PipeWire node/port names to unpublished AO products |
| `ShapeBasis` | Mathematical interface for composing sampled owner modes and analytically sampled engineering shapes as additive offsets | GUI shape-control implementation boundary; not calibration, influence data, or command-order authority | GUI-generated scientific basis |
| `SpatialSinusoidalSpecification` | AOC declaration of actuator positions and spatial frequencies; the owner exporter selects normalized coordinates and allowed integer pairs | Owner-declared analytic engineering-shape contract | Treating a sampled Fourier row bank as the analytic declaration |
| `positions` | Float32, dimensionless x/y source-axis coordinates in [-0.5, 0.5], listed in exact command order | `SpatialSinusoidalSpecification` | Inferring coordinate registration or reordering by actuator layout |
| `frequencies` | Ordered set of supported integer `(x, y)` spatial-frequency pairs | `SpatialSinusoidalSpecification`; GUI selection choices | Inventing continuous frequencies or unsupported pairs |
| `Basis`, `bases`, `BasisDefinition`, `definition` | Owner-published scientific modal basis, coefficient metadata and tagged mathematical definition; not GUI presentation or calibration inference | Native instrument schema 2; [native client](NATIVE_RTC_CLIENT.md#instrument-definitions) | Family-specific native widget protocols, YAML mode matrices |
| `Basis.id`, `name`, `units`, `coefficient_limit`, `normalization` | Stable owner basis identity, scientific name, mirror coefficient units, positive editing bound, and sample normalization | Native instrument schema 2; domain/protocol fields | YAML units, GUI-defined normalization, global coefficient limit |
| `BasisDefinition::Zernike`, `Fourier`, `Sampled` / `kind` | Explicit analytic Zernike, spatial Fourier or supplied dimensionless command-row definition | Native instrument schema 2; mathematical/publication boundary | Mode family tags or instrument-specific shape logic |
| `artifact_sha256` | Lowercase SHA-256 identifying the owner artifact from which sampled rows were obtained; not a checksum recomputed from reserialized rows | Native instrument schema 2; artifact provenance | GUI opening calibration files |
| `modal_controls`, `ModalControls`, `ModalBasisPresentation`, `label`, `collapsed` | GUI-only selection, order, optional label and initial collapse state by exact published basis id | Operator-view instrument binding; GUI presentation | YAML physical samples, units or normalization |
| `ZernikeControlBinding` | Definition payload with normalized source-grid positions and explicit radial/azimuthal mode definitions; GUI prepares unit-peak samples | Native instrument schema 2 | YAML scientific geometry |
| `ZernikeMode.n`, `ZernikeMode.m` | Radial order `n` and signed azimuthal order `m`; positive `m` uses cosine and negative `m` uses sine | AOC-compatible engineering-shape convention; explicit owner mode order | Calling the emitted sequence Noll order |
| `NodePropertiesView` / `node_properties` | Read-only exact-node info properties and observed scalar Props; source snapshot fields are last acknowledged | GUI component-panel contract and existing PipeWire snapshot boundary | Component status, continuous telemetry, inferred lifecycle |
| `ComponentStatusView` / `component_status` | Configured component-status placeholder, with live projection unimplemented | GUI-owned closed view registry and component-panel design; not an RTC contract | Agent status, target node, inferred runner state |
| `PropInfoSnapshot.display_name` | Adapter-projected display label only; the advertised `name` and property `key` remain exact for writes and diagnostics | Native SPA projection; generic controls consume optional presentation metadata | Removing device prefixes in generic panels or changing native property identity |
| Instrument definition / `instrument` | Scientific owner metadata published by the exact verified RTC endpoint; a view or overlay value selects its component key | Public session instrument schema and [native client](NATIVE_RTC_CLIENT.md#instrument-definitions) | GUI-owned calibration, geometry inferred from actuator count, persisted scientific definitions |
| Snapshot revision | Adapter-local display cache token, not acquisition sequence or RTC frame identity | Client sample snapshot contract | Sample revision, frame number |
| View type | Closed GUI semantic kind, not a discovered device type | Operator-view schema | Kind as an unexplained operator label |
| Viewport | Full image, query region or custom pan/zoom rectangle | Shared pixel viewer's viewport contract | View, section |
| Colour scale | Display black/white levels selected by an upper percentile; not magnification or calibration | Existing symmetric finite-value percentile calculation | Scale without qualification |
| Colormap | Scalar-to-colour mapping | Shared pixel viewer's colormap contract | Colour without qualification |
| Offset | Existing additive `engineering_offset` product, not a calibrated Flat | Component-panel design and operator-selected label | Engineering offset in short labels, Flat |
| Configured sources | Shared Details tree for the selected panel's native source criteria and GUI-only preview product declarations; not an established live connection | GUI-owned configuration and component-panel design | Separate Configured source and Preview declarations trees |
| Preview data | Provenance badge for fixture-only component/product entries; not an owner-published PipeWire source | Repository fixture boundary | Preview declarations as an operator task name |

PipeWire sources: [object model](https://docs.pipewire.org/page_objects_design.html),
[identifying properties](https://docs.pipewire.org/page_man_pipewire-props_7.html#identifying-properties)
and [property keys](https://docs.pipewire.org/group__pw__keys.html).

## Configuration and Details

Operator-view schema 11 separates native source selectors from preview
declarations. Pixel `source` tables contain `node_name` and `media_name`.
The semantic view kind selects `Video/Source` or `Data/Source`; matching remains
exact and must be unique. Native property values are bounded text, not logical
identifiers: human-readable media names may contain spaces and Unicode.

WFS overlays and DM layout/value tables contain `component` and `product`.
They document GUI preview declarations only. They neither select the generated
fixture's numerical content nor establish a native subscription, scientific
registration or cross-sample association. Details presents all relevant roles
under Configured sources. Native pixel criteria appear under Pixels; fixture-only
roles carry a Preview data badge with their limits in hover help. The shared
heading does not imply that DM or WFS layers have native source bindings.
Each panel shows only its relevant
roles; the complete configuration remains available to navigator search.

The `component_status` kind retains the unavailable status surface without
inventing a component-to-RTC or component-to-PipeWire mapping. Actual RTC
session status belongs to the existing RTC session panel and Version 1 endpoint.

GUI workspace schema 8 stores the current typed presentation records. Workspace
schema 7 is historical. Earlier operator-view/workspace versions are rejected
without migration or aliases; schema-10 operator-view files must be regenerated
for schema 11.
Public PipeWireAO/RTC schemas, scientific quantities, generic PropInfo/Props
controls and native sample handling are unchanged. All configured Details
fields use the shared grid and normal body font.

## Panel states and formatting

Use **Awaiting data** when the sources are present and the display is waiting
for a usable sample. Use **Data unavailable** when no source is available to the
panel. Draw the message once. In the TUI, add **Geometry only** when a WFS panel
can show the instrument layout while its measurements are missing. The configured
panel title and Metadata identify the product and source.
An available sample needs no additional Live or observation-established label.
Keep stale data, incompatible data, connection failures and control outcomes
distinct and visible where relevant. Use neutral text for missing data on an
empty canvas. Use the theme warning colour for **Data stale** while retaining
the last sample. The terminal uses yellow for the same warning. Keep detailed
validation failures in Settings and omit duplicate source availability notices.
These presentation rules do not rename
native observation states or change scientific admission.

| Identifier / label | Meaning | Authority / scope |
| --- | --- | --- |
| `AWAITING_DATA` / Awaiting data | The sources are present and no usable sample is ready | Shared panel presentation |
| `DATA_UNAVAILABLE` / Data unavailable | No source is available for the display | Shared panel presentation |
| `DATA_AVAILABLE` / Data available | Presentation status for admitted owned data; healthy header text is omitted | Existing sample availability; private GUI presentation |
| `DATA_STALE` / Data stale | Existing observation is stale | Existing `ObservationState::Stale`; shared panel presentation |
| `DATA_INCOMPATIBLE` / Incompatible data | Scientific sample validation failed | Existing scientific validation; private GUI presentation |
| `paint_data_status` | Shared empty-canvas background and centered body text; caller owns geometry | Existing panel layout/rendering boundary |

Use normal body text and the shared Settings table for session counts and
metadata. DM footers show numeric readouts, without derived actuator utilization
or role, health and clipping status lines. Use RMS² for the squared RMS; reserve
power for an explicitly defined device or owner measurement. Missing values use **—** and retain the
same geometry. Red actuator rings show published clipping events with attack,
hold and fade; absence of a ring does not establish device health or known
clipping feedback. Role, health and clipping details remain in actuator hovers;
labels and categorical values use sentence case. The complete symbol key and
gesture help belong under **?**, with one help renderer per panel.

Scientific readout hovers use one 12-point monospace font for the title,
labels and values. The title uses a stronger color. The rows use fixed columns. Pixel hover is titled
**Pixel**, with separate **Grid** `(column, row)` and **Value** rows. Numeric
values reserve a leading blank or minus-sign slot so following digits stay
aligned. Floating values use five decimal places, switching to scientific
notation at magnitudes ≥ 1,000,000 or nonzero magnitudes below 0.00001; raw
integer pixels use integer formatting without fractional digits. Non-finite
values remain visible. The popup width and value column do not depend on signs,
lengths or exponents. Missing measurements retain their rows with **—**. SHWFS subaperture
hover adds slope X, slope Y, flux and validity rows. Use `px` for pixel measurements across instruments, including image dimensions,
centroid displacement and compound units such as `electrons/px`. Use `ADU` for
the signal in detector counts. Its summary hover states
that mean flux and RMS use valid subapertures. Keep original units in source
configuration and exports. DM actuator hovers use the
same numeric rows, while clipping warnings retain their colour and values.
