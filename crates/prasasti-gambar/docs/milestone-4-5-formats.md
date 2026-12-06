# milestone 4 and 5 format inventory

This document lists all ExifTool 13.64 extensions assigned to [milestone 4](README.md#milestones) (remaining writable and creatable non-camera formats) and [milestone 5](README.md#milestones) (remaining readable formats), drawn from the pinned [extension baseline](exiftool-13.64-formats.tsv) (`334` extensions total).

Non-image, text-only/markup document, and ZIP-dependent formats remain in the tables below so no baseline format is silently dropped; each row carries an explicit `applicable` or `not applicable` status.

## summary

| Scope | Extensions | Applicable | Not applicable | Notes |
| --- | ---: | ---: | ---: | --- |
| Milestones 1–2 (implemented) | 83 | 83 | 0 | Core still images, JXR, JP2/JXL, still HEIF/AVIF/`MIF3`, read-only rasters, FPX/OLE compound documents (`DOC`/`PPT`/`XLS`/`FLA`/`VSD`/`MAX`), and XMP/EXIF/EXV/ICC/JUMBF/C2PA sidecars. (`SVG`/`INX` XMP `CanCreate` and `VNT` VCard mode remain open edges.) |
| [Milestone 3 (paused camera RAW)](milestone-3-formats.md) | 46 | 45 | 1 | Still camera RAW carriers, MakerNotes, FLIR thermal, and Canon/RAW recipes (`2` read+write, `10` read-only, `16` partial, `18` not implemented; `EIP` requires ZIP so it is `not applicable`). |
| Milestone 4 (writable / creatable) | 43 | 20 | 23 | Non-camera write/create formats: Adobe PDF/PS/EPS/PSD/InDesign, standalone MIE, vendor XMP sidecars (`NKSC`, `NXD`), and ISO BMFF / QuickTime tracks (`MSF3` + video/audio variants). |
| Milestone 5 (readable only) | 162 | 18 | 144 | Medical/scientific imaging, DjVu/ITC/PFM2, and photo-editor sidecars; ZIP packages (`36`), non-image text/markup/PalmDB docs (`12`), audio, video, fonts, archives, executables, and telemetry are `not applicable`. |
| **Total ExifTool 13.64 baseline** | **334** | **166** | **168** | Covers all `334` rows in [exiftool-13.64-formats.tsv](exiftool-13.64-formats.tsv) (`38` applicable and `167` not applicable inside milestones 4–5). |

> [!NOTE]
> A handful of read-only inputs exercised by ExifTool's test fixtures are recognized by content rather than a dedicated entry in `exiftool-13.64-formats.tsv`: generic `XML` is already read by `src/formats/sidecar.rs` (milestone 2), while non-image telemetry/executables (`GPX`, `KML`, `IGC`, `LOG`, `ELF`, `Mach-O`) fall under milestone 5 (`not applicable`).

## applicability rules

- **`applicable`** covers still and layered raster images, vector graphics, image sequence containers (`MSF3`), medical and scientific imaging formats, image-bearing print/layout documents (`PDF`, `PS*`, `EPS*`, `AI*`, `IND*`), photo-editor adjustment sidecars, and image metadata containers (`MIE`).
- **`not applicable`** covers anything requiring a ZIP container (`ZIP`, `DOCX`..`XLTX`, OpenDocument `ODB`..`ODT`, iWork `KEY`/`NUMBERS`/`PAGES`/templates, `EPUB`, `IDML`, `VSDX`, `SKETCH`, plus `EIP` in milestone 3), documents without image payloads or handled only as text/markup (`HTM`, `HTML`, `XHTML`, `CHM`, `RTF`, `TXT`, `CSV`, and PalmDB `PDB`/`PRC`/`MOBI`/`AZW`/`AZW3`), audio files, video and broadcast streams, multimedia containers (including `MOV`/`MP4` QuickTime video/audio variants even though full ExifTool parity builds BMFF track machinery in milestone 4), font/typeface binaries and font metrics, archives and disk images, compiled executables and libraries, packet captures, sports/camcorder telemetry, OS shortcuts/resource forks, PIM calendar/contact/email records, and standalone `JSON`/`PLIST` data files.
- Borderline shared formats: encrypted OLE-wrapped OOXML falls back to `fpx.rs` (already supported without ZIP), whereas normal OOXML requires ZIP (`not applicable`). `JSON`/`PLIST` (`not applicable` as standalone config files) supply low-level decoders needed by photo sidecars (`ONP`, `AAE`). `PFM` collides between Portable FloatMap HDR images (`applicable`) and Printer Font Metrics; `VNT` already supports FPX Scene7 Vignette images in milestone 2, leaving only the `VCard` V-Note mode (`not applicable`) in milestone 5.

## milestone 4

Milestone 4 inventories all remaining `W` (write) and `C` (create) non-camera extensions (43 total: 20 `applicable`, 23 `not applicable`). All 20 applicable extensions have tested behavior. Generic QuickTime/MP4 audio and video track support remains listed in [deferred work](deferred.md#4-finish-the-remaining-non-camera-work).

### milestone 4 — applicable (20)

| Extension | R/W/C | Detector hint | Description | Category | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| `AI` | `RW-` | `PDF,PS` | Adobe Illustrator Artwork (PDF or PostScript) | vector / print document | `applicable` | Done. Dual PDF or PS carrier: the PDF form reads and writes as PDF, the PostScript form reads with the reference's Illustrator write refusals. |
| `AIT` | `RW-` | `PDF,PS` | Adobe Illustrator Template (PDF or PostScript) | vector / print document | `applicable` | Done. Dual PDF or PS carrier, as `AI`. |
| `EPS` | `RW-` | `EPS` | Encapsulated PostScript Format | vector / print document | `applicable` | Done. |
| `EPS2` | `RW-` | `EPS` | Encapsulated PostScript Format | vector / print document | `applicable` | Done. Alias of EPS. |
| `EPS3` | `RW-` | `EPS` | Encapsulated PostScript Format | vector / print document | `applicable` | Done. Alias of EPS. |
| `EPSF` | `RW-` | `EPS` | Encapsulated PostScript Format | vector / print document | `applicable` | Done. Alias of EPS. |
| `IND` | `RW-` | `IND` | Adobe InDesign | page-layout document | `applicable` | Done. |
| `INDD` | `RW-` | `IND` | Adobe InDesign Document | page-layout document | `applicable` | Done. |
| `INDT` | `RW-` | `IND` | Adobe InDesign Template | page-layout document | `applicable` | Done. The reference reads a template as `INDD`. |
| `MIE` | `RWC` | `MIE` | Meta Information Encapsulation format | image metadata container | `applicable` | Done: standalone MIE read, write and create; JPEG/TIFF MIE trailers done in M2, ID3 block deferred to M5 audio. |
| `MSF3` | `RW-` | `MOV` | Multi-Sequence Format v3 | image burst sequence (BMFF) | `applicable` | Reads the sequence brand, primary image metadata and picture-track headers. Verified numeric and display readback on a two-frame AV1 fixture. ExifTool 13.64 refuses edits despite listing the extension as writable. Metagambar matches that refusal and preserves the full payload on a no-op. |
| `NKSC` | `RWC` | `XMP` | Nikon Sidecar | photo edit XMP sidecar | `applicable` | Done. Nikon Capture NX-D / NX Studio XMP sidecar. |
| `NXD` | `R-C` | `XMP` | Nikon NX-D Settings | photo edit XMP sidecar | `applicable` | Done. Nikon NX-D XMP sidecar (create via XMP). |
| `PDF` | `RW-` | `PDF` | Adobe Portable Document Format | page document | `applicable` | Done. Incremental updates, reversible through `PDF-update:All`. |
| `PS` | `RW-` | `PS` | PostScript | page-description document | `applicable` | Done. |
| `PS2` | `RW-` | `PS` | PostScript | page-description document | `applicable` | Done. Alias of PS. |
| `PS3` | `RW-` | `PS` | PostScript | page-description document | `applicable` | Done. Alias of PS. |
| `PSB` | `RW-` | `PSD` | Photoshop Large Document | layered raster image | `applicable` | Done. |
| `PSD` | `RW-` | `PSD` | Photoshop Document | layered raster image | `applicable` | Done. |
| `PSDT` | `RW-` | `PSD` | Photoshop Document Template | layered raster image | `applicable` | Done. |

### milestone 4 — not applicable (23)

| Extension | R/W/C | Detector hint | Description | Category | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| `360` | `RW-` | `MOV` | GoPro 360 video | camera video (MOV/BMFF) | `not applicable` | GoPro 360 spherical video. |
| `3G2` | `RW-` | `MOV` | 3rd Gen. Partnership Project 2 audio/video | mobile audio/video (MOV/BMFF) | `not applicable` | 3GPP2 multimedia container. |
| `3GP` | `RW-` | `MOV` | 3rd Gen. Partnership Project audio/video | mobile audio/video (MOV/BMFF) | `not applicable` | 3GPP multimedia container. |
| `3GP2` | `RW-` | `MOV` | 3rd Gen. Partnership Project 2 audio/video | mobile audio/video (MOV/BMFF) | `not applicable` | Alias of 3G2. |
| `3GPP` | `RW-` | `MOV` | 3rd Gen. Partnership Project audio/video | mobile audio/video (MOV/BMFF) | `not applicable` | Alias of 3GP. |
| `AAX` | `RW-` | `MOV` | Audible Enhanced Audiobook | audiobook (MOV/BMFF) | `not applicable` | Audible encrypted/chaptered audiobook. |
| `CRM` | `RW-` | `MOV` | Canon RAW Movie | cinema RAW video (MOV/BMFF) | `not applicable` | Canon Cinema RAW video container. |
| `DVB` | `RW-` | `MOV` | Digital Video Broadcasting | broadcast video (MOV/BMFF) | `not applicable` | Digital Video Broadcasting ISOBMFF file. |
| `F4A` | `RW-` | `MOV` | Adobe Flash Player 9+ Audio | audio stream (MOV/BMFF) | `not applicable` | Adobe Flash MP4 audio. |
| `F4B` | `RW-` | `MOV` | Adobe Flash Player 9+ audio Book | audiobook (MOV/BMFF) | `not applicable` | Adobe Flash MP4 audiobook. |
| `F4P` | `RW-` | `MOV` | Adobe Flash Player 9+ Protected | protected video (MOV/BMFF) | `not applicable` | Adobe Flash protected MP4. |
| `F4V` | `RW-` | `MOV` | Adobe Flash Player 9+ Video | video stream (MOV/BMFF) | `not applicable` | Adobe Flash MP4 video. |
| `GLV` | `RW-` | `MOV` | Garmin Low-resolution Video | telemetry video (MOV/BMFF) | `not applicable` | Garmin low-resolution companion video. |
| `LRF` | `RW-` | `MOV` | Low-Resolution video File | proxy video (MOV/BMFF) | `not applicable` | Camera low-resolution proxy video. |
| `LRV` | `RW-` | `MOV` | Low-Resolution Video | proxy video (MOV/BMFF) | `not applicable` | GoPro/camera low-resolution proxy video. |
| `M4A` | `RW-` | `MOV` | MPEG-4 Audio | audio (MOV/BMFF) | `not applicable` | MPEG-4 audio. |
| `M4B` | `RW-` | `MOV` | MPEG-4 audio Book | audiobook (MOV/BMFF) | `not applicable` | MPEG-4 audiobook. |
| `M4P` | `RW-` | `MOV` | MPEG-4 Protected | protected audio (MOV/BMFF) | `not applicable` | FairPlay protected MPEG-4 audio. |
| `M4V` | `RW-` | `MOV` | MPEG-4 Video | video (MOV/BMFF) | `not applicable` | MPEG-4 video. |
| `MOV` | `RW-` | `MOV` | Apple QuickTime movie | video container (MOV/BMFF) | `not applicable` | QuickTime movie container. |
| `MP4` | `RW-` | `MOV` | MPEG-4 video | video container (MOV/BMFF) | `not applicable` | MPEG-4 Part 14 multimedia container. |
| `MQV` | `RW-` | `MOV` | Sony Mobile Quicktime Video | mobile video (MOV/BMFF) | `not applicable` | Sony Mobile QuickTime video. |
| `QT` | `RW-` | `MOV` | Apple QuickTime movie | video container (MOV/BMFF) | `not applicable` | Alias of MOV. |

## milestone 5

Milestone 5 covers all remaining read-only extensions (162 total: 18 `applicable`, 144 `not applicable`), ordered alphabetically inside each applicability section.

All 18 applicable extensions have read-only handlers and comparison cases.

### milestone 5 — applicable (18)

| Extension | R/W/C | Detector hint | Description | Category | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| `AAE` | `R--` | `PLIST` | Apple edit information | photo edit sidecar | `applicable` | Implemented. Reads XML and binary Photos property lists and their compressed adjustment data. |
| `ACR` | `R--` | `DICOM` | American College of Radiology ACR-NEMA | medical imaging | `applicable` | Implemented. Reads preamble-free ACR-NEMA using the shared DICOM catalog. |
| `COS` | `R--` | `COS` | Capture One Settings | photo edit sidecar | `applicable` | Implemented. Reads Capture One key/value settings and extracts binary color corrections. |
| `CZI` | `R--` | `CZI` | Zeiss Integrated Software RAW | microscopy / cryo-EM imaging | `applicable` | Implemented. Reads GUIDs, the embedded XML block and flattened microscopy tags. |
| `DC3` | `R--` | `DICOM` | Digital Imaging and Communications in Medicine | medical imaging | `applicable` | Implemented. Alias of DICM. |
| `DCM` | `R--` | `DICOM` | Digital Imaging and Communications in Medicine | medical imaging | `applicable` | Implemented. Alias of DICM. |
| `DIC` | `R--` | `DICOM` | Digital Imaging and Communications in Medicine | medical imaging | `applicable` | Implemented. Alias of DICM. |
| `DICM` | `R--` | `DICOM` | Digital Imaging and Communications in Medicine | medical imaging | `applicable` | Implemented. Grouped numeric and display reads, binary extraction and read-only behavior verified against ExifTool 13.64. |
| `DJV` | `R--` | `AIFF` | DjVu image | scanned document image | `applicable` | Implemented. Alias of DJVU, verified with a plain annotation page. |
| `DJVU` | `R--` | `AIFF` | DjVu image | scanned document image | `applicable` | Implemented. Reads IFF page headers, plain and BZZ-compressed annotations, and embedded XMP. |
| `FITS` | `R--` | `FITS` | Flexible Image Transport System | scientific imaging | `applicable` | Implemented. Reads primary-header cards and continued strings. |
| `ITC` | `R--` | `ITC` | iTunes Cover Flow | cover artwork container | `applicable` | Implemented. Reads item metadata and extracts embedded JPEG or PNG artwork. |
| `LIF` | `R--` | `LIF` | Leica Image File | microscopy / cryo-EM imaging | `applicable` | Implemented. Reads the UTF-16 XML header, flattened tags and timestamps. |
| `MRC` | `R--` | `MRC` | Medical Research Council image | microscopy / cryo-EM imaging | `applicable` | Implemented. Reads the image header and FEI1/FEI2 records, with optional per-frame extraction. |
| `NEWER` | `R--` | `COS` | Capture One Settings | photo edit sidecar | `applicable` | Implemented. Capture One settings with the reference XML file type. |
| `NKA` | `R--` | `NKA` | Nikon NX Studio Adjustments | photo edit sidecar | `applicable` | Implemented. Reads the embedded Nikon NX Studio adjustment XML. |
| `ONP` | `R--` | `JSON` | ON1 Presets | photo edit sidecar | `applicable` | Implemented. Reads ON1 JSON settings and embedded property lists. |
| `PFM` | `R--` | `Font,PFM2` | Portable FloatMap HDR image / Printer Font Metrics | HDR raster image (PFM2) / font metric | `applicable` | Implemented for Portable FloatMap HDR raster (`PFM2`). Printer font metrics are outside the inventory scope. |

### milestone 5 — not applicable (144)

| Extension | R/W/C | Detector hint | Description | Category | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| `7Z` | `R--` | `7Z` | 7z archive | archive / disk image | `not applicable` |  |
| `A` | `R--` | `EXE` | Static library | executable / object / library | `not applicable` |  |
| `AA` | `R--` | `AA` | Audible Audiobook | audio | `not applicable` |  |
| `AAC` | `R--` | `AAC` | Advanced Audio Coding | audio | `not applicable` |  |
| `ACFM` | `R--` | `Font` | Adobe Composite Font Metrics | font | `not applicable` |  |
| `AFM` | `R--` | `Font` | Adobe Font Metrics | font | `not applicable` |  |
| `AIF` | `R--` | `AIFF` | Audio Interchange File Format | audio | `not applicable` |  |
| `AIFC` | `R--` | `AIFF` | Audio Interchange File Format Compressed | audio | `not applicable` |  |
| `AIFF` | `R--` | `AIFF` | Audio Interchange File Format | audio | `not applicable` |  |
| `AMFM` | `R--` | `Font` | Adobe Multiple Master Font Metrics | font | `not applicable` |  |
| `APE` | `R--` | `APE` | Monkey's Audio format | audio | `not applicable` |  |
| `ASF` | `R--` | `ASF` | Microsoft Advanced Systems Format | video / broadcast stream | `not applicable` |  |
| `AVI` | `R--` | `RIFF` | Audio Video Interleaved | video / broadcast stream | `not applicable` |  |
| `AZW` | `R--` | `PDB` | Mobipocket electronic book | PalmDB e-book | `not applicable` | PDB-based Kindle/Mobipocket container (`Palm.pm`). |
| `AZW3` | `R--` | `PDB` | Mobipocket electronic book | PalmDB e-book | `not applicable` | PDB-based Kindle/Mobipocket container (`Palm.pm`). |
| `CAP` | `R--` | `PCAP` | Packet Capture | packet capture | `not applicable` |  |
| `CHM` | `R--` | `CHM` | Microsoft Compiled HTML format | compiled HTML help | `not applicable` | Compiled HTML (`EXE.pm` `ProcessCHM`). |
| `CSV` | `R--` | `TXT` | Comma-Separated Values | plain text / CSV | `not applicable` | Text-only format without images. |
| `DFONT` | `R--` | `Font` | Macintosh Data fork Font | font | `not applicable` |  |
| `DIVX` | `R--` | `ASF` | DivX media format | video / broadcast stream | `not applicable` |  |
| `DLL` | `R--` | `EXE` | Windows Dynamic Link Library | executable / object / library | `not applicable` |  |
| `DOCM` | `R--` | `ZIP,FPX` | Office Open XML Word macro-enabled document | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `DOCX` | `R--` | `ZIP,FPX` | Office Open XML Word document | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `DOTM` | `R--` | `ZIP,FPX` | Office Open XML Word macro-enabled template | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `DOTX` | `R--` | `ZIP,FPX` | Office Open XML Word template | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `DS2` | `R--` | `DSS` | Digital Speech Standard 2 | audio | `not applicable` |  |
| `DSF` | `R--` | `DSF` | DSF Stream File | audio | `not applicable` |  |
| `DSS` | `R--` | `DSS` | Digital Speech Standard | audio | `not applicable` |  |
| `DV` | `R--` | `DV` | Digital Video | video / broadcast stream | `not applicable` |  |
| `DVR-MS` | `R--` | `ASF` | Microsoft Digital Video recording | video / broadcast stream | `not applicable` |  |
| `DYLIB` | `R--` | `EXE` | Mach-O Dynamic Link Library | executable / object / library | `not applicable` |  |
| `EPUB` | `R--` | `ZIP` | Electronic Publication | ZIP package (e-book) | `not applicable` | Requires ZIP. |
| `EXE` | `R--` | `EXE` | Windows executable file | executable / object / library | `not applicable` |  |
| `FIT` | `R--` | `FIT` | Garmin Flexible and Interoperable data Transfer | fitness / GPS activity telemetry | `not applicable` |  |
| `FLAC` | `R--` | `FLAC` | Free Lossless Audio Codec | audio | `not applicable` |  |
| `FLV` | `R--` | `FLV` | Flash Video | video / broadcast stream | `not applicable` |  |
| `GZ` | `R--` | `GZIP` | GNU ZIP compressed archive | archive / disk image | `not applicable` |  |
| `GZIP` | `R--` | `GZIP` | GNU ZIP compressed archive | archive / disk image | `not applicable` |  |
| `HTM` | `R--` | `HTML` | HyperText Markup Language | web markup document | `not applicable` | Alias of HTML; text markup without image carrier. |
| `HTML` | `R--` | `HTML` | HyperText Markup Language | web markup document | `not applicable` | Web markup (`<meta>` tags); no image carrier. |
| `ICAL` | `R--` | `VCard` | iCalendar Schedule | PIM calendar / contact card | `not applicable` |  |
| `ICS` | `R--` | `VCard` | iCalendar Schedule | PIM calendar / contact card | `not applicable` |  |
| `IDML` | `R--` | `ZIP` | Adobe InDesign Markup Language | ZIP package (InDesign Markup) | `not applicable` | Requires ZIP. |
| `INSV` | `R--` | `MOV` | Insta360 Video | camera video (MOV/BMFF) | `not applicable` | Insta360 MOV-based camera video. |
| `ISO` | `R--` | `ISO` | ISO 9660 disk image | archive / disk image | `not applicable` |  |
| `JSON` | `R--` | `JSON` | JavaScript Object Notation | structured data | `not applicable` | Standalone JSON (`not applicable`); parser shared with `ONP`. |
| `KEY` | `R--` | `ZIP` | Apple Keynote presentation | ZIP package (Apple iWork) | `not applicable` | Requires ZIP. |
| `KTH` | `R--` | `ZIP` | Apple Keynote Theme | ZIP package (Apple iWork) | `not applicable` | Requires ZIP. |
| `LA` | `R--` | `RIFF` | Lossless Audio | audio | `not applicable` |  |
| `LNK` | `R--` | `LNK` | Windows shortcut | OS shortcut | `not applicable` |  |
| `M2T` | `R--` | `M2TS` | MPEG-2 Transport Stream | video / broadcast stream | `not applicable` |  |
| `M2TS` | `R--` | `M2TS` | MPEG-2 Transport Stream | video / broadcast stream | `not applicable` |  |
| `M2V` | `R--` | `MPEG` | MPEG-2 Video | video / broadcast stream | `not applicable` |  |
| `MACOS` | `R--` | `MacOS` | MacOS ._ sidecar file | OS filesystem / resource fork | `not applicable` |  |
| `MKA` | `R--` | `MKV` | Matroska Audio | audio | `not applicable` |  |
| `MKS` | `R--` | `MKV` | Matroska Subtitle | subtitle track | `not applicable` | Matroska subtitle stream. |
| `MKV` | `R--` | `MKV` | Matroska Video | video / broadcast stream | `not applicable` |  |
| `MOBI` | `R--` | `PDB` | Mobipocket electronic book | PalmDB e-book | `not applicable` | PDB-based Mobipocket container (`Palm.pm`). |
| `MODD` | `R--` | `PLIST` | Sony Picture Motion metadata | camcorder video sidecar | `not applicable` | Companion metadata for AVCHD/MOD video clips. |
| `MOI` | `R--` | `MOI` | MOD Information file | camcorder video sidecar | `not applicable` | Companion metadata for AVCHD/MOD video clips. |
| `MP3` | `R--` | `MP3` | MPEG-1 Layer 3 audio | audio | `not applicable` |  |
| `MPC` | `R--` | `MPC` | Musepack Audio | audio | `not applicable` |  |
| `MPEG` | `R--` | `MPEG` | MPEG-1 or MPEG-2 audio/video | video / broadcast stream | `not applicable` |  |
| `MPG` | `R--` | `MPEG` | MPEG-1 or MPEG-2 audio/video | video / broadcast stream | `not applicable` |  |
| `MTS` | `R--` | `M2TS` | MPEG-2 Transport Stream | video / broadcast stream | `not applicable` |  |
| `MXF` | `R--` | `MXF` | Material Exchange Format | video / broadcast stream | `not applicable` |  |
| `NMBTEMPLATE` | `R--` | `ZIP` | Apple Numbers Template | ZIP package (Apple iWork) | `not applicable` | Requires ZIP. |
| `NUMBERS` | `R--` | `ZIP` | Apple Numbers spreadsheet | ZIP package (Apple iWork) | `not applicable` | Requires ZIP. |
| `O` | `R--` | `EXE` | Relocatable Object | executable / object / library | `not applicable` |  |
| `ODB` | `R--` | `ZIP` | Open Document Database | ZIP package (OpenDocument) | `not applicable` | Requires ZIP. |
| `ODC` | `R--` | `ZIP` | Open Document Chart | ZIP package (OpenDocument) | `not applicable` | Requires ZIP. |
| `ODF` | `R--` | `ZIP` | Open Document Formula | ZIP package (OpenDocument) | `not applicable` | Requires ZIP. |
| `ODG` | `R--` | `ZIP` | Open Document Graphics | ZIP package (OpenDocument) | `not applicable` | Requires ZIP. |
| `ODI` | `R--` | `ZIP` | Open Document Image | ZIP package (OpenDocument) | `not applicable` | Requires ZIP. |
| `ODP` | `R--` | `ZIP` | Open Document Presentation | ZIP package (OpenDocument) | `not applicable` | Requires ZIP. |
| `ODS` | `R--` | `ZIP` | Open Document Spreadsheet | ZIP package (OpenDocument) | `not applicable` | Requires ZIP. |
| `ODT` | `R--` | `ZIP` | Open Document Text file | ZIP package (OpenDocument) | `not applicable` | Requires ZIP. |
| `OFR` | `R--` | `RIFF` | OptimFROG audio | audio | `not applicable` |  |
| `OGG` | `R--` | `OGG` | Ogg Vorbis audio file | audio | `not applicable` |  |
| `OGV` | `R--` | `OGG` | Ogg Video file | video / broadcast stream | `not applicable` |  |
| `OPUS` | `R--` | `OGG` | Ogg Opus audio file | audio | `not applicable` |  |
| `OTF` | `R--` | `Font` | Open Type Font | font | `not applicable` |  |
| `PAC` | `R--` | `RIFF` | Lossless Predictive Audio Compression | audio | `not applicable` |  |
| `PAGES` | `R--` | `ZIP` | Apple Pages document | ZIP package (Apple iWork) | `not applicable` | Requires ZIP. |
| `PCAP` | `R--` | `PCAP` | Packet Capture | packet capture | `not applicable` |  |
| `PCAPNG` | `R--` | `PCAP` | Packet Capture Next Generation | packet capture | `not applicable` |  |
| `PDB` | `R--` | `PDB` | Palm Database | PalmDB database / e-book | `not applicable` | Palm Database container (`Palm.pm`). |
| `PFA` | `R--` | `Font` | PostScript Font ASCII | font | `not applicable` |  |
| `PFB` | `R--` | `Font` | PostScript Font Binary | font | `not applicable` |  |
| `PLIST` | `R--` | `PLIST` | Apple Property List | config serialization | `not applicable` | Standalone Apple PLIST (`not applicable`); parser shared with `AAE`/`MODD`. |
| `POTM` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint macro-enabled template | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `POTX` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint template | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `PPAM` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint macro-enabled add-in | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `PPAX` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint add-in | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `PPSM` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint macro-enabled slideshow | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `PPSX` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint slideshow | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `PPTM` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint macro-enabled presentation | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `PPTX` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint presentation | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `PRC` | `R--` | `PDB` | Palm Database | PalmDB database / e-book | `not applicable` | Palm Database container (`Palm.pm`). |
| `R3D` | `R--` | `R3D` | Redcode RAW Video | video / broadcast stream | `not applicable` |  |
| `RA` | `R--` | `Real` | Real Audio | audio | `not applicable` |  |
| `RAM` | `R--` | `Real` | Real Audio Metafile | audio | `not applicable` |  |
| `RAR` | `R--` | `RAR` | RAR Archive | archive / disk image | `not applicable` |  |
| `RIF` | `R--` | `RIFF` | Resource Interchange File Format | generic multimedia container | `not applicable` | Generic RIFF container (still `WEBP` already done in M2). |
| `RIFF` | `R--` | `RIFF` | Resource Interchange File Format | generic multimedia container | `not applicable` | Generic RIFF container (still `WEBP` already done in M2). |
| `RM` | `R--` | `Real` | Real Media | video / broadcast stream | `not applicable` |  |
| `RMVB` | `R--` | `Real` | Real Media Variable Bitrate | video / broadcast stream | `not applicable` |  |
| `RPM` | `R--` | `Real` | Real Media Plug-in Metafile | multimedia metafile | `not applicable` | Real Media plug-in metafile. |
| `RSRC` | `R--` | `RSRC` | Mac OS Resource | OS filesystem / resource fork | `not applicable` |  |
| `RTF` | `R--` | `RTF` | Rich Text Format | rich text document | `not applicable` | Text document properties only (`RTF.pm` extracts no images). |
| `RV` | `R--` | `Real` | Real Video | video / broadcast stream | `not applicable` |  |
| `SKETCH` | `R--` | `ZIP` | Sketch design file | ZIP package (Sketch) | `not applicable` | Requires ZIP. |
| `SO` | `R--` | `EXE` | Shared Object file | executable / object / library | `not applicable` |  |
| `SWF` | `R--` | `SWF` | Shockwave Flash | multimedia / animation | `not applicable` | Adobe Shockwave Flash. |
| `THMX` | `R--` | `ZIP,FPX` | Office Open XML theme | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `TNEF` | `R--` | `TNEF` | Transport Neural Encapsulation Format | email encapsulation / torrent | `not applicable` |  |
| `TORRENT` | `R--` | `Torrent` | BitTorrent description file | email encapsulation / torrent | `not applicable` |  |
| `TS` | `R--` | `M2TS` | MPEG-2 Transport Stream | video / broadcast stream | `not applicable` |  |
| `TTC` | `R--` | `Font` | True Type Font Collection | font | `not applicable` |  |
| `TTF` | `R--` | `Font` | True Type Font | font | `not applicable` |  |
| `TXT` | `R--` | `TXT` | Text file | plain text / CSV | `not applicable` | Text-only format without images. |
| `URL` | `R--` | `LNK` | Windows shortcut URL | OS shortcut | `not applicable` |  |
| `VCARD` | `R--` | `VCard` | Virtual Card | PIM calendar / contact card | `not applicable` |  |
| `VCF` | `R--` | `VCard` | Virtual Card | PIM calendar / contact card | `not applicable` |  |
| `VNT` | `R--` | `FPX,VCard` | V-Note PIM note (Scene7 Vignette FPX already read in M2) | PIM note (VCard) | `not applicable` | V-Note text mode (`not applicable`); Scene7 Vignette FPX mode already done in M2. |
| `VOB` | `R--` | `MPEG` | Video Object | video / broadcast stream | `not applicable` |  |
| `VSDX` | `R--` | `ZIP` | Visio Diagram Document | ZIP package (Visio) | `not applicable` | Requires ZIP. |
| `WAV` | `R--` | `RIFF` | WAVeform (Windows digital audio) | audio | `not applicable` |  |
| `WEBM` | `R--` | `MKV` | Google Web Movie | video / broadcast stream | `not applicable` |  |
| `WMA` | `R--` | `ASF` | Windows Media Audio | audio | `not applicable` |  |
| `WMV` | `R--` | `ASF` | Windows Media Video | video / broadcast stream | `not applicable` |  |
| `WOFF` | `R--` | `Font` | Web Open Font Format | font | `not applicable` |  |
| `WOFF2` | `R--` | `Font` | Web Open Font Format 2 | font | `not applicable` |  |
| `WTV` | `R--` | `WTV` | Windows recorded TV show | video / broadcast stream | `not applicable` |  |
| `WV` | `R--` | `WV` | WavPack Audio | audio | `not applicable` |  |
| `WVP` | `R--` | `WV` | WavPack Audio | audio | `not applicable` |  |
| `XHTML` | `R--` | `HTML` | Extensible HyperText Markup Language | web markup document | `not applicable` | Web markup (`<meta>` tags); no image carrier. |
| `XLAM` | `R--` | `ZIP,FPX` | Office Open XML Excel macro-enabled add-in | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `XLSB` | `R--` | `ZIP,FPX` | Office Open XML Excel binary workbook | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `XLSM` | `R--` | `ZIP,FPX` | Office Open XML Excel macro-enabled workbook | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `XLSX` | `R--` | `ZIP,FPX` | Office Open XML Excel workbook | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `XLTM` | `R--` | `ZIP,FPX` | Office Open XML Excel macro-enabled template | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `XLTX` | `R--` | `ZIP,FPX` | Office Open XML Excel template | ZIP package (OOXML) | `not applicable` | Requires ZIP (encrypted OLE wrapper already handled without ZIP in `fpx.rs`). |
| `ZIP` | `R--` | `ZIP` | ZIP archive | archive container | `not applicable` | Requires ZIP. |
