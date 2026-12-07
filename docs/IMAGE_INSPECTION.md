# Image measurements and file inspection

Live scalar images and local FITS images share `ArrayDisplay`, `ScalarFrame`,
image hover, the Settings grid, and fixed readout boxes. The standalone FITS
panel extends the compiled panel interface and uses the existing bounded
`ArtifactReader` boundary. It creates no observation or RTC control request.

Settings → Measurements selects a whole-image or rectangular Query region scope
and an ordered list of basic statistics. All available statistics appear as
checkboxes in Settings; there are no selection controls or scope captions below
the image. SHWFS, PWFS and DM panels use the same checkbox rows and readout boxes
with panel-specific measurements. Operator-view YAML supplies initial image
choices; workspace presentation stores interactive choices independently for
each panel and DM product. Legacy SHWFS, PWFS and DM presentations default to
all their existing readouts.

Readout grids use their natural wrapped height without a nested scroll area,
so hovering the measurements does not introduce a scrollbar. Very short
panels may need scrolling in the enclosing panel to reach every readout.
The FITS Source tree uses the same full Settings control-column width for
Open FITS… and the HDU selector. The display area has no Open FITS… button;
file actions belong to Settings.

Dark, bias and detector-background calibration remains scientific-owner state.
Calibration FITS files are prepared and admitted through the owner's existing
parameter contracts. The GUI does not load them as display corrections or
subtract them again. A region statistic describes the actual published values,
or the decoded local FITS values. It does not establish calibration validity.
An analysis background annulus would be a separate scientific measurement
choice; it is outside this first implementation.

This diagram shows where shared presentation begins:

```mermaid
flowchart LR
    Owner["Scientific owner<br/>calibration and published images"]
    Adapter["Owned live scalar snapshot"]
    File["Local FITS file"]
    Reader["Bounded background ArtifactReader"]
    Local["Owned local array / plane"]
    Display["ScalarFrame and ArrayDisplay"]
    Stats["Raw finite region statistics"]
    UI["Shared Settings and readout boxes"]
    Owner --> Adapter
    Adapter --> Display
    File --> Reader
    Reader --> Local
    Local --> Display
    Display --> Stats
    Stats --> UI
```

FITS inspection preserves logical NAXIS order and decoded scaling. Axis 1 is
horizontal and axis 2 vertical; a rank-one array is a single row. Display pixel
indices start at zero at the upper left, with rows increasing down; no WCS
orientation or coordinate transformation is inferred. Use the slice controls
above the image to step through a cube or play it in a loop. Slice numbers
start at 1. Settings → Cube selects the playback interval and, for a rank-three
cube, which FITS axes are horizontal, vertical and sliced. Settings → FITS
header shows the first 4096 cards of the selected image HDU in file order,
with separate Keyword, Value, and Comment columns. Hover over a keyword to
read the original card.
Inspection preserves NaN and infinities so finite
sample counts remain meaningful. RTC parameter import continues to reject
nonfinite values. The native viewer opens files while disconnected. The
browser uses the bridge file service. The HDU picker lists supported images
by their original HDU indices. If one image exceeds the decode limit or its
transfer is interrupted, select another image from the same uploaded file.
If the bridge loses the upload, the viewer asks you to open the file again.
Saved display settings do not
automatically reopen a filesystem path.

## Vocabulary and equations

The mathematical naming authority is the existing Query region statistics
and the standard definitions below. `Measurements` is GUI display selection,
not a calibration, source identity, or scientific-owner wire contract.

| Identifier | Meaning and authority |
| --- | --- |
| `RegionStatistic` | Finite sample count, minimum, maximum, mean, population standard deviation, sum, RMS of the selected raw scalar region |
| `MeasurementScope` | Whole image or existing `QueryRegion`; viewport zoom does not select measurement support |
| `Measurements` | GUI presentation list and scope; no Strehl, energy fraction, calibration or optical units inferred |
| `InspectionDataset` | FITS image HDU metadata; exact file axes and units |
| `InspectionArray` | Owned decoded FITS array with validated extent; no native source identity |

For finite samples xᵢ, n = finite sample count, mean = Σxᵢ/n,
population standard deviation = √(Σ(xᵢ − mean)²/n), and
RMS = √(Σxᵢ²/n). No finite samples means count zero and unavailable aggregates.
Overflowing aggregates are unavailable rather than fabricated finite values.
After intermediate unscaled overflow, sum and mean are also unavailable if
normalization loses tiny contributions that cancellation could expose. Extrema,
finite count, scaled RMS and standard deviation remain independently available.
Sum uses source units; RMS and standard deviation use source units. Changing
levels, scale, colormap or viewport does not change these statistics.

## Histogram and viewport

Live scalar images and FITS inspection share histogram settings. Select the full
image or Query region and choose a bin preset and count scale. The image overview
shows the visible area. Image zoom preserves square pixels by default. Vectors
use a fixed display height.
