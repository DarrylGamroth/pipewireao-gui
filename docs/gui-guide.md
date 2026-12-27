# GUI reference

Copy an example from [config/](../config/) and use source selectors advertised by your graph.

## Terminal client

The Ratatui prototype attaches to a local RTC and shows its status, the
PipeWire nodes and ports, and the Event log.

```sh
cargo run --locked -p pipewireao-tui
```

The TUI opens on **RTC → Session**. Open **Connection** with F4 to
select a session. Click **Attach** or press Enter on the selected row.
Press `r` to discover sessions again, `C` to reconnect, `d` to disconnect,
or Esc to return to the panels. Use `f` in Session to refresh RTC status.
The **Graph** page shows PipeWire nodes and ports for troubleshooting.

With a view configuration that declares correction loops, **Session** shows
the loop state once the attached RTC is verified and running. Click **Open**
or **Close** in any visible Session tile. For keyboard control, focus Session,
select a loop with the left and right arrows, then press `o` to open it or
`l` to close it. The state updates after readback from the RTC.
In **Fault**, graph polling pauses and loop controls are unavailable.
Press `f` to refresh the owner status after recovery.

When **Reconcile** is available, press `v` to check the held reference.
When **Release hold** is available, press `u` to select it and then Enter
to release the hold. Press Esc to cancel. You can also click **Release hold**
directly.

To inspect live deformable mirrors, pass the same view configuration you use
in the GUI after `-- --view-config`. Open a mirror panel from **Workspace** or
press `m` to open **Mirrors**.

Press `F1` anywhere for the current keyboard shortcuts. Press Esc or `F1` to
return. Tab and Shift+Tab move focus through Workspace, the visible panels,
and the focused panel's open Settings. Use the arrow keys to move within a
pane, Home or End to jump to either end of a list, and Enter to activate the
selection.

Press `z` or click **Maximize** to give the active panel the full work area.
Press `z` again, click **Restore**, or press Esc in the panel to return to
the grid. The saved layout stays intact. Use `s` to bring up Settings
while maximized. Open charts keep collecting by default while another panel
is maximized. Turn off **Keep history in background** for a chart to pause
collection while it is off screen.

The **Workspace** shows the configured panels with their authored groups.
Press `h` or click **Workspace** to show or hide it. Press `F2` to move
directly between Workspace and the panel. Use `/` to search panel
names and bindings, Enter to accept the search, and Enter again to open
the selected panel. Press Space on any panel row or click its checkbox to
show or hide it. `[x]` includes a panel in the layout, even on another page.
`[ ]` hides it. On a narrow terminal, Workspace overlays the grid, and Esc
returns to the panels.

The TUI divides the layout into pages in panel order. Click **Per page**
or press F5 to cycle through Auto, 1, 2, 4 and 6 panels. Auto fits as many
panels as the terminal allows. A smaller terminal can show fewer than the
chosen limit. The limit applies to the current run. Nine panels at four per
page give pages of four, four and one. Use `<` and `>` or click the arrows
around **Page 1/3** to move
between pages. Moving past either end wraps around. Enter on a Workspace
row jumps to that panel. Resizing keeps the focused panel on screen and
recalculates the pages. Save Workspace keeps the whole layout. Only the
current page requests images and mirror maps. Open charts on other pages
follow the same background history setting as maximized panels.

