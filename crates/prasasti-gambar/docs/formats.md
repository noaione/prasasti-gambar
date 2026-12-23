# supported formats

Every file format, container variant, trailer, and sidecar currently handled by
`prasasti-gambar`, verified against the format detectors and writers in `src/formats/`.

## writable formats

All writable formats support metadata reading, targeted edits (`Edit::set`,
`Edit::remove`, `Edit::add_items`, `Edit::remove_items`, `Edit::copy`),
whole-file stripping (`Edit::clear_all`), selective stripping
(`Edit::clear_except`), and metadata-family removal (`Edit::ClearExif`,
`JUMBF:All`, `Trailer:All`) subject to the format rules noted below.

SEAL attributes are readable from JPEG APP8/APP9, TIFF IFD0, XMP, PNG, WebP,
HEIF, AVIF, Netpbm comments and PDF trailer comments. They are exposed in
the `XML:SEAL` group.

### still images and containers

| Format | Identifiers / Extensions | Read | Write | Metadata & Notes |
| --- | --- | --- | --- | --- |
| JPEG | `JPG`, `JPEG`, `MPO`, `JPS` | Yes | Yes | `EXIF`, `IPTC`, `Photoshop` IRB, `XMP` / `ExtendedXMP`, `ICC_Profile`, `JFIF`/`JFXX` (writable density, created unless `APP14:Adobe` is present), `MPF`, `JUMBF`/`C2PA`, `FPXR` (read), `APP0`–`APP15`, `COM`, trailers (`MIE`, `AFCP`, `FotoStation`, `PhotoMechanic`, `Vivo`, `OnePlus`, `Google`, `Samsung`). Keeps `APP14:Adobe` and HDR gain maps on `ClearAll`, unlike ExifTool: the JPEG-HDR ratio image (`HDR_RI` in `APP11`) and the Ultra HDR, ISO 21496-1 or Apple image after the JPEG. `WriteOptions::remove_gain_maps` removes them, and deleting `Trailer:All` or `MPF:All` removes the image. Apple's older method also needs maker-note values, which are cleared with EXIF |
| Classic TIFF | `TIF`, `TIFF` (`II*\0`, `MM\0*`) | Yes | Yes | `IFD0`–`IFD1`–`SubIFD` `EXIF`, `GPS`, `Interop`, `XMP` (`0x02bc`), `IPTC` (`0x83bb`), `Photoshop` (`0x8649`), `ICC_Profile` (`0x8773`), `GeoTIFF`, trailers (`MIE`, `AFCP`, `FotoStation`, `PhotoMechanic`, `Vivo`). Preserves image strips/tiles and structural IFD0 entries |
| Adobe DNG | `DNG` | Yes | Partial | Rewrites `EXIF`, `XMP`, `IPTC`, and `ICC_Profile` when DNG private data is self-contained; refuses `ClearExif`, `ClearAll`, and `ClearExcept` |
| HD Photo / JPEG XR | `HDP`, `JXR`, `WDP` | Yes | Partial | Reads and writes metadata across `EXIF`, `XMP`, `IPTC`, `Photoshop`, and `ICC`; refuses `ClearExif`, `ClearAll`, and `ClearExcept` |
| PNG / APNG | `PNG`, `APNG` | Yes | Yes | `eXIf`/`zxIf`, `tEXt`/`zTXt`/`iTXt` (including XMP & ImageMagick raw profiles), `iCCP`, `tIME`, `pHYs`, `gAMA`, `cHRM`, `sRGB`, `caBX` (JUMBF). Animated frames (`acTL`/`fcTL`/`fdAT`) preserved verbatim |
| MNG / JNG | `MNG`, `JNG` | Yes | Yes | Shares PNG chunk metadata reader and writer (`tEXt`/`zTXt`/`iTXt`, `iCCP`, `tIME`, `eXIf`, `caBX`) |
| GIF | `GIF` (`GIF87a`, `GIF89a`) | Yes | Yes | `Comment` (`0x21 0xfe`), `PlainText`, `XMP`, `ICC`, `JUMBF`, MIDI control/songs (read). Adding metadata to `GIF87a` upgrades the header to `GIF89a` |
| WebP | `WEBP` (`RIFF`/`VP8X`) | Yes | Yes | `EXIF`, `XMP`, `ICCP`, `C2PA` (JUMBF); updates `VP8X` flags and `RIFF` size while preserving lossy, lossless, alpha, and animation frames |
| JPEG 2000 | `JP2`, `JPH`, `JPM` | Yes | Yes | `Exif` UUID, `IPTC` UUID, `XMP` UUID, `xml ` box, `colr` ICC color specification (kept on `ClearAll` to match ExifTool), `jumb`/`brob` (JUMBF). Fragmented `JPX` and bare `J2C`/`JPC` codestreams are read-only |
| JPEG XL | `JXL` (ISOBMFF container & bare codestream) | Yes | Yes | Container: `Exif`, `xml ` (XMP), `brob`-compressed boxes, `jumb`, and codestream `ICC_Profile`. Bare codestreams (`FF 0A`) rewrite when `WriteOptions::wrap_jxl_codestream` is enabled. In a file made from a JPEG (`jbrd`), edits work as on the JPEG and keep it rebuildable; `JPEGReconstructionData` can be removed. The ICC profile stays in the codestream, also for the rebuilt JPEG. `jhgm` gain maps are kept unless `WriteOptions::remove_gain_maps` is set. See [exiftool bugs we do not copy](exiftool-bugs.md) |
| HEIF / HEIC / AVIF | `HEIC`, `HEIF`, `HIF`, `AVIF`, `MIF3` (`items` & `Mini`) | Yes | Yes | Primary and secondary item `Exif` and `XMP` (uncompressed and zlib-compressed); `SlimHEIF` `mini` header orientation, `Exif`, `XMP`, and `Icc` chunks; item properties, pixel aspect ratio, clean aperture, grid/tile layout preserved |
| FLIF | `FLIF` | Yes | Yes | `eXif`, `eXmp`, and `iCCP` chunks (`flate2` deflate-compressed) |
| Photoshop | `PSD`, `PSB`, `PSDT` | Yes | Yes | Image resources (`EXIF` `0x0422`, `IPTC` `0x0404`, `XMP` `0x0424`, `ICC_Profile` `0x040f`, writable `Photoshop` tags), header and layer tags (names, blend modes, opacities, colours, sections, IDs, modify dates), trailers (`MIE`, `AFCP`, `FotoStation`, `PhotoMechanic`). Layers and image data are copied verbatim |
| InDesign | `IND`, `INDD`, `INDT` | Yes | Yes | The XMP stream among the contiguous objects. Every edit goes to XMP; the stream is never deleted (`ClearAll` leaves an empty packet), and the objects are re-padded to a whole 4096-byte page |
| PostScript | `PS`, `EPS` (and `PS2`, `PS3`, `EPS2`, `EPS3`, `EPSF`), DOS EPS, PostScript `AI` | Yes | Yes | DSC comments (`PostScript` group), embedded `XMP` (rewritten in place), `Photoshop` IRB with `IPTC` and `EXIF`, and `ICC_Profile` hex blocks; creates missing blocks like the reference. DOS EPS TIFF previews are rewritten with the EXIF edits. Refuses documents older than DSC 3.0 |
| PDF | `PDF`, PDF `AI`/`AIT` | Yes | Yes | The Info dictionary (`PDF` group), the catalog, pages, signatures and usage rights, `XMP` metadata streams, page `ICC_Profile`s, Photoshop resources, Illustrator PostScript and C2PA manifests; xref tables and streams, object streams, the Flate/LZW/ASCIIHex/ASCII85 filters and the standard security handler (RC4, AES-128, AES-256) with an empty user password. Writes Info and XMP as an incremental update that `PDF-update:All` reverts; AES output uses a deterministic IV |
| MIE | `MIE` | Yes | Yes | Every document's MIE groups, with `EXIF`, `IPTC`, `ICC_Profile` and `XMP` in `Meta`. Creatable through `SidecarFormat::Mie`; refuses `ClearAll` and `MIE:All` removal |
| Netpbm | `PBM`, `PGM`, `PPM` | Yes | Yes | Reads dimensions, `MaxVal`, and `#` comments; writes and clears header `Comment` |

