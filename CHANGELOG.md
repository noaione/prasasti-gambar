# Changelog

All notable changes to this project are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/), and the
project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Fixed

- Writes files whose name is longer than about 225 bytes, instead of failing with
  "File name too long". With a backup, the name still needs room for `_original`.

## [0.0.3] - 2026-12-23

### Added

- Removes `SEAL` signatures with `SEAL:All`, from `APP8`/`APP9`, the `seAl` and
  `SEAL` chunks, `IFD0` and `XMP-seal`.
- Writes and removes JPEG comments (`Comment` or `File:Comment`), also in
  JPEG XL files made from a JPEG.
- Reads Hasselblad maker notes.
- Reads the Leaf camera back data of MOS files.
- Reads the `CIFF` data in the `APP0` segment of JPEG files from old Canon
  compacts.
- Builds the `RunTimeSincePowerUp` (Apple) and `DateCreated` (Kodak) composite
  tags.
- Reads the original decision data of the EOS 1D Mark III and relatives
  (`OriginalDecisionData`). JPEG edits that move the record now update
  `OriginalDecisionDataOffset`, so it is no longer lost.
- Reads the `[picture info]` text in the `APP12` segment of old compact
  cameras (Agfa, Epson, Olympus).
- Reads the creative filter settings of Canon cameras (`ToyCameraFilter` and the
  rest).
- Reads the movie tracks of CR3 files: the full-size JPEG, the preview, the
  sample layout and Canon's timed metadata (exposure, maker notes and lens
  correction curves).
- Reads the AF tracking history of the EOS R1, R3, R5, R6, R10 and their
  relatives instead of showing raw bytes.
- Reads the custom functions of the EOS 1D Mark III and later Canon cameras
  (`CanonCustom`).
- Reads the XML property list of Hasselblad FFF and X2D files (`PLIST:XML`).
- Reads JPEG XL images stored in TIFF and DNG strips, also inside `EXIF`
  blocks: `PreviewJXLStart`, `PreviewJXLLength` and the `PreviewJXL` image, or
  `EmbeddedJXLStart` and `EmbeddedJXLLength` for the full image. These strips
  were called `StripOffsets` and `StripByteCounts` before.
- Reads and writes JPEG XL files made from a JPEG (with a `jbrd` box) as
  ExifTool 13.70 does: the JPEG's comments, IPTC, extended XMP and trailers are
  read, edits keep the original JPEG rebuildable, and
  `JPEGReconstructionData` can be removed. Where ExifTool gets this wrong we do
  not follow it; see `docs/exiftool-bugs.md`. Files jixel writes, with the XMP
  box after the image, work too.
- Reads Photoshop notes from PSD and PSB files (`NoteCount`, `NoteAuthors`,
  `NoteTexts` and the rest), and `ClippingPathFlatness` and
  `ClippingPathFillRule` next to the clipping path name.
- Reads the `NEFInfo` block of Nikon NEF and NRW files (distortion, vignette,
  chromatic aberration and optical center shift).
- Reads and writes the XMP `dcterms` namespace (`Provenance`, `CreateDate`,
  `ModifyDate`) and the Camera Raw `AILook` tags.
- Reads the lens-correction curves of newer Canon bodies
  (`VignettingCorrParams`, `DistortionCorrAxis`, `DistortionCorrParams`).
- Adds the new FujiFilm, Sony, Canon, Nikon and Panasonic tags, values and
  lens names of ExifTool 13.70.
- Adds Panasonic RW2 `FocusPosition`, the NAD27 BLM GeoTIFF zones, the `vivo`
  ICC manufacturer and FlashPix `FilmCategory` names.

### Changed

- Clearing and stripping a JPEG, or a JPEG XL made from one, keeps its HDR gain
  map: the Ultra HDR, ISO 21496-1 or Apple image after it, with only the index
  and XMP that find it. EXIF, IPTC and comments inside the gain map go. Set
  `WriteOptions::remove_gain_maps` (`remove_gain_maps=True` in Python) to
  remove gain maps, including JPEG-HDR's ratio image and the `jhgm` box of
  JPEG XL.
- Clearing or removing tags from a bare JPEG XL codestream leaves it as it is.
  It was refused unless `wrap_jxl_codestream` was set.
- Follows ExifTool 13.70 (was 13.64).
- Writes no longer add or change XMP at a non-standard place: inside a MIE
  trailer on JPEG, TIFF or PSD files, or in a TIFF directory other than `IFD0`.
  A warning says it was left alone.