Use [Arrange and save layouts](#arrange-and-save-layouts) to place panels
and keep an arrangement for the next launch.

Open a mirror product in Workspace, then click an actuator to see its value. Products for the
same mirror share the selected actuator, including Shape control. Repeated clicks
cycle between the two actuators when they share a terminal cell. The wheel
moves the selection in the list or map under the pointer. You can also use
left and right to switch products and up and down to inspect actuators in
command order. The colour bar sits beside the map when there is space and
moves above it in a narrow pane. The panel shows the selected actuator value,
minimum, maximum, and RMS in the same metric display unit. A 0.0000008 m OPD excursion can read 0.8 µm OPD. Range edits use the displayed unit and save in the original unit. The colour scale uses published
mirror limits when available and otherwise follows the observed values.
On live maps, **Range** lights the interval between **Minimum** and
**Maximum**. The centre mark is zero. Negative values are to the left or
below it. From zero toward either limit, the colours follow the same
blue, green, yellow and orange scale as RMS.
The meters use the largest absolute actuator limit published for the
mirror, even when the map uses **Auto** or **Custom**. Without published
limits, the meters use the map scale. **RMS** starts at zero and uses the
positive limit. The numbers still show values outside the scale. Actuator and clipping counts stay numeric. Shape drafts show the
values directly.
On **Demanded**, clipping highlights build up, hold and fade with the same
timing as in the graphical viewer. The readout shows the selected actuator's
correction role and current clipping side when matching feedback is available.
Click **Correction roles** or press `v` to colour the map by role.

To compare mirror products, check the rows for **Shape control** and the
other products in Workspace. Click a panel to give it keyboard focus.
Press `s` or click **Settings** to toggle the pane. It opens beside the maps when there is room
and below them on a narrow terminal.

Use up and down to select a setting, and left and right to collapse or expand
a section. Press `/` to search the tree and `[` or `]` to change panels.
Under **Display**, Enter toggles **Remove piston**, **Remove tip/tilt**, or
**Correction roles** for the focused map. **Map scale** uses whole-number
magnification in **Fit** or keeps a compact map at **1×**. Under **Colour
scale**, Enter on **Range** lists **Auto**, **Mirror limits** when
available, and **Custom**. Select **Display limit** to enter a custom limit. These settings
affect only the display and are kept separately for each DM panel.

In **Shape contributions**, the GUI and TUI show the unit once for each modal
basis. For example, under **Zernike (nm OPD)**, entering `10` for **Tip** means
10 nm of OPD. Fourier labels **Amplitude** separately because its other controls
specify cycles and phase. With zero amplitude, changing cycles or phase alone
leaves the mirror unchanged. The editor uses the current offset as its baseline.
It cannot recover another client’s individual contributions from the actuator values.

Open **Metadata** for the latest observed sample. Shape control shows
**Observed offset** metadata from RTC readback. **Details** shows the
configured node and media names, including when sample data is unavailable.

Enter opens a numeric editor with its current value selected. Type to replace
it or use Left, Right, Home, End, Backspace and Delete to edit it in place.
These editing keys also work in searches, transaction values and file paths.
Press Enter to apply a value or filter the Settings tree when searching.
Esc cancels text entry or closes Settings. For shape edits, the pane confirms
the change after both the RTC reply and the observed offset.

Press `t` or select **Measurements** to plot configured time series and X–Y
measurements. Classic opens **Wavefront RMS** and **WFS mean slopes · X–Y**
by default. Choose plots in Workspace or use the arrow keys in Measurements
to select a plot and Enter to show or hide it.
Press `s` to open **Settings** for the selected chart. Use `/` to search,
then Enter to edit or apply a setting.

To plot another measurement, connect to PipeWire and choose **Add** (`+`)
in Workspace. In the TUI, press `F2` and then `+`. Choose **Time series**,
**X–Y** or **Analysis**, then select a source. Type part of the media or node
name to filter the list. The full binding appears on hover in the GUI and
below the highlighted row in the TUI. Use **Back** in the GUI or `Esc` in
the TUI to choose another chart type. Shortcuts for the selected panel
appear first in **Add** and open directly.

Select an actuator or a subaperture before opening **Add** to see
shortcuts for its available measurements. A mirror offers demanded and
applied values. **Compare demanded and applied** opens two histories with
linked cursors. Each history retains its own samples. A Shack–Hartmann
sensor offers flux and slopes for the selected subaperture, including an
X–Y trajectory. Mean flux and slope RMS require the sensor summary source.
A chart keeps the selection it started with when you move to another cell.

Select a chart in Workspace and press `F3` to rename it. You can also use
**Chart name** in Settings or right-click the GUI row. Clear the name to
restore the automatic title. Copies have their own names. Use **Save
Workspace** to keep them across launches.

Mirror titles use the configured role or the instrument layout name for
a generic DM. Cameras retain the configured sensor role. Check **Details**
for manufacturer, model and device serial when the observed source publishes
them. A queue may expose only the stream identity. A PipeWire object number
does not identify a physical device.

Choose channels in **Settings**. For example, on Classic, filter for
`wfs-summary`, open a time series and select **Mean valid flux** under
**Channels**. For a trajectory, open an X–Y chart and choose X and Y
under **X/Y axes**. Sources without channel descriptions use element
indices. The source must provide enough elements for the selected axes.

Choosing a chart from **Add** gives it an independent source and history. Use
**Another view** on a configured chart to share its source. Save Workspace
to retain chart definitions, display settings and layout locally. On reconnect
a chart can recover only the samples still available from its host. Use
**−** or the TUI Delete key on a runtime chart to remove it. These actions
leave the instrument configuration and RTC controls unchanged.

### Connect an analysis panel

Select a live chart and choose its **Analysis** entry in Workspace → Add.
The new panel follows the same live source and starts with the enabled
channels, time window and processing settings of the selected chart. Choose
the matching **Time series** entry to plot the processed channels. You
can also start from any compatible live array in Add. Each output keeps its
own settings. Editing the original later leaves existing outputs unchanged.

For example, select **Wavefront RMS**, add its Analysis panel and keep both
open. The table shows the observed count, mean, population standard
deviation σ, RMS, minimum and maximum over the visible interval. In a narrow
GUI panel the metrics run down the left. A narrow terminal lists each
channel vertically. All values use the channel
units. Statistics count actual samples equally, even across missing intervals.

In **Settings → Signal processing**, choose **Raw**, **Smoothed**, **Mean
absolute value** or **Residual RMS**, or select two successive operations.
Each stage processes each channel separately. Moving operations use the
latest 2–256 observed samples, including the current one. During startup
they use the samples available. **Residual RMS** subtracts the moving mean
then takes the moving RMS of those residuals. It differs from σ computed
over the entire displayed window. Changing the operations rebuilds the
output from available history. Save Workspace to reuse the settings.

Moving statistics use the portable FilterGraph algorithms with Float32
inputs in the desktop GUI, browser and TUI. The table uses Float64
accumulation. This processing runs locally and has no control path to the
RTC. For full-rate spectra use the separately published analysis products.

Open **Inspect** at the upper right of a GUI plot or table, or in the TUI settings.
Set **Seconds before latest** to inspect the nearest sample. Enable **Link
cursor by source timestamp** on the charts you want to compare. Choose
sources that use the same clock. The GUI also shares the time under the
pointer in a time plot. Each chart snaps to an actual sample and leaves
the cursor absent outside its retained interval.

Use **Export window CSV** in the GUI or enter a new **CSV path** in the
TUI. The file contains source timestamps in nanoseconds, elapsed seconds
and the selected channels in source units. Pause history to hold a window
steady. The TUI leaves existing files untouched.

Ordinary charts, mirror maps and image panels flag stale data after five
seconds without sample progress. Spectrum displays keep their own timing
rules. In the TUI, plain two-dimensional scalar arrays such as Classic’s
focal-plane and residual images share detector zoom, palette and range
controls. Views that require named planes, schemas or special overlays
still need dedicated support.

A `▾` marks a list of choices. Click the setting or press Enter or Right
to open it. For **Ndarray source**, the list includes the configured source
and available node and media names. A check mark identifies the current
choice. Type to filter, use Up and Down or the wheel to highlight a row,
and press Enter or click the row to apply. Page Up and Page Down move by
a page. Home and End jump to the first and last match. Esc or a click
outside the list cancels the selection.

**Keep history in background** is on by default for new time and X–Y
charts. It keeps open charts collecting on inactive tabs, on other pages
and behind maximized panels. Saved workspaces retain their settings.
**Record when hidden** also keeps a chart collecting when its Workspace
box is unchecked. It is off by default. **Pause history** holds
the display. A pause, flagged discontinuity or missing sequence breaks
the trace and resets moving operations. A source clock regression or
new acquisition epoch starts a new history.

The fixed-width history readout shows the observed span to the nearest
millisecond, the requested span and the number of gaps. The span includes gaps. Hover over the readout or check **History**
in Settings for the number of samples observed, the number of missing source
sequence numbers and the longest consecutive skip in that window. For example,
sequences 10, 14 and 16 have two gaps and four missing numbers. The longest
skip is three. A pause or a source flag can break the trace even when no
numbers are missing. Paused intervals are excluded from skip counts.
The TUI also shows a gap count beside the sample count when space permits.

For identified samples the details count skipped acquisition numbers
separately from missing source sequence numbers. Repeated or reversed
acquisition numbers also break the trace and reset moving operations.
The counters can overlap. They describe the observations available to
the chart and cannot establish where loss occurred. A CSV for an
identified source includes the source sequence, acquisition domain,
generation, acquisition sequence and a gap flag before the values.
Legacy history leaves unknown acquisition fields empty.

With the usual 2,048-frame setting the chart
sizes its buffer to the window and model period, up to 65,536 frames, or
uses 8,192 frames when the period is unknown. Other configured limits are
preserved. For example, a ten-second window at 500 Hz needs 5,001 samples
including both endpoints.

A new panel can use recent scalar or small vector samples already observed
by this client. Each chart selects its own time window from a shared raw
history. Moving operations use earlier samples when available to warm
their windows. A browser can also receive history retained by its bridge.
Use the [bridge recorder](BRIDGE_IMPLEMENTATION.md#chart-history) to start
collecting configured chart sources before a browser joins. A fresh native
process starts collecting on first demand. No buffer can reconstruct
unobserved samples.

X–Y plots mark the latest sample in red. The blue trail fades with sample
age across the retained time window. The GUI uses transparency and the TUI
dims the colour. In **Settings → History**, **Persistence (%)** sets the
minimum trail intensity. At 0% the oldest strokes fade away. The default
30% keeps a faint trail and 100% makes all strokes equally bright.
Pausing history freezes the trail. Shorten **Time window**
to focus on more recent motion. Turning off **Autoscale** uses the fixed
limits for the selected source and axis pair, if available. Otherwise it fits
the visible samples, or waits for the first sample if the history is empty.
You can also enter limits before a sample arrives. Hiding a plot releases
its demand unless **Record when hidden** is enabled.

Press `w` or select **WFS** to inspect the configured wavefront sensors.
For a Shack–Hartmann sensor with native products, start on **Detector** and
press `+` twice to open **Flux** and **Slopes** alongside it. In **Settings**
(`s`), open **Display** to choose a mode.
When a matching sensor summary is available, **Detector** shows mean flux
⟨F⟩ and three slope readings, xᵣₘₛ, yᵣₘₛ and ‖s‖ᵣₘₛ. All three RMS bars
share one scale. The numbers show the latest sample. The bars rise with a
50 ms attack and fade over 600 ms. Blue through orange indicates the
position in the range. These colours carry no alarm state.

Detector and mirror meters sit beside the image if there is space. Compact
panels use horizontal bars beside the numbers. Press `z` to maximize a panel
if the values alone fill the available width.

**Detector** keeps the brightest pixel in each bin, with two colour samples
per terminal cell. In **Settings**, use **Colormap** to choose a palette and
**Colour scale** to choose Linear, Log, Symmetric log, ASINH or Power.
Use **Range** to choose how the limits follow the image. **Hold** keeps
the first frame’s limits by default. **Auto** updates them for each new
frame. Edit **Black** and **White** for a **Custom** range in detector units,
or choose **Symmetric** to enter one positive limit around zero.
For a raw detector, choose [the detector range](#image-and-flux-ranges)
to see how close the brightest pixels are to digital saturation.
**Reset levels** measures the limits again. Each view keeps its own colour settings.

Use `=` and `-` to zoom in and out around the selected subaperture, or `0`
to fit the whole detector. You can also click **Zoom +**, **Zoom -** or
**Fit**. Changing the selected subaperture moves the zoomed region without
rescaling its colours. The zoom is temporary. Use `+` to add a view.

In **Flux**, press `s` and use **Colormap** and **Colour scale** to adjust
the subaperture map and its bar together. Each copy starts with blue–cyan
and a linear scale unless it inherits another view’s choices. Adjusting
flux leaves the detector and other views unchanged. **Normalization** can
show flux as a percentage of the median. **Reset levels** resumes automatic
scaling in the selected units. See [Image and flux ranges](#image-and-flux-ranges).

**Slopes** shows the direction of each slope with an
arrow. Read its X and Y components above the map. Red marks invalid
subapertures on the product maps and yellow marks the selection.

Click a subaperture or use the up and down arrows. All three panels and
their tables follow the same selection for that sensor. The compact readout
shows the subaperture number (starting at 1), its zero-based pixel origin
`(x, y)`, X and Y slopes, flux and validity. A dash means the measurement
is unavailable. Press `v` to switch the focused panel between **Table** and
**Map**. Press `s` for **Settings** to enter a subaperture number or choose
**Fit** or **1×** under **Map scale**.

For pyramid sensors, each **Pupil** row shows its detector origin and raw
flux in ADU per exposure. The percentage is that pupil’s share of the four-pupil
total for the same sample. A missing or zero total has no percentage.
Origins are shown as zero-based `(x, y)` pixels.
Use the up and down arrows or the mouse to scroll the rows. The left and
right arrows switch between WFS panels.

**RTC → Session** shows the session state, lifecycle and loop controls,
session ID, and current counts for owned nodes, links and discarded buffers.
Open **Connection** to choose or verify a session. PipeWire observation can
continue while RTC control is disconnected in the browser.

Open **RTC → Request history** in Workspace to inspect local requests,
their targets and outcomes. In the TUI, `i` opens this panel from Session.
Use the arrow keys to select a request and Page Up or Page Down to scroll
its details.

Open **Event log** under **Diagnostics** to inspect timestamped events and
errors. Scroll with the arrow keys, Page Up or Page Down, or the mouse wheel.
End returns to the latest entries. Use **Export log…** or `e` and enter a
destination path to save the retained history as text.

Open **RTC > Session** for **Start**, **Stop**, **Reset**, and **Refresh**.
Use Shift+S, Shift+T, Shift+R, or `f` respectively. The RTC's reported state
determines which actions are available. `F1` lists the available actions.

Press `s` in **RTC > Session** to open **Settings**. Under **Scalar
properties**, choose a graph and expand its property groups, or press `/`
to search. Enter opens the editor with the current value. For a Boolean or an
enumeration, choose a value from the list.
Enter applies the edit after the client rechecks the current RTC value. Expand
**Artifacts** to browse registrations and their graph and parameter.

Open **RTC > Transaction** to stage scalar values and artifacts. When several
graphs are available, click **Graph** or press Left or Right to open the
list. In the last row, choose **Select target**
or press `t`. Select a property or artifact target, then edit **Proposed** with
Enter. For an artifact, select a compatible catalog entry to prepare it. To
import a local FITS file, choose **Import FITS** or press `i` in the catalog.
Browse to the file and select an image HDU. Use `p` to enter a file or directory
path directly, or Esc to go back. The configuration service validates and
registers the selected HDU.

Use **+ Add** or press `a` to stage the proposal. To edit a staged value, select
its row and press Enter. Use **- Remove** or press `x` to remove the selected
staged row.

In the **Proposed** column, use Enter or click to toggle a boolean.

Use **Submit transaction** or press `u` to submit staged values. Mixed updates send the
scalar operation first, then the selected artifacts in staging order. Each
operation waits for the previous acknowledgement. The sequence stops on a
failure or unknown outcome. After acknowledgement the TUI reads back scalar
values. **Reload values** refreshes the observed column and **Discard
transaction** clears the proposed changes. Press `s` to reload values or
Delete to discard the transaction when the table has focus.

To open a single scalar edit directly with `e`, pass its graph and property
when starting the TUI.

```sh
cargo run --locked -p pipewireao-tui -- --view-config views.yaml --edit GRAPH NODE:PROPERTY
```

If the connection drops before the reply, reconnect and read the value
before deciding whether to submit another change.

## Simulator

Open the simulator source from **Workspace**. The panel uses the same declared
source in egui and the terminal. **Start**, **Stop**, **Reset** and **Refresh**
operate on the attached RTC session, including its other sources. In the TUI
use `S`, `T`, `R` and `f`. Stop the RTC before resetting. Existing verification,
write access and lifecycle rules still apply.

**Acquisition** describes the last acknowledged source snapshot. Use Refresh
to request RTC status. **Sequence** counts completed steps in the current
generation. Model time equals sequence times model period. Model rate is the
reciprocal of that period. Exposure is shown independently. **Est. progress**
reports frames per wall-clock second. **Est. real time** multiplies that
rate by the model period. Both fields show a dash until a rate is available,
after 10 seconds without updates, on pause or when the source changes.

For live progress, put one simulator and one unfiltered Wavefront RMS
time series in the same configured group. Its schema must be
`pipewireao/pupil-opd-rms-nm-f32/1` and its sample period must match the
model period. While visible, Simulator observes this stream even when
the chart is closed. The estimate uses frame sequence differences and
elapsed receipt time, so delivery delays can affect it. Sequence and
Model time still describe the last source reply. Without a matching source,
the estimate uses successive successful running replies 0.1 to 10 seconds
apart. No extra RTC queries are needed.

Expand **Source diagnostics** for control and report details. Configuration
and identity are in Settings. In the TUI scroll with the arrows or Page Up and
Page Down, and use Home and End to move between the summary and details.

For a new instrument, declare a schema 11 `node_properties` view with the
exact source control node and media names. Include `pipewireao.source-snapshot`
fields `running`, `generation` and `sequence`, and at least one `aos.simulation.*`
field in the display or settings. Keep the view ID stable for saved layouts.
The clients recognize the contract independently of the instrument name.
The full source acknowledgement supplies the progress identity and timing
metadata enables derived quantities. Sparse optical sources can still show
their published state. See the [live control proposal](simulator-controls.md)
for planned plant settings.

## Live vibration spectra

With the optional GPI2 vibration analysis running, open **Workspace → Correction**.
Choose **Residual tip/tilt PSD**, **Commanded tip/tilt PSD** or **Applied tip/tilt PSD**.
Each panel reads a spectrum computed from consecutive source samples. The browser,
desktop and terminal can refresh independently without changing the frequency axis.

In **Settings → Spectrum** choose a band in Hz. A maximum of zero follows
Nyquist. **Channels** selects X and Y. **Show peaks** marks each channel’s
strongest nonzero-frequency bin in the band. The reported frequency is the
bin centre. Band RMS is √(Σ PSD × Δf) over all bins whose centres lie in the
band, including DC when selected. Log axes omit zero coordinates. Switching
to amplitude spectral density (ASD) takes the square root for display only.
For input in m OPD the display uses nm OPD, with PSD in (nm OPD)²/Hz and
ASD in nm OPD/√Hz.

**Data stale** means the client has seen no new source sample for three
wall-clock seconds. Live curves, peaks, band RMS and CSV export return when
a complete spectrum arrives. During a restart, **Collecting** shows progress
toward the first complete window. Repeated FFT bins between hops are normal
while the source is still sending new samples.

**Freeze spectrum** holds the current display and its export. The caption
still reports **Data stale** if the live source stops. **Reset display**
resumes with the default panel settings. **Export** saves the full one-sided PSD
in the configured source units for every configured channel, including hidden
channels. In the terminal, enter a new file path under **Export → CSV path**.

**Estimator** shows the shared graph settings. The GPI2 example uses 2,048
samples at 2 kHz, a Hann window, 50% overlap and up to eight averages.
The first spectrum takes 1.024 seconds of source time and a full average takes
4.608 seconds. At 10 simulated frames per wall-clock second, allow about
3 min 25 s and 15 min 22 s respectively. A gap restarts collection on that
stream. Change the FFT length and averaging count in the analysis graph
configuration. The sample rate must match the source clock.

## Compare views of the same source

Select a panel in **Workspace** and choose **Add → Another view** to open a numbered
copy with independent display settings. The checkbox on the right is checked
when a panel is shown. Clear it to hide the panel and keep its settings.
Click **−** on a copy to delete its settings and remove it from the current
and named layouts, even when hidden.
The remaining copies are renumbered. Configured panels can only be hidden.

In the TUI, press `F2` to focus Workspace, highlight a row and press `+` to
open **Add** or `Delete` to remove a copy. From a focused panel, `+` also
opens **Add**. Use `-` on a detector to zoom out.

- **Shack–Hartmann** views share the selected subaperture. A new view
  starts on the next display in the order Detector, Flux, Slopes. Choose
  **Display** to compare two views of the same type.
- **Mirror maps** share the selected actuator. Compare the same product
  with different display settings, such as correction roles on and off.
- **Copies of configured charts** share the source. Choose different channels or time windows
  for each view. Changing the source resets the histories for the group.
- **Images and video** in the GUI can show the same frames with different
  brightness and contrast settings.

The views share the existing data stream. Control editors such as **Shape
control** stay on their original panel.

## Arrange and save layouts

Use the disk icon in the **Workspace** header to save the current layout and
local display settings. In the TUI, press `F2` then Shift+S or click **[S] Save**.
This saves your working view separately from the named layouts in Arrange.
Live RTC values, credentials and permissions are excluded.

The browser saves in local storage for the current browser profile and address.
Reopen the same address, including the protocol and port, to restore it.
A hostname, an IP address and `localhost` each have separate storage. Clearing
site data removes the saved workspace.

Open **Arrange layout…** with the grid icon in Workspace. In the TUI, focus Workspace with
`F2` and press Shift+A. Use `t` to choose a template, `+` to add a panel,
and `l` to load a layout. Type in each list to filter it. Choose **Auto grid**,
**Two columns**, **Three columns**, or **Four columns**. The terminal fits the
arrangement to the available rows and columns.

Use the arrow keys to select a slot and Space to pick up its panel. Move to
another slot and press Space again to swap them. Press Esc to cancel a pick or
close Arrange. In the TUI, `F1` opens the Arrange shortcuts and keeps the current
preview. In egui, drag a panel onto another panel to swap their slots, or click
the two panels in order. A saved main-panel and side-stack layout keeps its
original split. Add or remove panels to choose what the layout shows. **Apply layout** commits the preview.

When the instrument declares a preset, choose it in **Arrange layout…** to
preview its panels. In the TUI press `l` and select the entry marked **Preset**.
For GPI2, **Observing** pairs the pyramid detector with raw pupil flux history,
the demanded woofer map with the demanded tweeter map, and the tip/tilt X–Y
plot with Wavefront RMS. **Apply layout** switches to the preview. **Cancel**
keeps the active layout. Presets and user-saved layouts can share a name.

In the Observing layout, match each detector outline to its trace in **Raw pupil
flux** by colour. **Clipped** beside RMS counts actuators reporting an upper or
lower limit in the observed mirror feedback. The count can return to zero while
a map marker fades. To add the count to a previously saved measurement selection,
open the mirror’s **Settings → Measurements** and select **Clipped**.
For the timing of a tip/tilt excursion, open **Correction → Tip/tilt OPD
coefficient history** to plot both coefficients against simulation time.

Use **Save named layout** to keep a copy, then **Load named layout** to bring
it back into the preview. Apply the preview to change the current workspace.
The desktop and browser save the applied dock placement and keep the usual
drag and split controls. The TUI restores the last applied arrangement for
the same view configuration. Layouts refer to view and product IDs, so loading
one skips panels unavailable in the current configuration.

The desktop keeps named layouts in `layouts.json` in its application data
directory. The first save carries over names from earlier versions. If another
window is saving, the editor keeps your changes for a retry. Saving different
names in two windows preserves both. Saving the same name replaces that layout.

## Operator-view configuration

A `time_series` view with `expected_schema: pipewireao/welch-psd-f64/1`
displays a spectrum. Give each channel its zero-based input index and set
`units` to the input quantity. The panel uses the frequency grid and averaging
progress supplied by the analysis graph. Time history, X–Y axes, indicators,
named channels and sample-period overrides do not apply.

An optional `layout_preset` list defines instrument layouts. Each entry has a
unique `name`, a `template` (`auto`, `two_columns`, `three_columns`,
`four_columns`, or `main_and_sidebar`), and a nonempty `views` list of distinct configured view
IDs in reading order. A mirror ID selects its Demanded map.

Load a view file from **File > Open view configuration…** or provide
one at startup:

```sh
cargo run -- --view-config config/operator-views.example.yaml
```

To observe an Iris GenTL camera or simulated producer, use the [Iris video fixture](../scripts/README.md#iris-video).

To attach the existing pixel-calibration filter, frame assembly, and a
capacity-one ndarray queue to a running local video graph, select a source
mode negotiated as `GRAY8`, `GRAY16_LE`, or `GRAY16_BE`, enable a positive
frame rate, and restart acquisition. Then run:

```sh
julia --startup-file=no --project=scripts scripts/run_pixel_calibration_test_graph.jl
```

The Julia fixture uses `PipeWireAO.jl` directly: it discovers registry globals,
enumerates the exact capture format mirrored by the queue's
`video-queue-output` `EnumFormat`, and reads an ordinary source's active
output-port `Format`. It does not invoke `pwao-cli` or parse `pwao-dump` output,
and it refuses to construct a mismatched graph. Frame assembly
negotiates transparent complete-frame passthrough for Gigelink and the
configured row-block alternative for a row-block source. Its output feeds the
existing queue module configured as a capacity-one, lease-backed
`application/ndarray` observation boundary. The GUI observes
`calibrated-pixels-queue-output`.

The operator-view schema is owned by this GUI and accepts version 11 only. It rejects
unknown fields, unknown view kinds, duplicate stable IDs, invalid logical
bindings, and unsupported schema versions. It is separate from the active RTC
development configuration, which remains standard PipeWire relaxed SPA-JSON.
The example contains six configured views using four view kinds:

- `video_source`
- `ndarray`
- `deformable_mirror_actuator_map`
- `component_status`

The separately declared `shack_hartmann_wavefront_sensor` overlay kind contains
`id`, `layout`, `slopes`, `flux`, `validity` and optional `egui.show_quiver`.
The `pyramid_wavefront_sensor` overlay contains `id`, `regions`, `flux` and
optional `egui` region/centre display defaults.
`video_source` and `ndarray` views may reference its ID with `overlay`; other
kinds cannot. Pixel `[view.source]` tables use exact `node_name` and
`media_name` PipeWire selectors, not agent/sample identities. Shack–Hartmann,
pyramid, and DM bindings use `component` and `product` as GUI-only preview
declarations. They do not resolve native sources or establish a live sample
association. The `component_status` kind uses a GUI-only `component` placeholder;
it is not an RTC or PipeWire identity mapping. Actual RTC session status is
provided by the RTC session panel. Component-status Details has no Configured
sources entries and continues to identify the live view as unimplemented. See the [GUI language and binding
boundaries](language.md) for these distinctions. Overlay IDs are distinct
from view and group IDs. Unknown or
duplicate overlay declarations, invalid bindings and missing references fail
configuration validation. The former standalone Shack-Hartmann view kind and
all earlier operator-view schemas are rejected.

In the GUI, select the Shack–Hartmann panel and choose **Settings →
Display** to switch between **Detector**, **Flux** and **Slopes**. Choose
**Workspace → Add → Another view** to keep the current display open alongside another one.
Hover over a subaperture in any view to see its origin, slopes, flux and
validity. **Detector** also shows the pixel coordinates and intensity.
Click to select a subaperture across views of that sensor, or set its
number in **Settings**. Hover over the selection readout to inspect that
subaperture again. Moving the pointer leaves the yellow selection in place.
**Display scale** changes arrow length in Slopes without changing the
measurements. If only Flux and Slopes are visible, the client releases the
detector pixel stream.

In **Detector**, the mean flux and slope RMS meters follow the published
summary for the displayed exposure. The numbers show current values.
The bars use a 50 ms attack and a 600 ms fade. A missing measurement
clears its bar. Choose which measurements to show in **Settings**.

Tall meters sit beside the colour scale when space permits. Their labels
stay upright when they fit and turn 90° together when space is tight.
If the meters would shrink the image, the bars run horizontally inside
the measurement boxes.
Blue, green, yellow and orange show increasing fractions of the display
range. These colours have no alarm thresholds. Hover over a bar for its
value and range. **⟨F⟩** shows mean flux. For slope vector s = (x, y),
**xᵣₘₛ**, **yᵣₘₛ** and **‖s‖ᵣₘₛ** under **Slope RMS** show √⟨x²⟩, √⟨y²⟩ and
√⟨x² + y²⟩ on a shared scale. Angle brackets denote the mean over valid
subapertures. The RTC supplies all three RMS values.
Sensor and image meter ranges expand in powers of two as larger values
arrive. Image RMS and standard deviation follow
the selected image or query region. Live mirror meters follow the smoothed
readouts against the mirror’s published amplitude limits. They use the
colour bar limits only when the mirror supplies no bounds. Select both **Minimum** and **Maximum**
under **Settings → Measurements** for one **Range** bar. The lit interval
runs between the two values, even when both are positive or both are
negative. The centre mark is zero. Both halves use the RMS colour scale,
with blue at zero and orange at either limit.
Selecting just one endpoint shows the interval between zero and that value.
RMS starts at zero and uses the positive limit. Colours show position in
the range. Check **Clipped** for the number of actuators at a constraint.

In Classic, use **Slopes** to see where the current displacements occur
across the pupil. Use **WFS slope history** to follow configured components
over time or **WFS mean slopes · X–Y** to see the mean displacement. The
map reuses the same slope measurements as the detector overlay.

In **Detector**, **Layers → Subaperture flux** fills each
subaperture with its flux colour. The flux bar sits beside the detector
bar and initially spans the valid subapertures in the matched frame.
Drag vertically for brightness or horizontally for contrast. Double-click
the flux bar to restore its automatic range. With **Validity** enabled
in Detector, invalid subapertures are red.

Open **Flux colour scale** in the detector settings with the flux layer
enabled, or in a separate **Flux** view. Choose **Blue–cyan** (default)
or a catalogued colormap such as **Viridis**. The GUI and TUI both offer
Linear, Log, Symmetric log, ASINH and Power. The layout saves these choices
separately for each view.

### Focal-plane Detector layers

Select the detector under **Images** and open **Settings → Layers**.
In the terminal, press **s** and expand **Layers**. Purple crosses mark
predicted locations. Numbers mark measured centroids. **Validity** marks rejected spots with
red crosses at their predicted locations when predictions are available.
Use **Stellar center** for the fitted position and **Photometric apertures**
for the configured radius around each measured centroid.

Open the matching **analysis** panel under **Images** to see the fitted
centers and a row for each spot. The spot numbers correspond to the image.
The table shows detector coordinates, signed flux, major and minor RMS
widths in pixels and quality. SCC orders also include fringe amplitude
and phase in radians. Zero amplitude has no phase. A dash marks missing
values. Arrange the two panels side by side or keep either open on its own.

In the terminal use **←** and **→** to switch detectors and tables.
Use **↑** and **↓** to select a row. Narrow tiles show one spot at a time.
**z** maximizes the focused panel. The terminal uses a dot for spot numbers
above nine when there is only one character per marker.

To configure a camera, copy the relevant `kind: ndarray` view from the
[focal-plane example](../config/focal-plane.example.yaml). Replace the
synthetic source names, detector schema and shape `[rows, columns]` with
the instrument's values. Supply optional `predicted_xy` in measurement
order using one-based pixel centers `[column, row]` and optional
`aperture_px` in pixels. Omit any calibration you do not have.

The observer must publish the following products as separate rank-one
Float64 sources. Bind them by node and media name under `egui.focal_plane`.

| Kind | Required `spots` | Optional `registration` |
| --- | --- | --- |
| `satellite_orders` | `pipewireao/satellite-orders-f64/1` | `pipewireao/satellite-grid-f64/1` |
| `aperture_photometry` | `pipewireao/aperture-photometry-f64/1` | `pipewireao/focal-plane-registration-f64/1` |

Use groups of four orders for SCC or individual apertures for other
focal-plane images, up to 256 spots. The displayed exposure and each
product must share an acquisition domain, generation and sequence.
For paired SCC data, select the exposure carrying the result's identity.
If measurements lag, the detector image and configured predictions remain
visible. The GUI drops unmatched measurements and never waits for analysis.

**F8** opens **Local files → Satellite spots** as a terminal workspace panel.
Use **v** for cutouts and the center trail, **Space** to pause, **←** and **→**
for history and **o** to open a snapshot. **Esc** closes the focused panel.
This standalone monitor reads the observer's files independently. Opening
a panel does not start an observer.

### Image and flux ranges

Use **Settings → Colour scale → Range** for an image. For a Shack–Hartmann
flux overlay or map in the GUI, use **Flux colour scale**. In the TUI, open
**Colour scale** on the detector or flux map.

| Range | Behaviour |
| --- | --- |
| Auto | Recalculate the limits for each new frame. This is the default for flux. |
| Hold | Keep the current limits as new frames arrive. Images start here and use their first frame. |
| Custom | Enter **Black** and **White**. Editing either limit or dragging the GUI colour bar selects this mode. |
| Detector | Show zero through the inclusive ADC limit, independent of image brightness. Log requires positive values, so use another scale for this range. |
| Symmetric | Enter a positive **Limit ±** for signed data. A limit of 500 gives −500 to +500 in the source units. Log requires positive values, so it omits this choice. |

When the instrument declares a maximum, the panel counts pixels at or
above it across the full detector, even while zoomed or using **Auto**.
For a WFS without a declared maximum, select a known ADC preset. For
example, **Detector 12-bit (0–4095 ADU)** matches the Classic CPU
simulator. The preset checks saturation only while selected. Choose the
digitizer range from the detector configuration. A 16-bit pixel buffer
can carry 12-bit samples. Digital clipping and physical full-well
saturation can occur at different levels.

**Percentile** controls the automatic limits. At 98, the lower and upper
limits are the 2nd and 98th percentiles. Flux starts at 100 and uses all
valid finite measurements. Log flux uses positive values for its limits.
The detector range stays fixed across percentile changes and compatible
scale changes. Other ranges recompute their limits. **Reset levels**
does the same, or double-click the bar in the GUI.

**Normalization → Relative to median** colours each lenslet by its flux
divided by the median of the valid, finite fluxes in the same frame.
The bar starts at 0–150% (1–150% for Log). A lenslet at half the median
reads 50% on the bar. The selected flux and mean flux keep their calibrated
units. If the median is missing or nonpositive, relative colours are
unavailable. Normalization can hide changes in total illumination. To
monitor overall dimming, choose **None** and **Hold** in calibrated units.

There is no built-in pyramid Differential signal panel or configured
Differential-signal view kind. Adding a configured kind requires a concrete
owner profile; the GUI does not invent bindings for detector regions,
differential products, validity, calibration, or cross-sample ordering.

Existing `org.calculon...` and `api.calculon...` identifiers and the legacy SPA
plugin path used by local fixtures are compatibility boundaries. The GUI does
not rename them independently; their owning versioned schema and artifact
migrations must define replacements.

The YAML file is the DAW-like Workstation composition layer. A scientist can
add, remove, title, and repeat named instances of the closed, typed view kinds
without changing Rust. Distinct stable view IDs may bind the same source; those
panels share capture where possible but retain independent display state. For
example, these two views provide an overview and a separately adjustable detail
panel over one source:

```yaml
schema_version: 11
view:
- id: science-image
  kind: video_source
  title: Science Image
  source:
    node_name: science-video-source
    media_name: science-image
  egui:
    open_on_start: true
    colormap: grayscale
    preserve_square_pixels: true
- id: science-image-detail
  kind: video_source
  title: Science Image Detail
  source:
    node_name: science-video-source
    media_name: science-image
  egui:
    open_on_start: true
    colormap: viridis
    preserve_square_pixels: true
```

For raw detector images, both clients read `pipewireao.detector.max-adu`
from the PipeWire producer, including through a uniquely linked PipeWireAO
queue. Select **Range → Detector 12-bit (0–4095 ADU)** for a 12-bit camera.
The initial **Hold** mode stays in effect until you change it. A pixel at
the published maximum counts as digitally saturated even if you change
the colour scale. This does not measure analogue full-well saturation.

For older sources an `ndarray` view can declare `detector_max_adu: 4095`
alongside `source` and `overlay`. The published maximum takes precedence.
Without either, raw detector views offer manual presets. Use the camera's
actual maximum code, even when the transport uses a wider integer type.

For `video_source` and `ndarray`, the optional `egui` mapping can contain only
the settings to override. Omitted fields use the same presentation as an omitted
mapping: `open_on_start: true`, `colormap: grayscale`, and square pixels or
array elements. Unknown fields are rejected.

The interactively edited dock tree is persisted separately from this logical
view composition, as a DAW keeps workspace layout separate from signal or
device identity. Renderer code still owns the behavior and controls for each
kind; the file is not an arbitrary widget-description language. Adding a new
semantic renderer remains a typed code-and-schema change. Panel implementations use the same
workstation presentation convention: a primary visualization and, when the
panel has controls or display settings, a tree-style settings area modelled on
the generic `PropInfo`/`Props` source-control tree. Scientific data such as
pyramid detector regions must come from an eventual owner contract rather than
being entered as GUI layout configuration.

For every kind already supported by the GUI-owned schema, creating another
logical view requires only another YAML `view` entry: the scientist chooses
its stable ID, title, binding, and declared presentation defaults. No Rust edit
is required, including when two independently arranged views observe the same
source. The shared responsive display/settings layout, summary readouts and
pointer-adjacent hover primitives are implemented and used by several panels.
Configured panels use compact status/authority headers. Pixel panels keep
Metadata and the Layers, Viewport, Colour scale, and Colormap categories in the workspace's shared
Settings panel. Detached views keep the responsive local settings tree.
Viewport, Colour scale and Colormap are display choices; overlay Layers are presentation-only.
Image controls, source selection, metadata, WFS layers and DM settings reuse
one compact, striped label/control grid with shared column and widget sizing.
Checkboxes use the same labelled row; either the label or checkbox toggles
the option. Context menus retain direct menu choices instead of nested combo boxes.
Observed sample metadata is in Metadata; configured sources and layouts are in Details. Video/Source
and ndarray retain their image context menu. Expanding categories does not change observations;
graph labels follow the selected body font.
Headless layout/interaction tests and the fixture-only WASM/Playwright review
cover shared presentation. Native connection workflows and OS-window behavior
use their own acceptance tests.
Ordinary labels and descriptions should use the body font; monospace is
reserved for identifiers and aligned quantitative readouts. A genuinely new
semantic kind still requires an owner-approved schema addition and a typed
renderer.

Scalar colormaps can also be defined in YAML without rebuilding the GUI. Add
`colormap_files: [colormaps.yaml]` at the document root. Each path is resolved
relative to the operator-view file. A palette catalog uses this structure:

```yaml
schema_version: 1
colormap:
  - id: blue-white-red
    name: Blue–white–red
    colors: [[45, 105, 210], [232, 232, 228], [220, 70, 45]]
```

Use the stable `id` in a view's `egui.colormap`, or select its display `name`
in a scalar viewer's Colormap menu or Settings. The catalog also applies to
ad hoc array views and local FITS inspection. See the
[complete view example](../config/custom-colormap.example.yaml) and
[palette file](../config/colormaps.example.yaml). Existing `grayscale` and `viridis`
remain available with their existing appearance and default selections. The
example catalog includes the muted blue–white–red DM palette, Cividis, Plasma,
Inferno, Magma, Turbo, MATLAB Hot and MATLAB Copper. The 256-stop Matplotlib values come from its [listed data](https://github.com/matplotlib/matplotlib/blob/main/lib/matplotlib/_cm_listed.py)
and the [BIDS colormap data](https://github.com/BIDS/colormap/blob/master/colormaps.py).
Plasma, Inferno and Magma are CC0 (Nathaniel J. Smith and Stefan van der Walt).
Cividis is by Jamie R. Nuñez, Christopher R. Anderton and Ryan S. Renslow; its
source data is from [PNNL cmaputil](https://github.com/pnnl/cmaputil/blob/master/colormaps/cividis.txt)
under the [Battelle license](https://github.com/pnnl/cmaputil/blob/master/LICENSE).
Turbo is by Anton Mikhailov / Google, under Apache-2.0 ([Matplotlib contribution](https://github.com/matplotlib/matplotlib/pull/15275)).
Hot and Copper follow MATLAB's built-in palette definitions ([Hot](https://www.mathworks.com/help/matlab/ref/hot.html),
[Copper](https://www.mathworks.com/help/matlab/ref/copper.html)). Listed palettes are quantized by rounding each 0–1 RGB channel times
255; the original three-stop muted DM colors are retained exactly.

Each palette has 2–256 equally spaced RGB stops, with integer channels in
0–255. Rendering uses the existing scalar interpolation and rounding. IDs use
1–96 ASCII letters, digits, hyphens or underscores; names contain 1–160 bytes
of nonempty text without control characters. A configuration admits at most
16 catalog files, 64 custom palettes in total and 1 MiB per catalog. Unknown
fields, invalid colors, duplicate IDs (including built-in IDs), unknown selected
IDs and missing files reject the whole candidate configuration.

Open the operator-view file again to reload changed catalogs. Saved workspace
presentation stores the palette ID; restoration resolves that ID against the
current configuration's colors. A removed palette leaves a newly constructed
view's configured palette selected. Catalogs are owned by each configuration,
so loading another configuration does not retain its predecessor's choices.
Operator views accept YAML only; the native PipeWire SPA-JSON configuration
format is unchanged. The offline actuator-layout exporter and parser use YAML
as well. Layout version 1 declares one-based `command_positions` as
`[column, row]` pairs. Version 2 uses `row_spans` instead. Each span
`[row, first_column, last_column]` includes both endpoints in either
direction. Spans retain their listed order and cannot overlap. Both
encodings support up to 16,384 commands. The client expands spans when
loading the layout and saves explicit version 1 positions.

The [science-camera pixel template](../config/science-camera.example.yaml) composes
the existing Video/Source and ndarray viewers for science images, corrected and
uncorrected PSFs, a reference PSF and optional uncompensated/residual OPD maps. Its
bindings are placeholders. Optical measurements depend on the reference, units,
exposure and sample association published by the scientific owner.

Use **Connect…** to open the connection dialog. Each logical
view honors its configured
`open_on_start` value and opens its primary independent dockable tab. A
deformable-mirror view also offers separate Demanded, Applied, Offset, and
Shape control tabs when declared. Configured Pyramid WFS views provide Detector
image and Calibrated pixels tabs. Tabs can be reordered or split within the tiled
workspace and detached through their context menu. Closing a tab hides only that panel;
selecting it in the Workspace tree opens it again. The Workspace tree groups scientific components
under Wavefront sensors and Deformable mirrors, and lists DM Demanded, Applied,
Offset, and Shape control as independent products. A configured Pyramid WFS
group contains its configured pixel views. Detector image and Calibrated pixels
use the shared scalar viewer, Settings, Metadata, and hover behavior.
A single click selects and opens or focuses that exact existing dock
tab, including a detached tab; repeated clicks do not create duplicates. The
tree has a visibility checkbox on each panel row. It has no read-only
Selection sidebar/menu. Row hover details and configured panels' Details
categories provide the full title, binding and scientific metadata. Details
presents View ID and View type, native source criteria under Configured
sources > Pixels, and relevant GUI preview roles
under the same tree with Preview data badges. It shows only fields relevant to
the selected panel and, for unimplemented kinds, a static
**Live view: Unimplemented** row with explanatory hover text; the row does not
report actual connection state.
These actions do not select an RTC target or submit RTC,
acquisition, calibration, or device commands, and they preserve panel state.
Search and hierarchy remain. Search and selection are transient UI state;
category expansion uses egui-owned state.
None adds YAML fields or persisted workspace permissions.
The native application persists the compatible
dock tile tree, detached-window placement, update cadence, tooltip preference,
explicit source choices, colormap, display range, query region,
query-statistics choice, and viewport. Dock placement is restored only when a
stable view identity still has the same closed kind. Per-panel presentation is
restored only when that identity, kind, and configured sample binding remain
compatible. A view whose binding changed keeps kind-compatible dock placement
but uses its configured presentation; a new or kind-incompatible view uses
`open_on_start`. Graph snapshots, samples, in-flight requests, PipeWire object
IDs, and direct-engineering access are deliberately not persisted.

Interactive loading is atomic. An invalid file reports its validation error
without replacing the active panels. Compatible stable view IDs retain their
dock placement and visibility; new or incompatible views honor
`open_on_start`.

Without `--view-config`, ordinary connected operation exposes only the expert
PipeWire graph panel. Configured Pyramid WFS image panels are loaded from the
view configuration; the former Differential signal study is not available in
the current UI.

Built-in dock titles are **PipeWire graph**, **RTC session** and **RTC transaction**;
the workspace tree uses contextual groups and configured YAML titles. The
**Connection…** button opens the session picker. A connection verifies fresh RTC
status before switching, and **Disconnect** leaves the RTC running. **PipeWire
only** accepts a named remote for read-only observation. **Reconnect** is
available after a connection is lost. Direct engineering access starts disabled.

Open **Diagnostics → Event log** in the workspace to see connection changes, RTC
state transitions, and errors with UTC timestamps. Each GUI keeps its latest
256 events in memory for the current app instance, including across reconnects.
Choose **Export log…** to save the retained events as a UTF-8 text file.

Under **Preferences → Appearance → Fonts**, choose **Proportional** (Ubuntu
Light or B612) and **Monospace** (Hack or B612 Mono) independently. Ubuntu
Light and Hack are the defaults. All four fonts work offline. The
desktop and browser remember their choices separately. The terminal emulator
controls the TUI font.

Use **File → Open FITS…** for local inspection. **Preferences → Display rate** controls
the display rate. Changes pace GUI observation and repainting. The acquisition
rate stays at the value set by its owner. The default display rate is about
30 Hz. Enable **Show source control help** in Preferences to display those tooltips.
Choose **Help → Panel help…**, press F1, or use the panel’s **?** button for its current controls. Narrow tab bars put Help under **…**. Right-click a detector image to open its panel Settings. In **Arrange layout**, **Keyboard help** or F1 describes keyboard placement. Escape cancels a pick before dismissing Arrange.
In the browser, Tab and Shift+Tab move between controls. A screen reader can navigate the named Workspace, find the selected panel tab and open Panel help from the Help menu.

The workspace header shows connection status. Each panel shows whether it has data. If the browser loses its bridge connection, RTC state becomes unknown. Choose **Reconnect** to reopen the bridge connection. The browser reuses the selected session attachment when available. If the bridge has retired that attachment, choose the RTC again in **Connection**. To remove a retained bridge token, expand **Bridge token** and select **Clear token**. The Event log retains the disconnect details.

## Build and test

CI uses Rust 1.100.0. The native packages use the
pinned PipeWireAO Rust dependency and a matching
PipeWireAO SDK. Its GUI-owned operator-view schema is part of the
browser-compatible library layer. On Linux, the native file chooser uses GTK 3
directly so it does not depend on an XDG desktop portal; install the GTK 3
development package
(`libgtk-3-dev` on Debian or Ubuntu) before building.

For the graph tests, [set up the Julia fixtures](../scripts/README.md#julia-setup)
with Julia 1.13 or later in the 1.x series. The scripts accept PipeWireAO
0.10.x and PipeWireAO_jll 5.x.

```sh
PIPEWIREAO_BUILD="$(realpath ../PipeWireAO/build)"
export PKG_CONFIG_PATH="$PIPEWIREAO_BUILD/meson-uninstalled${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LD_LIBRARY_PATH="$PIPEWIREAO_BUILD/src/pipewire${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export PIPEWIREAO_SPA_PLUGIN_DIR="$PIPEWIREAO_BUILD/spa/plugins"
export PIPEWIREAO_CONFIG_DIR="$PIPEWIREAO_BUILD/src/daemon"
export PIPEWIREAO_MODULE_DIR="$PIPEWIREAO_BUILD/src/modules"
cargo fmt-project --check
cargo test --locked --workspace
cargo check-wasm
cargo clippy --locked --workspace --all-targets -- -D warnings
julia --startup-file=no --project=scripts scripts/runtests.jl
```

For an installed SDK, replace the build-tree environment exports with its
matching directories before running the same checks:

```sh
PIPEWIREAO_PREFIX=/absolute/path/to/matching-sdk
export PKG_CONFIG_PATH="$PIPEWIREAO_PREFIX/lib/pkgconfig"
export LD_LIBRARY_PATH="$PIPEWIREAO_PREFIX/lib"
export PIPEWIREAO_SPA_PLUGIN_DIR="$PIPEWIREAO_PREFIX/lib/spa-ao-5.0"
export PIPEWIREAO_CONFIG_DIR="$PIPEWIREAO_PREFIX/share/pipewire-ao"
export PIPEWIREAO_MODULE_DIR="$PIPEWIREAO_PREFIX/lib/pipewire-ao-5.0"
```

Native socket tests require the SPA plugin and configuration exports as well as
the library search path.

## Optional inspection for GUI development

The default build has no egui inspection server. To let an external inspector
such as [egui_mcp](https://github.com/rerun-io/egui_crates/tree/main/crates/egui_mcp)
read the widget tree and drive normal GUI input, use the opt-in native feature:

```sh
EGUI_INSPECTION=1 cargo run --features inspection -- --view-config config/operator-views.example.yaml
```

The upstream eframe inspection feature listens on `127.0.0.1:5719` for that
setting. Leaving `EGUI_INSPECTION` unset or setting it to `0` keeps inspection
off even in a feature-enabled build. The MCP server is a separate development
tool; it is not a GUI dependency or an RTC API. Input follows the same visible
controls and operator opt-in checks as a human operator. Screenshot capture
requires a visible rendered window. See the upstream
[inspection guide](https://github.com/emilk/egui/tree/0.38.0/crates/egui_inspection).

## Launch against installed PipeWireAO

Use the native SDK selected by the RTC deployment for both the desktop
application and the WebSocket bridge. The native CI build pins PipeWireAO
SDK 5.0.0. The Rust bindings pinned in the workspace Cargo.toml use 64-bit
byte lengths, offsets and strides. Browser previews stay bounded.
Both clients share the [FITS metadata mapping](FITS_EXPORT.md#header-summaries-with-metadata-400).

From this checkout, use the launcher to run a release GUI against the installed
libraries and pkg-config files. It uses `/opt/pipewireao` by default and passes GUI arguments through. Set
`PIPEWIREAO_GUI_CPUS` to opt into CPU affinity. Set
`PIPEWIREAO_PREFIX` to use another install prefix; inherited
`PKG_CONFIG_PATH` and `LD_LIBRARY_PATH` entries are preserved. The launcher
selects the unique PipeWireAO library directory under `lib`, `lib64`, or a
multiarch subdirectory of `lib`, and configures its `spa-ao-5.0` plugins,
`pipewire-ao-5.0` modules and `share/pipewire-ao` configuration. Explicit
`PIPEWIREAO_SPA_PLUGIN_DIR`, `PIPEWIREAO_MODULE_DIR` and
`PIPEWIREAO_CONFIG_DIR` overrides are preserved.

```sh
./scripts/run-gui.sh --view-config config/operator-views.example.yaml
```

For deterministic rendering checks without a running daemon, use the internal
[browser review harness](../tools/browser-review/README.md).

When a Wayland session is forwarded through waypipe, the graphics-resource
protocol path can fail while a detached or maximized window is resized. Mesa
software rendering is useful for host-driver failures:

```sh
LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe \
  cargo run -- --view-config config/operator-views.example.yaml
```

This is a display-forwarding workaround. It does not change PipeWire transport,
panel resize behavior, or RTC capability.

If the application instead exits with `waypipe internal error`, software
rendering in the application is not sufficient: the already-running waypipe
proxy still exposes GPU-resource protocols. Restart the forwarding connection
with waypipe's `--no-gpu` (`-n`) option. Use the same waypipe release at both
ends; a client/server version mismatch can still fail shared-memory transfer
during resize even with GPU forwarding disabled. For waypipe's SSH wrapper,
the form is:

```sh
waypipe --no-gpu ssh HOST COMMAND
```

Then run the GUI with the software-rendering environment above. The option must
be selected when waypipe starts; it cannot be applied to an existing proxy.