### trailers and sidecars

| Format | Identifiers / Extensions | Read | Write | Create | Notes |
| --- | --- | --- | --- | --- | --- |
| XMP sidecar | `XMP` | Yes | Yes | Yes | Packeted (`<?xpacket?>`) and wrapperless RDF/XML XMP packets |
| Nikon sidecars | `NKSC`, `NXD` | Yes | Yes | Yes | `NKSC` is identified by its extension in `read_path` and `NXD` by its `BASIC_PARAM` namespace. Edits to the XMP form match ExifTool 13.70 under both extensions. Creation uses the XMP sidecar writer |
| EXIF sidecar | `EXIF` (`ExifMeta` / standalone EXIF TIFF) | Yes | Yes | Yes | Refuses deleting the entire sidecar on `ClearExif`/`ClearAll` |
| EXV sidecar | `EXV` (`\xff\x01Exiv2`) | Yes | Yes | Yes | Holds any JPEG-writable metadata segment (`EXIF`, `IPTC`, `XMP`, `ICC`, etc.) |
| ICC profile | `ICC`, `ICM` | Yes | Yes | Yes | Refuses deleting the entire profile unless `ICC_Profile` is kept via `ClearExcept` |
| MIE trailer | `MIE` (appended to JPEG or TIFF) | Yes | Yes | No | Full group read/write (`Doc`, `Meta`, GPS, camera, image, thumbnail, compressed/stacked docs) |
| Soft-edit trailers | `AFCP`, `FotoStation`, `PhotoMechanic`, `Vivo` | Yes | Yes | No | Reads all groups; edits IPTC/soft-edit tags and deletes via `Trailer:All` or `ClearAll` |

