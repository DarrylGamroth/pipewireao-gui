# Image and deformable-mirror FITS export

Use **Settings → Export → Export FITS…** on a displayed image or DM panel.
Both GUIs use the same target-neutral encoder. Native opens a save dialog;
the browser requests a Blob download without requiring clipboard or filesystem
APIs. The browser status says “Download requested”; browser policy or a cancelled
download can still prevent a file from being saved.

The click freezes an owned sample before destination selection or encoding.
Streaming updates cannot replace its values or source metadata. Export never
requests acquisition, enables RTC updates or submits a mirror command.

The browser starts a worker for each export. It transfers up to 4 MiB of the
frozen source each time the worker requests more. The worker writes FITS bytes
in chunks of up to 1 MiB and combines those parts into a single Blob for
download. Row-major images can be encoded as they arrive. Column-major images
require the complete source in the worker to reorder their axes. The worker
terminates on completion, failure or timeout. The desktop writes the same
encoded chunks to a temporary file beside the destination and publishes the
file after the write succeeds.

| HDU | Meaning |
| --- | --- |
| Primary | Source pixels or command-indexed DM values, without colormap, smoothing, query-region cropping or piston removal. |
| `GEOMETRY` | Available DM geometry in command order. `INDEX` is zero-based; native grid positions preserve the layout's one-based coordinates, recorded as `layout.grid_index_base` in properties. Owner pupil coordinates retain normalized-pupil units. Missing geometry is not replaced by a guessed mirror boundary. |
| `DISPLAYED` | Optional DM vector when Remove piston is selected. Labelled `PISTONRM`; it never replaces primary source values. |
| `PROPERTIES` | One-row binary table, byte column `JSON_UTF8`, containing a UTF-8 JSON document. It retains source dtype/layout/shape, source identity, publication Header, separate acquisition identity and available complete owned metadata records, plus relevant presentation and geometry facts. |

Full-width identifiers are decimal strings in JSON, not floating-point numbers.
Opaque optional metadata payloads remain byte arrays. Source publication counters
are never substituted for physical acquisition identity. This export does not
add an acquisition record format or alter the shared native/Julia/Rust contract.
The properties describe the owned sample; they are not a complete dump of all
ambient node, session or instrument state. `source_node_at_export` separately
records the source name and available validated channel/plane descriptions,
using the existing resolver and an exact current generation/object/serial match.
It describes export-time context, not a buffer acquisition fact. Missing or
unusable descriptions remain unknown; they are not guessed.

Observed DM products, GUI engineering-offset drafts and previews have distinct
`origin` labels. Drafts place any observed source metadata under
`observed_reference`; it is not presented as a publication of the draft.
File inspection exports the selected **decoded F64 plane**, with original HDU
metadata in `properties.dataset`. This includes the ordered source header cards
collected by the reader, including repeated keywords. The `axis_order` list
contains one-based physical FITS axis numbers in display order.
`selected_coordinates` gives the zero-based indices on the axes after the first
two. Named ndarray planes preserve their source scalar bytes and record the
source shape, storage layout, selected plane index and available plane units.

FITS `NAXIS1` corresponds to the last logical ndarray axis. Column-major input
is reordered without changing scalar representations. Unsigned integer images
use FITS scaling conventions; signed bytes are stored exactly in signed 16-bit
images, and Bool8 uses unsigned bytes. Original dtype remains in properties.
Float32/Float64 values, including non-finite values and signed zero, are retained.
128-bit integer and unsupported storage types fail explicitly rather than being
rounded through Float64.

Available units are retained exactly in UTF-8 properties. Printable ASCII unit
labels also appear in `BUNIT`, spelling the SI micro symbols μ/µ as `u` without
changing numerical values. Other non-ASCII unit labels remain in properties.

The source and encoded primary payload are each limited to 128 MiB. A
4096 × 4096 file-inspection plane reaches this limit at F64. Metadata is
limited to 4 MiB and the complete padded file to 192 MiB. The file reader
accepts inputs up to 512 MiB and decodes up to 256 MiB per selected image HDU.
Live observation has its own transport limits.

Application clipboard buttons share a host capability check. The browser
disables them in insecure contexts or without a clipboard API and provides a
reason on hover. Native retains its existing eframe clipboard integration.

## Header summaries with metadata 4.0.0

Both hosts use typed owned timing copied through the shared native Rust accessors.
The metadata remains exact in `PROPERTIES`; no header mapping reads display labels
or decodes native payload bytes. Useful primary cards are:

| Cards | Meaning |
| --- | --- |
| `CREATOR`, `DATE` | GUI version and UTC time at which the owned export request was frozen, before destination selection. |
| `SRCNAME`, `PRODUCT`, `VIEWID`, `LAYOUT` | Available source and product/layout names. Long or non-ASCII labels remain complete in `PROPERTIES` instead of being truncated into FITS cards. |
| `PUBSEQ`, `PUBPTS` | Publication Header sequence and presentation timestamp in nanoseconds, as exact decimal strings. |
| `ACQDOM`, `ACQGEN`, `ACQSEQ` | Separate acquisition domain (hex), generation and sequence; integer values are exact decimal strings. |
| `EXPCLK`, `EXPSTNS`, `EXPDURNS` | Explicit exposure clock, signed start and unsigned duration in exact nanoseconds. Missing start and missing duration remain separate. |
| `EXPTIME` | Explicit exposure duration in seconds for conventional FITS readers; `EXPDURNS` retains precision beyond floating-point limits. |
| `DATE-BEG`, `TIMESYS` | Calendar exposure start and UTC scale, only for an explicit REALTIME/POSIX exposure start. No TAI conversion or synchronization claim is inferred. |
| `REFCLK`, `REFNS`, `REFDUR` | Sample-associated reference clock, timestamp and optional duration. Reference duration never substitutes for exposure duration. |

Publication PTS, reference time, exposure start and export time are independent.
A default RTC reference timestamp therefore does not manufacture `DATE-BEG` or
`EXPTIME`. MONOTONIC, MODEL and TAI clocks remain labelled exact values without a
calendar conversion. Native 4.0 no longer supplies the former uncertainty/mapping
records; none are fabricated. Optical chopping and electrical trigger remain
separate owned facts in `PROPERTIES`.
