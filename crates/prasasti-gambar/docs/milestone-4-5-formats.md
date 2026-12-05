# milestone 4 and 5 format inventory

This document lists all ExifTool 13.64 extensions assigned to [milestone 4](README.md#milestones) (remaining writable and creatable non-camera formats) and [milestone 5](README.md#milestones) (remaining readable formats), drawn from the pinned [extension baseline](exiftool-13.64-formats.tsv) (`334` extensions total).

Non-image and non-document formats remain in the tables below so no baseline format is silently dropped; each row carries an explicit `applicable` or `not applicable` status.

## summary

| Scope | Extensions | Applicable | Not applicable | Notes |
| --- | ---: | ---: | ---: | --- |
| Milestones 1–2 (implemented) | 83 | 83 | 0 | Core still images, JXR, JP2/JXL, still HEIF/AVIF/`MIF3`, read-only rasters, FPX/OLE compound documents (`DOC`/`PPT`/`XLS`/`FLA`/`VSD`/`MAX`), and XMP/EXIF/EXV/ICC/JUMBF/C2PA sidecars. (`SVG`/`INX` XMP `CanCreate` and `VNT` VCard mode remain open edges.) |
| Milestone 3 (paused camera RAW) | 46 | 46 | 0 | Still camera RAW carriers, MakerNotes, FLIR thermal, and Canon/RAW recipes (`3FR`, `ARQ`, `ARW`, `CIFF`, `CR2`, `CR3`, `CRW`, `CS1`, `DCP`, `DCR`, `DNG`, `DR4`, `EIP`, `ERF`, `FFF`, `FLIR`, `FPF`, `GPR`, `IIQ`, `INSP`, `K25`, `KDC`, `KVAR`, `LFP`, `LFR`, `MEF`, `MOS`, `MRW`, `NEF`, `NRW`, `ORF`, `ORI`, `PEF`, `PMP`, `RAF`, `RAW`, `RW2`, `RWL`, `RWZ`, `SEQ`, `SR2`, `SRF`, `SRW`, `THM`, `VRD`, `X3F`). |
| Milestone 4 (writable / creatable) | 43 | 20 | 23 | Non-camera write/create formats: Adobe PDF/PS/EPS/PSD/InDesign, standalone MIE, vendor XMP sidecars (`NKSC`, `NXD`), and ISO BMFF / QuickTime tracks (`MSF3` + video/audio variants). |
| Milestone 5 (readable only) | 162 | 66 | 96 | Medical/scientific imaging, DjVu/ITC/PFM2, packaged documents (OOXML, ODF, iWork, EPUB, IDML, VSDX, Sketch), e-books, markup/text, photo-editor sidecars, audio, video, fonts, archives, executables, and telemetry. |
| **Total ExifTool 13.64 baseline** | **334** | **215** | **119** | Covers all `334` rows in [exiftool-13.64-formats.tsv](exiftool-13.64-formats.tsv) (`86` applicable and `119` not applicable inside milestones 4–5). |

> [!NOTE]
> A handful of read-only inputs exercised by ExifTool's test fixtures are recognized by content rather than a dedicated entry in `exiftool-13.64-formats.tsv`: generic `XML` is already read by `src/formats/sidecar.rs` (milestone 2), while non-image telemetry/executables (`GPX`, `KML`, `IGC`, `LOG`, `ELF`, `Mach-O`) fall under milestone 5 (`not applicable`).

## applicability rules

- **`applicable`** covers still and layered raster images, vector graphics, image sequence containers (`MSF3`), medical and scientific imaging formats, photo-editor adjustment sidecars, image metadata containers (`MIE`), and user-facing documents (PDF, PostScript, InDesign, Office/OOXML/ODF/iWork, Visio/Sketch, e-books, HTML/RTF/CHM/plain text).
- **`not applicable`** covers audio files, video and broadcast streams, multimedia containers (including `MOV`/`MP4` QuickTime video/audio variants even though full ExifTool parity builds BMFF track machinery in milestone 4), font/typeface binaries and font metrics, archives and disk images, compiled executables and libraries, packet captures, sports/camcorder telemetry, OS shortcuts/resource forks, PIM calendar/contact/email records, and standalone `JSON`/`PLIST` data files.
- Borderline shared containers: `ZIP` (`not applicable` as an archive) and `JSON`/`PLIST` (`not applicable` as standalone config files) supply low-level decoders needed by `applicable` formats (`DOCX`/`XLSX`/`PPTX`/`ODT`/`EPUB`/`IDML`, `ONP`, `AAE`). `PFM` collides between Portable FloatMap HDR images (`applicable`) and Printer Font Metrics; `VNT` already supports FPX Scene7 Vignette images in milestone 2, leaving only the `VCard` V-Note mode (`not applicable`) in milestone 5.

## milestone 4

Milestone 4 covers all remaining `W` (write) and `C` (create) non-camera extensions (43 total: 20 `applicable`, 23 `not applicable`). Full [deferred work](deferred.md#4-finish-the-remaining-non-camera-work) still notes generic QuickTime/MP4 track infrastructure for full ExifTool parity; under an image-and-document filter, only `MSF3` (image burst sequences) and the non-video document/image/sidecar formats are `applicable`.

### milestone 4 — applicable (20)

| Extension | R/W/C | Detector hint | Description | Category | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| `AI` | `RW-` | `PDF,PS` | Adobe Illustrator Artwork (PDF or PostScript) | vector / print document | `applicable` | Dual PDF or PS carrier. |
| `AIT` | `RW-` | `PDF,PS` | Adobe Illustrator Template (PDF or PostScript) | vector / print document | `applicable` | Dual PDF or PS carrier. |
| `EPS` | `RW-` | `EPS` | Encapsulated PostScript Format | vector / print document | `applicable` |  |
| `EPS2` | `RW-` | `EPS` | Encapsulated PostScript Format | vector / print document | `applicable` | Alias of EPS. |
| `EPS3` | `RW-` | `EPS` | Encapsulated PostScript Format | vector / print document | `applicable` | Alias of EPS. |
| `EPSF` | `RW-` | `EPS` | Encapsulated PostScript Format | vector / print document | `applicable` | Alias of EPS. |
| `IND` | `RW-` | `IND` | Adobe InDesign | page-layout document | `applicable` |  |
| `INDD` | `RW-` | `IND` | Adobe InDesign Document | page-layout document | `applicable` |  |
| `INDT` | `RW-` | `IND` | Adobe InDesign Template | page-layout document | `applicable` |  |
| `MIE` | `RWC` | `MIE` | Meta Information Encapsulation format | image metadata container | `applicable` | Standalone MIE RWC; JPEG/TIFF MIE trailers done in M2, ID3 block deferred to M5 audio. |
| `MSF3` | `RW-` | `MOV` | Multi-Sequence Format v3 | image burst sequence (BMFF) | `applicable` | ISO BMFF multi-sequence image container (`msf3`); still `MIF3` done in M2. |
| `NKSC` | `RWC` | `XMP` | Nikon Sidecar | photo edit XMP sidecar | `applicable` | Nikon Capture NX-D / NX Studio XMP sidecar. |
| `NXD` | `R-C` | `XMP` | Nikon NX-D Settings | photo edit XMP sidecar | `applicable` | Nikon NX-D XMP sidecar (create via XMP). |
| `PDF` | `RW-` | `PDF` | Adobe Portable Document Format | page document | `applicable` |  |
| `PS` | `RW-` | `PS` | PostScript | page-description document | `applicable` |  |
| `PS2` | `RW-` | `PS` | PostScript | page-description document | `applicable` | Alias of PS. |
| `PS3` | `RW-` | `PS` | PostScript | page-description document | `applicable` | Alias of PS. |
| `PSB` | `RW-` | `PSD` | Photoshop Large Document | layered raster image | `applicable` |  |
| `PSD` | `RW-` | `PSD` | Photoshop Document | layered raster image | `applicable` |  |
| `PSDT` | `RW-` | `PSD` | Photoshop Document Template | layered raster image | `applicable` |  |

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

Milestone 5 covers all remaining read-only extensions (162 total: 66 `applicable`, 96 `not applicable`), ordered alphabetically inside each applicability section.

### milestone 5 — applicable (66)

| Extension | R/W/C | Detector hint | Description | Category | Status | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| `AAE` | `R--` | `PLIST` | Apple edit information | photo edit sidecar | `applicable` | Apple Photos edit PLIST. |
| `ACR` | `R--` | `DICOM` | American College of Radiology ACR-NEMA | medical imaging | `applicable` | ACR-NEMA predecessor to DICOM. |
| `AZW` | `R--` | `PDB` | Mobipocket electronic book | e-book / Palm document | `applicable` | Kindle / Mobipocket e-book. |
| `AZW3` | `R--` | `PDB` | Mobipocket electronic book | e-book / Palm document | `applicable` | Kindle / Mobipocket e-book. |
| `CHM` | `R--` | `CHM` | Microsoft Compiled HTML format | compiled help document | `applicable` | Parsed via `EXE.pm` `ProcessCHM`. |
| `COS` | `R--` | `COS` | Capture One Settings | photo edit sidecar | `applicable` | Capture One XML settings. |
| `CSV` | `R--` | `TXT` | Comma-Separated Values | text / tabular document | `applicable` |  |
| `CZI` | `R--` | `CZI` | Zeiss Integrated Software RAW | microscopy / cryo-EM imaging | `applicable` |  |
| `DC3` | `R--` | `DICOM` | Digital Imaging and Communications in Medicine | medical imaging | `applicable` | Alias of DICM. |
| `DCM` | `R--` | `DICOM` | Digital Imaging and Communications in Medicine | medical imaging | `applicable` | Alias of DICM. |
| `DIC` | `R--` | `DICOM` | Digital Imaging and Communications in Medicine | medical imaging | `applicable` | Alias of DICM. |
| `DICM` | `R--` | `DICOM` | Digital Imaging and Communications in Medicine | medical imaging | `applicable` |  |
| `DJV` | `R--` | `AIFF` | DjVu image | scanned document image | `applicable` | Alias of DJVU. |
| `DJVU` | `R--` | `AIFF` | DjVu image | scanned document image | `applicable` | IFF-wrapped document image container. |
| `DOCM` | `R--` | `ZIP,FPX` | Office Open XML Word macro-enabled document | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `DOCX` | `R--` | `ZIP,FPX` | Office Open XML Word document | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `DOTM` | `R--` | `ZIP,FPX` | Office Open XML Word macro-enabled template | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `DOTX` | `R--` | `ZIP,FPX` | Office Open XML Word template | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `EPUB` | `R--` | `ZIP` | Electronic Publication | e-book document (ZIP) | `applicable` |  |
| `FITS` | `R--` | `FITS` | Flexible Image Transport System | scientific imaging | `applicable` | Astronomical / scientific FITS image & header. |
| `HTM` | `R--` | `HTML` | HyperText Markup Language | web document | `applicable` | Alias of HTML. |
| `HTML` | `R--` | `HTML` | HyperText Markup Language | web document | `applicable` | `<meta>` and Dublin Core document tags. |
| `IDML` | `R--` | `ZIP` | Adobe InDesign Markup Language | page-layout document (ZIP) | `applicable` |  |
| `ITC` | `R--` | `ITC` | iTunes Cover Flow | cover artwork container | `applicable` | iTunes Cover Flow wrapper embedding JPEG/PNG artwork. |
| `KEY` | `R--` | `ZIP` | Apple Keynote presentation | office document (Apple iWork ZIP) | `applicable` |  |
| `KTH` | `R--` | `ZIP` | Apple Keynote Theme | office document (Apple iWork ZIP) | `applicable` |  |
| `LIF` | `R--` | `LIF` | Leica Image File | microscopy / cryo-EM imaging | `applicable` |  |
| `MOBI` | `R--` | `PDB` | Mobipocket electronic book | e-book / Palm document | `applicable` |  |
| `MRC` | `R--` | `MRC` | Medical Research Council image | microscopy / cryo-EM imaging | `applicable` |  |
| `NEWER` | `R--` | `COS` | Capture One Settings | photo edit sidecar | `applicable` | Alias of COS. |
| `NKA` | `R--` | `NKA` | Nikon NX Studio Adjustments | photo edit sidecar | `applicable` | Nikon NX Studio adjustment sidecar. |
| `NMBTEMPLATE` | `R--` | `ZIP` | Apple Numbers Template | office document (Apple iWork ZIP) | `applicable` |  |
| `NUMBERS` | `R--` | `ZIP` | Apple Numbers spreadsheet | office document (Apple iWork ZIP) | `applicable` |  |
| `ODB` | `R--` | `ZIP` | Open Document Database | office document (OpenDocument ZIP) | `applicable` |  |
| `ODC` | `R--` | `ZIP` | Open Document Chart | office document (OpenDocument ZIP) | `applicable` |  |
| `ODF` | `R--` | `ZIP` | Open Document Formula | office document (OpenDocument ZIP) | `applicable` |  |
| `ODG` | `R--` | `ZIP` | Open Document Graphics | office document (OpenDocument ZIP) | `applicable` |  |
| `ODI` | `R--` | `ZIP` | Open Document Image | office document (OpenDocument ZIP) | `applicable` |  |
| `ODP` | `R--` | `ZIP` | Open Document Presentation | office document (OpenDocument ZIP) | `applicable` |  |
| `ODS` | `R--` | `ZIP` | Open Document Spreadsheet | office document (OpenDocument ZIP) | `applicable` |  |
| `ODT` | `R--` | `ZIP` | Open Document Text file | office document (OpenDocument ZIP) | `applicable` |  |
| `ONP` | `R--` | `JSON` | ON1 Presets | photo edit sidecar | `applicable` | ON1 JSON preset sidecar. |
| `PAGES` | `R--` | `ZIP` | Apple Pages document | office document (Apple iWork ZIP) | `applicable` |  |
| `PDB` | `R--` | `PDB` | Palm Database | e-book / Palm document | `applicable` | PalmDOC / eReader / Palm database. |
| `PFM` | `R--` | `Font,PFM2` | Portable FloatMap HDR image / Printer Font Metrics | HDR raster image (PFM2) / font metric | `applicable` | Applicable for Portable FloatMap HDR raster (`PFM2`); font-metric mode is `not applicable`. |
| `POTM` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint macro-enabled template | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `POTX` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint template | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `PPAM` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint macro-enabled add-in | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `PPAX` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint add-in | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `PPSM` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint macro-enabled slideshow | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `PPSX` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint slideshow | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `PPTM` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint macro-enabled presentation | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `PPTX` | `R--` | `ZIP,FPX` | Office Open XML PowerPoint presentation | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `PRC` | `R--` | `PDB` | Palm Database | e-book / Palm document | `applicable` | PalmDOC / eReader / Palm database. |
| `RTF` | `R--` | `RTF` | Rich Text Format | rich text document | `applicable` |  |
| `SKETCH` | `R--` | `ZIP` | Sketch design file | design document (ZIP) | `applicable` |  |
| `THMX` | `R--` | `ZIP,FPX` | Office Open XML theme | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `TXT` | `R--` | `TXT` | Text file | text / tabular document | `applicable` |  |
| `VSDX` | `R--` | `ZIP` | Visio Diagram Document | diagram document (ZIP) | `applicable` |  |
| `XHTML` | `R--` | `HTML` | Extensible HyperText Markup Language | web document | `applicable` | `<meta>` and Dublin Core document tags. |
| `XLAM` | `R--` | `ZIP,FPX` | Office Open XML Excel macro-enabled add-in | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `XLSB` | `R--` | `ZIP,FPX` | Office Open XML Excel binary workbook | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `XLSM` | `R--` | `ZIP,FPX` | Office Open XML Excel macro-enabled workbook | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `XLSX` | `R--` | `ZIP,FPX` | Office Open XML Excel workbook | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `XLTM` | `R--` | `ZIP,FPX` | Office Open XML Excel macro-enabled template | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |
| `XLTX` | `R--` | `ZIP,FPX` | Office Open XML Excel template | office document (OOXML ZIP) | `applicable` | ZIP OOXML package (encrypted OLE wrapper already in fpx.rs). |

### milestone 5 — not applicable (96)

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
| `CAP` | `R--` | `PCAP` | Packet Capture | packet capture | `not applicable` |  |
| `DFONT` | `R--` | `Font` | Macintosh Data fork Font | font | `not applicable` |  |
| `DIVX` | `R--` | `ASF` | DivX media format | video / broadcast stream | `not applicable` |  |
| `DLL` | `R--` | `EXE` | Windows Dynamic Link Library | executable / object / library | `not applicable` |  |
| `DS2` | `R--` | `DSS` | Digital Speech Standard 2 | audio | `not applicable` |  |
| `DSF` | `R--` | `DSF` | DSF Stream File | audio | `not applicable` |  |
| `DSS` | `R--` | `DSS` | Digital Speech Standard | audio | `not applicable` |  |
| `DV` | `R--` | `DV` | Digital Video | video / broadcast stream | `not applicable` |  |
| `DVR-MS` | `R--` | `ASF` | Microsoft Digital Video recording | video / broadcast stream | `not applicable` |  |
| `DYLIB` | `R--` | `EXE` | Mach-O Dynamic Link Library | executable / object / library | `not applicable` |  |
| `EXE` | `R--` | `EXE` | Windows executable file | executable / object / library | `not applicable` |  |
| `FIT` | `R--` | `FIT` | Garmin Flexible and Interoperable data Transfer | fitness / GPS activity telemetry | `not applicable` |  |
| `FLAC` | `R--` | `FLAC` | Free Lossless Audio Codec | audio | `not applicable` |  |
| `FLV` | `R--` | `FLV` | Flash Video | video / broadcast stream | `not applicable` |  |
| `GZ` | `R--` | `GZIP` | GNU ZIP compressed archive | archive / disk image | `not applicable` |  |
| `GZIP` | `R--` | `GZIP` | GNU ZIP compressed archive | archive / disk image | `not applicable` |  |
| `ICAL` | `R--` | `VCard` | iCalendar Schedule | PIM calendar / contact card | `not applicable` |  |
| `ICS` | `R--` | `VCard` | iCalendar Schedule | PIM calendar / contact card | `not applicable` |  |
| `INSV` | `R--` | `MOV` | Insta360 Video | camera video (MOV/BMFF) | `not applicable` | Insta360 MOV-based camera video. |
| `ISO` | `R--` | `ISO` | ISO 9660 disk image | archive / disk image | `not applicable` |  |
| `JSON` | `R--` | `JSON` | JavaScript Object Notation | structured data | `not applicable` | Standalone JSON (`not applicable`); parser shared with `ONP`. |
| `LA` | `R--` | `RIFF` | Lossless Audio | audio | `not applicable` |  |
| `LNK` | `R--` | `LNK` | Windows shortcut | OS shortcut | `not applicable` |  |
| `M2T` | `R--` | `M2TS` | MPEG-2 Transport Stream | video / broadcast stream | `not applicable` |  |
| `M2TS` | `R--` | `M2TS` | MPEG-2 Transport Stream | video / broadcast stream | `not applicable` |  |
| `M2V` | `R--` | `MPEG` | MPEG-2 Video | video / broadcast stream | `not applicable` |  |
| `MACOS` | `R--` | `MacOS` | MacOS ._ sidecar file | OS filesystem / resource fork | `not applicable` |  |
| `MKA` | `R--` | `MKV` | Matroska Audio | audio | `not applicable` |  |
| `MKS` | `R--` | `MKV` | Matroska Subtitle | subtitle track | `not applicable` | Matroska subtitle stream. |
| `MKV` | `R--` | `MKV` | Matroska Video | video / broadcast stream | `not applicable` |  |
| `MODD` | `R--` | `PLIST` | Sony Picture Motion metadata | camcorder video sidecar | `not applicable` | Companion metadata for AVCHD/MOD video clips. |
| `MOI` | `R--` | `MOI` | MOD Information file | camcorder video sidecar | `not applicable` | Companion metadata for AVCHD/MOD video clips. |
| `MP3` | `R--` | `MP3` | MPEG-1 Layer 3 audio | audio | `not applicable` |  |
| `MPC` | `R--` | `MPC` | Musepack Audio | audio | `not applicable` |  |
| `MPEG` | `R--` | `MPEG` | MPEG-1 or MPEG-2 audio/video | video / broadcast stream | `not applicable` |  |
| `MPG` | `R--` | `MPEG` | MPEG-1 or MPEG-2 audio/video | video / broadcast stream | `not applicable` |  |
| `MTS` | `R--` | `M2TS` | MPEG-2 Transport Stream | video / broadcast stream | `not applicable` |  |
| `MXF` | `R--` | `MXF` | Material Exchange Format | video / broadcast stream | `not applicable` |  |
| `O` | `R--` | `EXE` | Relocatable Object | executable / object / library | `not applicable` |  |
| `OFR` | `R--` | `RIFF` | OptimFROG audio | audio | `not applicable` |  |
| `OGG` | `R--` | `OGG` | Ogg Vorbis audio file | audio | `not applicable` |  |
| `OGV` | `R--` | `OGG` | Ogg Video file | video / broadcast stream | `not applicable` |  |
| `OPUS` | `R--` | `OGG` | Ogg Opus audio file | audio | `not applicable` |  |
| `OTF` | `R--` | `Font` | Open Type Font | font | `not applicable` |  |
| `PAC` | `R--` | `RIFF` | Lossless Predictive Audio Compression | audio | `not applicable` |  |
| `PCAP` | `R--` | `PCAP` | Packet Capture | packet capture | `not applicable` |  |
| `PCAPNG` | `R--` | `PCAP` | Packet Capture Next Generation | packet capture | `not applicable` |  |
| `PFA` | `R--` | `Font` | PostScript Font ASCII | font | `not applicable` |  |
| `PFB` | `R--` | `Font` | PostScript Font Binary | font | `not applicable` |  |
| `PLIST` | `R--` | `PLIST` | Apple Property List | config serialization | `not applicable` | Standalone Apple PLIST (`not applicable`); parser shared with `AAE`/`MODD`. |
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
| `RV` | `R--` | `Real` | Real Video | video / broadcast stream | `not applicable` |  |
| `SO` | `R--` | `EXE` | Shared Object file | executable / object / library | `not applicable` |  |
| `SWF` | `R--` | `SWF` | Shockwave Flash | multimedia / animation | `not applicable` | Adobe Shockwave Flash. |
| `TNEF` | `R--` | `TNEF` | Transport Neural Encapsulation Format | email encapsulation / torrent | `not applicable` |  |
| `TORRENT` | `R--` | `Torrent` | BitTorrent description file | email encapsulation / torrent | `not applicable` |  |
| `TS` | `R--` | `M2TS` | MPEG-2 Transport Stream | video / broadcast stream | `not applicable` |  |
| `TTC` | `R--` | `Font` | True Type Font Collection | font | `not applicable` |  |
| `TTF` | `R--` | `Font` | True Type Font | font | `not applicable` |  |
| `URL` | `R--` | `LNK` | Windows shortcut URL | OS shortcut | `not applicable` |  |
| `VCARD` | `R--` | `VCard` | Virtual Card | PIM calendar / contact card | `not applicable` |  |
| `VCF` | `R--` | `VCard` | Virtual Card | PIM calendar / contact card | `not applicable` |  |
| `VNT` | `R--` | `FPX,VCard` | V-Note PIM note (Scene7 Vignette FPX already read in M2) | PIM note (VCard) | `not applicable` | V-Note text mode (`not applicable`); Scene7 Vignette FPX mode already done in M2. |
| `VOB` | `R--` | `MPEG` | Video Object | video / broadcast stream | `not applicable` |  |
| `WAV` | `R--` | `RIFF` | WAVeform (Windows digital audio) | audio | `not applicable` |  |
| `WEBM` | `R--` | `MKV` | Google Web Movie | video / broadcast stream | `not applicable` |  |
| `WMA` | `R--` | `ASF` | Windows Media Audio | audio | `not applicable` |  |
| `WMV` | `R--` | `ASF` | Windows Media Video | video / broadcast stream | `not applicable` |  |
| `WOFF` | `R--` | `Font` | Web Open Font Format | font | `not applicable` |  |
| `WOFF2` | `R--` | `Font` | Web Open Font Format 2 | font | `not applicable` |  |
| `WTV` | `R--` | `WTV` | Windows recorded TV show | video / broadcast stream | `not applicable` |  |
| `WV` | `R--` | `WV` | WavPack Audio | audio | `not applicable` |  |
| `WVP` | `R--` | `WV` | WavPack Audio | audio | `not applicable` |  |
| `ZIP` | `R--` | `ZIP` | ZIP archive | archive container | `not applicable` | Standalone archive (`not applicable`); ZIP decoder shared with OOXML/ODF/iWork/EPUB/IDML. |