## read-only formats

These formats are identified and have their headers, metadata blocks, previews,
and derived composite tags extracted, and return `Error::UnsafeRewrite` on
write/strip attempts.

### raster, bitmap, HDR, and layered formats

| Format | FileType / Extensions | Metadata Read |
| --- | --- | --- |
| BMP / DIB | `BMP`, `DIB` | DIB header dimensions, compression, resolution, linked/embedded color profile data |
| ICO / CUR | `ICO`, `CUR` | Icon/cursor directory counts, dimensions, bit depth, hotspots, embedded PNG headers |
| PCX | `PCX` | Version, encoding, dimensions, DPI, plane count |
| BPG | `BPG` | Header dimensions, color format, alpha/animation flags, embedded `EXIF`, `XMP`, `ICC` |
| PGF | `PGF` | Header properties and embedded `EXIF`/`XMP`/palette metadata |
| Radiance HDR | `HDR` (`RGBE`) | Format, exposure, gamma, orientation, comments, software tags |
| OpenEXR | `EXR` | Multipart attributes, display/data windows, channels, compression, chromaticities |
| GIMP | `XCF` | Dimensions, color mode, precision, GIMP comments/parasites (`EXIF`/`IPTC`/`XMP`/`ICC`) |
| DPX | `DPX` | Big/little-endian film/TV/user headers, timecodes, pixel geometry |
| MIFF | `MIFF` | ImageMagick header key-value properties and embedded `EXIF`/`IPTC`/`XMP`/`ICC` profiles |
| XISF | `XISF` | XML header metadata, FITS keywords, flattened and structured properties |
| WordPerfect Graphics | `WPG` | WPG1/WPG2 header records and dimensions |
| PaintShop Pro | `PSP` | Extended creator block tags, dimensions, bit depth, resolution |
| Kodak PhotoCD | `PCD` | Image Pac header metadata, specifications, orientation |
| Sony PMP | `PMP` | DSC-F1 proprietary camera header tags (make, shutter, aperture, zoom, flash) |
| Apple PICT | `PICT` | PICT v1/v2 frame headers and QuickTime image preview opcode payloads |
| QuickTime Image | `QTIF` (`qtif`) | Image description atoms, color profile (`colr`) atoms |
| Multi-Sequence Format v3 | `MSF3` (`msf3`) | Primary image metadata, picture-track headers and timing. ExifTool 13.70 refuses writes to this brand. |
| iTunes Cover Flow | `ITC` | Library and track IDs, artwork metadata and embedded image bytes |
| Zeiss Integrated Software RAW | `CZI` | Version, file GUIDs, XML block and flattened microscopy tags |
| Leica Image File | `LIF` | UTF-16 XML header and timestamps |
| Nikon NX Studio Adjustments | `NKA` | Embedded adjustment XML |
| Medical Research Council image | `MRC` | Image dimensions, cell and density fields, labels and FEI1/FEI2 metadata. `ReadOptions::extract_mrc_frames` reads every extended frame header |
| Capture One Settings | `COS`, `NEWER` | XML settings and binary color corrections |
| ON1 Presets | `ONP` | Preset JSON metadata and opaque embedded settings |
| FITS | `FITS` | Primary-header cards, commentary and continued strings |
| Portable FloatMap | `PFM` | Dimensions, color space and byte order |
| DICOM and ACR-NEMA | `ACR`, `DC3`, `DCM`, `DIC`, `DICM` | DICOM tags and registered UID names. Reads preamble-free ACR-NEMA and explicit, implicit, big-endian and deflated datasets. Pixel data is exposed as a binary tag within the metadata budget |
| BigTIFF | `BTF` (`II+\0`, `MM\0+`) | 64-bit IFD directory tags and embedded `EXIF`/`XMP`/`IPTC`/`ICC` |
| Bare JPEG 2000 codestream | `J2C`, `JPC` | Image/codestream dimensions and `CME` comment markers (Latin & binary) |
| Fragmented JPX | `JPX` | JPX boxes and `Exif`/`XMP`/`IPTC`/`colr`/`jumb` metadata |