- Sony's `Shutter` maker-note tag is now `ShutterType`.
- The ETRS89 Poland CS2000 GeoTIFF zones 6 to 8 have corrected numbers.

### Fixed

- Builds `LightValue` when the `ISO` comes from a Nikon maker note.
- Takes the red and blue balance of FujiFilm RAF files from the first image, as
  ExifTool does, and lists the composite tags of Contax RAW files in its order.
- Edits `JPEG` and other files whose `EXIF` holds a maker note from more than
  Canon or Minolta; they were refused. The note keeps the camera's layout once
  every tag in it reads the same after the move. ExifTool rebuilds some notes,
  so those files are not byte-identical to its output. Notes with nested
  directories or a preview kept elsewhere are still refused.
- Edits files whose `EXIF` block holds an image in strips or tiles, such as an
  uncompressed thumbnail; they were refused.
- Clearing a `PNG`, `TIFF` or `WebP` file removes its `SEAL` signature; it was
  kept.
- Reads the Content Credentials (C2PA) of TIFF files, and clearing a TIFF file
  or deleting `JUMBF:All` removes them. They were left in the file before.
- Reads XMP rationals with a leading `+`, such as `+1/2`.
- Reads PSD layer blocks signed `8B64`, which have an 8-byte size.
- Editing the EXIF or XMP of a JPEG XL file with JPEG reconstruction data no
  longer silently breaks the reconstruction.
- Reads HEIC files from Xiaomi phones that count more item extents than they
  store.
- Adding EXIF or XMP to a HEIF or AVIF file no longer reuses the ID of an
  entity group for the new item, which broke HDR images in Safari.

## [0.0.2] - 2026-12-08

### Added

- Supports writing, editing, preserving, and removing Windows Explorer XP tags
  (`XPTitle`, `XPComment`, `XPAuthor`, `XPKeywords`, `XPSubject`) as
  little-endian UTF-16 (`UCS-2`) in `IFD0`.
- Adds write support for missing EXIF, TIFF, DNG, CinemaDNG, depth, and JPEG
  XL EXIF tags (including `ProcessingSoftware`, `DocumentName`,
  `TimeZoneOffset`, `AmbientTemperature`..`CameraElevationAngle`, EXIF 2.32+
  authorship tags such as `ImageTitle` and `Photographer`,
  `IntergraphMatrix`, `PanasonicTitle`/`2`, hex-encoded raw digests,
  `JXLDistance`/`JXLEffort`/`JXLDecodeSpeed`, and `OffsetSchema`) alongside
  signed integer, `Float`, `Double`, and floating-point rational encoding.
- Reads and writes PNG `CreationTime` (`Creation Time`), `CreateDate`
  (`create-date`), `ModDate` (`modify-date`), and `TimeStamp` textual chunks,
  exposes unrecognized PNG textual keywords, and parses `cICP`, `sCAL`,
  `sTER`, and `vpAg` chunks.

## [0.0.1] - 2026-12-07

### Added