### camera raw and makernotes

| Format | FileType / Extensions | Notes |
| --- | --- | --- |
| Canon CR3 | `CR3` | ISO BMFF Canon `CMT1`–`CMT4` EXIF/GPS/MakerNotes, `CNOP`, `THMB` and `PRVW` previews, movie tracks with the full-size JPEG and `CTMD` metadata, XMP |
| Canon CIFF | `CRW` | CIFF records, Canon MakerNotes, `CanonVRD` trailer, composite fallbacks |
| FLIR thermal images | `FLIR` (`FFF`), `SEQ` | FFF/AFF headers and records: raw thermal image (TIFF-wrapped when little-endian), embedded image, camera and Planck values, measurements, palette, text and parameters, audio, PiP, GPS and MeterLink; the first SEQ frame. The same records come from the FLIR APP1 segments of JPEG files |
| Canon DPP recipes | `VRD`, `DR4` | CanonVRD edit data (Ver1, StampTool, Ver2, DLO), DR4 directories, IHL previews and XMP; read-only for now |
| FujiFilm RAF | `RAF` | RAF header, raw image directories, embedded JPEG preview and EXIF |
| Minolta MRW | `MRW` | Segment readers (`PRD`, `TTW`, `WBG`, `RIF`), EXIF and Minolta MakerNotes |
| Sigma X3F | `X3F` | Foveon header, property list, preview directory metadata |
| Kyocera RAW | `RAW` | Proprietary header tags and embedded maker metadata |
| TIFF-based RAW identifiers | `CR2`, `NEF`, `NRW`, `ARW`, `SRF`, `SR2`, `PEF`, `ERF`, `MEF`, `K25`, `KDC`, `DCR`, `3FR`, `FFF`, `IIQ`, `MOS`, `SRW`, `RW2`, `RWL` | Extension-aware `FileType` and vendor tag decoding; camera RAW/MakerNote writes remain paused under [Milestone 3](milestone-3-formats.md) (`RW2`/`RWL` explicitly refused) |

MakerNote decoding is also active inside JPEG and TIFF for Canon, Nikon
(including D2Hs encrypted lens/white-balance tables and D70 previews), Sony
(including Cyber-shot PIC notes), Pentax, Olympus, Panasonic, FujiFilm, Minolta,
Sigma, Kodak, Ricoh, Sanyo, Casio, JVC, Motorola, GE, FLIR, Apple, and Samsung.

### xml and compound binary documents

| Format | FileType / Extensions | Metadata Read |
| --- | --- | --- |
| XML & markup documents | `SVG`, `INX`, `XML` | SVG metadata & embedded C2PA/JUMBF manifests, InDesign `INX` CDATA XMP packets, generic XML/RDF exports |
| Compound Binary (OLE2) | `FPX`, `DOC`, `DOT`, `PPT`, `PPS`, `POT`, `XLS`, `XLA`, `XLT`, `VSD`, `FLA`, `VNT`, `RVT`, `MAX` | OLE summary/document property sets, FlashPix image/extension/transform streams & previews, Word FIB/comments/save history, Flash `FLA`, Scene7 Vignette `VNT` embedded image metadata & `ICC`, Revit `BasicFileInfo`, recursive embedded subdocuments |