- **Metadata editing (`prasasti-gambar`):**
  - Reads CinemaDNG SMPTE time codes and extracts DNG linearization tables
    in the same form as ExifTool.
  - Reads Print Image Matching data in camera MakerNotes and uses the raw
    frame dimensions for Minolta MRW image-size composites.
  - Converts Canon MakerNote timestamps and raw white-balance words, and
    displays numeric picture-style settings.
  - Reads FujiFilm RAF sensor metadata from the FujiIFD and RAFData
    directories, including as-shot white balance and distortion parameters.
  - Converts Pentax PEF sensor dimensions, white-balance presets and Kelvin gains.
  - Recognizes JPEG-based THM thumbnails and Insta360 INSP photos by extension.
  - Reads FLIR FPF thermal image headers and exposes their metadata in the
    `FLIR` group.
  - Rewrites EXIF, XMP, IPTC, and ICC metadata in Minolta MRW files, including
    TTW segments with a preview outside the MakerNote.
  - Reads Nikon NRW thumbnails and secondary images and converts Nikon
    white balance, retouch history, and Picture Control settings.
  - Reads Lytro LFP and LFR metadata and extracts JSON blocks and JPEG previews.
  - Reads EOS-1D RAW capture dimensions, shutter counts, focus points, and
    personal functions, and extracts Canon tone and white-balance tables.
  - Reads Kodak DCR and KDC camera metadata from KodakIFD and its text records.
  - Batch metadata workflows (`read_batch`, `rewrite_batch`, `strip_batch` on
    `prasasti_gambar.metadata` and top-level on `prasasti_gambar`, returning
    `BatchResult` per path) plus `prasasti_gambar::read_batch` and
    `rewrite_batch`.
  - Filesystem publication policies on `rewrite_path`, `strip_path`, and
    batch writes (`backup`, `overwrite`, `follow_symlinks`, alongside
    `prasasti_gambar::PathOptions`), plus writable `System:FileModifyDate`
    (set/shift/`"now"`) and Unix `System:FilePermissions`.
  - Optional `Geolocation.dat` city enrichment via
    `ReadOptions.geolocation_database` (`geolocation_database=...` in Python).
  - Expanded tag selection (`TagSelector` `location` and `document_path`
    filters, plus `Metadata.select_group`, `select_by_id`, `get_by_id`, and
    `unique_tags`), added `MetadataGroup.POST_SCRIPT`, `PDF`, and
    `PDF_UPDATE`, fixed misaligned docstrings on `ReadOptions`, and matched
    ExifTool 13.64 tie-breaking priority and XMP/XML/LensID composites.
  - In-place Python metadata edits preserve permissions and keep the original
    file when the edit reports no change.
  - Path reads can opt into filesystem pseudo-tags for the filename, size,
    timestamps and available permissions.
  - Reads ON1 preset JSON metadata and exposes embedded settings as bytes.
  - Reads Capture One settings from COS and NEWER sidecars.
  - Reads MRC image headers and FEI microscope metadata, including optional per-frame extraction.
  - Reads XML metadata from CZI and LIF microscopy images and Nikon NKA adjustments.
  - Reads iTunes Cover Flow metadata and extracts embedded artwork from ITC files.
  - Reads FITS primary headers and Portable FloatMap image metadata.
  - Reads DICOM and ACR-NEMA metadata for `ACR`, `DC3`, `DCM`, `DIC` and
    `DICM`, including implicit, big-endian and deflated datasets.
  - Reads MSF3 image sequences, including picture-track metadata. MSF3 edits
    return the same refusal as ExifTool 13.64.
  - Reads SEAL metadata in JPEG, TIFF, XMP, PNG, WebP, HEIF, AVIF, Netpbm and
    PDF.
  - Reads Olympus ORF/ORI, DNG camera profiles, Panasonic TIFF `RAW` and
    Canon 1D RAW files, typed from the TIFF header as ExifTool 13.64 does.
    Rewrites of these are refused for now. Files read as TIFF are retyped
    from their content (Sony ARQ as ARW, RAW compression values).
  - Sony ARW and SR2 files report the SR2Private, SR2SubIFD and SR2DataIFD
    tags, with the encrypted SR2SubIFD decrypted as the reference does.
  - Sony maker notes read Tag9402, LensSpec, PixelShiftInfo, Shutter and
    TiffMeteringImage as the reference does, and add the FocusDistance2
    composite. 16-bit maker-note rationals round to 7 digits.
  - Reads Canon DPP recipe data: VRD and DR4 files, and the full CanonVRD
    trailer of CRW files (edit data, DR4 records, IHL previews and XMP),
    under the CanonVRD family 0 group as ExifTool 13.64 does.
  - Reads CanonVRD trailers after JPEG, PSD and TIFF-based files (CR2
    included: trailers are now read after every TIFF-based file) and the
    CanonVRD block inside MIE files.
  - Nikon maker-note prints with a sign (`%+.2f`, such as FlashLevel and
    the FineTuneOpt values) now print as ExifTool does.
  - Reads FLIR thermal images: standalone FFF files (FileType FLIR), the
    first frame of SEQ sequences, and the FLIR APP1 segments of JPEG files,
    with every record ExifTool 13.64 reads (raw thermal image, camera and
    Planck values, measurements, palette, text, GPS, MeterLink and more)
    and the PeakSpectralSensitivity composite. A FLIR GPS record also gives
    Composite:GPSPosition.
  - TIFF reads no longer stop IFD0 at a HasselbladXML value that runs past
    the end of the file (Hasselblad FFF): like ExifTool, they warn
    "[minor] Error reading value ..." and read the rest of IFD0 and IFD1.
    The warnings a TIFF read gives for skipped entries are now reported.
  - TIFF reads extract the AFCP_IPTC block (tag 0x8568) as a numbered IPTC
    group.
  - Composite:LightValue is no longer computed from a list ISO (XMP's
    `exif:ISOSpeedRatings`), matching ExifTool's structured output.
  - Canon maker notes of newer bodies (CR3) now read like ExifTool 13.64:
    ImageUniqueID and LensSerialNumber in hex, BatteryType without its
    length prefix, the LensInfo counters as numbers, MPUVersion, RollAngle
    and PitchAngle in degrees, TimeZone as `+hh:mm`, ExitPupilCode, and
    values such as Clarity or AFConfigTool that ExifTool prints as
    themselves. Ricoh InternalSerialNumber is now hex too.
  - Maker-note values that ExifTool marks `PrintHex` print their unknown
    values in hex (`Unknown (0x1b)`), as ExifTool does, in every vendor.
  - Sony SRF files report the SRF0 to SRF6 maker-note directories, decrypted
    as the reference does, with SRF6's image tags under `EXIF:SRF6`.
  - Samsung SRW files read the Samsung maker notes, decrypting the
    encrypted integer fields with the camera's key, and their PreviewIFD,
    both SubIFDs, LensID and `WB_RGGBLevels` as the reference does.
  - GoPro `.gpr` files report FileType GPR rather than DNG, as the reference
    does.
  - Builds composites in ExifTool's pass order, with LensID from the
    vendor lens tables, the Canon composites, `RedBalance`/`BlueBalance` and
    `CFAPattern`.
  - Pure-Rust metadata reader, rewriter, stripper, and sidecar creator in
    `crates/prasasti-gambar` with ExifTool 13.64 parity across EXIF, XMP (including
    Extended XMP, structures, lists, lang-alt, and shifts), IPTC-IIM,
    Photoshop IRB, ICC profiles, JUMBF/C2PA manifests, trailers (`MIE`,
    `AFCP`, `FotoStation`, `PhotoMechanic`, `Vivo`, plus Google, OnePlus, and
    Samsung trailer reads), composites, and camera MakerNotes. Writable
    Photoshop resources (`CopyrightFlag`, `URL`, `GlobalAngle`,
    `GlobalAltitude`, thumbnails, resolution, `PhotoshopQuality`) and JFIF
    density.
  - Native read and write support across JPEG (`MPO`, `JPS`), Classic TIFF,
    DNG (self-contained private data), HD Photo / JPEG XR, PNG / APNG / MNG /
    JNG, GIF, WebP, Photoshop (`PSD`/`PSB`/`PSDT`), standalone `MIE` (also
    creatable), InDesign (`IND`/`INDD`/`INDT`), PostScript/EPS (`PS`, `EPS`,
    DOS EPS), PDF (and Illustrator `AI`/`AIT` in PDF form, written as
    reversible incremental updates), JPEG 2000 (`JP2`/`JPH`/`JPM`), JPEG XL (container and
    wrapped codestreams), HEIF / HEIC / AVIF / SlimHEIF (`mini`), FLIF, Netpbm
    (`PBM`/`PGM`/`PPM`), and sidecars (`XMP`, `EXIF`, `EXV`, `ICC`, `MIE`, Nikon `NKSC`/`NXD`), including
    `Edit::ClearAll` and `Edit::ClearExcept` (`ClearExif`, `JUMBF:All`,
    `Trailer:All`) and read-only extraction for legacy rasters, camera RAW,
    XML/SVG/INX, and OLE2/FlashPix compound documents.
- **Python metadata API (`prasasti_gambar.metadata`):**
  - High-level bindings (`read`, `read_path`, `rewrite`, `rewrite_path`,
    `strip`, `strip_path`, `has_foreign_icc`, `has_foreign_icc_path`,
    `create_sidecar`, also top-level on `prasasti_gambar`) with `Metadata`,
    `Tag`, `Diagnostic`, `Rational`, `TagSelector`, `Edit` (including
    `Edit.clear_all()`, `Edit.clear_except(...)`, and `Edit.clear_exif()`),
    `EditPlan`, `ReadOptions`, `WriteOptions`, `WriteReport`, `WriteResult`,
    enums (`MetadataGroup`, `MetadataByteOrder`, `SidecarFormat`,
    `EditOutcome`, `KeepIcc`), atomic in-place path rewrites with
    `preserve_timestamps=True`, and `MetadataError` subclasses without
    importing Pillow or NumPy.
