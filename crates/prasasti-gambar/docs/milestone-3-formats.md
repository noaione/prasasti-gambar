# milestone 3 format inventory

This document lists all `46` camera RAW and camera-specific extensions assigned to [milestone 3](README.md#milestones) (in progress, see [handoff](handoff.md) and [deferred work](deferred.md)), together with their current implementation state and applicability filter in `prasasti-gambar`.

Out of the `46` milestone 3 formats, `45` are `applicable` and `1` is `not applicable` (`EIP`, because it requires a ZIP container). Still camera carriers finished in milestones 1–2 (`JPG`, `MPO`, `TIF`) are covered separately, while non-RAW camera video containers (`360`, `CRM`, `GLV`, `INSV`, `LRF`, `LRV`, `MODD`, `MOI`, `MQV`) and photo-editor sidecars (`AAE`, `COS`, `NEWER`, `NKA`, `NKSC`, `NXD`, `ONP`) are tracked under milestones 4–5 in [milestone-4-5-formats.md](milestone-4-5-formats.md).

## summary

| Implementation status | Extensions | Applicable | Not applicable | Scope |
| --- | ---: | ---: | ---: | --- |
| `implemented (read + write)` | 3 | 3 | 0 | Conformance-tested reads and metadata rewrites (`CR2`, `DNG`, `THM`), with MakerNote/optics composites (`DNG_DEFERRED`) and [native-raw.tsv](native-raw.tsv) variants remaining. |
| `implemented (read-only)` | 15 | 15 | 0 | Dedicated parsers and conformance read coverage (`CR3`, `CRW`/`CIFF`, `FLIR`, `FPF`, `IIQ`, `LFP`/`LFR`, `NEF`, `PMP`, `RAF`, `RW2`, `SEQ`, `SRF`, `X3F`); RAW writes refused or unverified. |
| `partial` | 24 | 24 | 0 | `DR4`, `INSP`, `MRW`, `RAW`, `VRD`, the `RAW_TYPES` TIFF aliases and the header-typed `ARQ`, `DCP`, `GPR`, `ORF` and `ORI`. Camera trailers and RAW write policies remain open. |
| `not implemented` | 4 | 3 | 1 | Unhandled RAW/video containers (`CS1`, `RWZ`, `KVAR`), plus ZIP-packaged `EIP` (`not applicable`). |
| **Total milestone 3** | **46** | **45** | **1** | Matches the `46` paused milestone 3 extensions counted in [milestone-4-5-formats.md](milestone-4-5-formats.md). |

> [!NOTE]
> Embedded vendor MakerNote tables are generated for 20 vendors under `src/makernotes/` (Apple, Canon, Casio, FLIR, FujiFilm, GE, JVC, Kodak, Minolta, Motorola, Nikon, Olympus, Panasonic, Pentax, Ricoh, Samsung, Sanyo, Sigma, Sony, plus CanonRaw, MinoltaRaw, and PhaseOne). Remaining gaps across implemented formats include encrypted Nikon offset tables, the creative filters of newer Canon bodies (`CR3_DEFERRED`), M-RAW/FujiIFD/RAFData in `RAF`, and the [34 native RAW samples](native-raw.tsv).

## formats by status

### implemented — read and write (3)

| Extension | R/W/C | Carrier | Description | Implementation | Implementation status | Applicability | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `CR2` | `RW-` | TIFF (`CR\x02\0`) | Canon RAW 2 format | `formats/tiff.rs, exif/write.rs` | `implemented (read + write)` | `applicable` | Read (`CanonRaw.cr2`) and EXIF/XMP/IPTC/ICC writes with MakerNote relocation pass; `DNG_DEFERRED` composites and `native-raw.tsv` (`1230.cr2`, `2102.cr2`) open. |
| `DNG` | `RW-` | TIFF (`0xc612` tag) | Digital Negative | `formats/tiff.rs, exif/write.rs` | `implemented (read + write)` | `applicable` | Read (`DNG.dng`, `ThumbnailTIFF`/`PreviewTIFF`, `MakN`) and writes pass for self-contained private data; non-self-contained `0xc634`, `DNG_DEFERRED`, and `3978.dng`/`7317.dng` open. |
| `THM` | `RW-` | JPEG | DCF thumbnail | `formats/jpeg/mod.rs` | `implemented (read + write)` | `applicable` | JPEG metadata editing matches ExifTool under the THM alias and preserves the scan. |

### implemented — read-only (15)

| Extension | R/W/C | Carrier | Description | Implementation | Implementation status | Applicability | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `CIFF` | `RW-` | CIFF (`HEAPCCDR`/`HEAPJPGM`) | Camera Image File Format | `formats/crw.rs, makernotes/canonraw` | `implemented (read-only)` | `applicable` | Detected by magic via `crw.rs` and reported as `CRW`; writes refused. |
| `CR3` | `RW-` | ISO BMFF (`ftypcrx `) | Canon RAW 3 format | `formats/cr3.rs` | `implemented (read-only)` | `applicable` | `ftyp`, Canon `uuid` (`CNCV`/`CMT1`–`CMT4`/`THMB`), XMP and preview `uuid`, movie tracks, `CTMD` and `mdat` (`CanonRaw.cr3`, `4659.cr3`, `8964.cr3`); creative filters (`CR3_DEFERRED`) open; writes refused. |
| `CRW` | `RW-` | CIFF (`HEAPCCDR`/`HEAPJPGM`) | Canon RAW format | `formats/crw.rs, makernotes/canonraw` | `implemented (read-only)` | `applicable` | CIFF heap, `canonraw` table, and the CanonVRD trailer (edit data, IHL, XMP) tested (`CanonRaw.crw`); writes refused; `2073.crw` matches. |
| `FLIR` | `R--` | FLIR | FLIR File Format | `formats/flir.rs, makernotes/flir` | `implemented (read-only)` | `applicable` | FFF header and every record ProcessFLIR reads (raw thermal image with its TIFF header, embedded image, camera, measurement, palette, text, parameter, audio, paint, PiP, GPS and MeterLink records) match on a synthetic little-endian file (`tests/data/thermal.fff`); the same reader takes FLIR APP1 segments in JPEG (`FLIR.jpg`). Writes are refused, as in ExifTool. |
| `FPF` | `R--` | FPF | FLIR Public Image Format | `formats/fpf.rs` | `implemented (read-only)` | `applicable` | Thermal image headers and write refusal match on `FLIR.fpf`. |
| `IIQ` | `RW-` | TIFF (`RAW_TYPES`) | Phase One Intelligent Image Quality RAW | `formats/tiff.rs, makernotes/phaseone` | `implemented (read-only)` | `applicable` | Phase One header, `phaseone` vendor, `ThumbnailTIFF`/`PreviewTIFF` tested (`PhaseOne.iiq`); Phase One write policy unimplemented/untested; `8010.iiq` matches. |
| `LFP` | `R--` | LFP | Lytro Light Field Picture | `formats/lytro.rs` | `implemented (read-only)` | `applicable` | Grouped reads, JSON extraction and write refusal match on `Lytro.lfp`. |
| `LFR` | `R--` | LFP | Lytro Light Field Picture | `formats/lytro.rs` | `implemented (read-only)` | `applicable` | Reads as LFP, including embedded JPEG extraction. |
| `NEF` | `RW-` | TIFF (`RAW_TYPES`) | Nikon (RAW) Electronic Format | `formats/tiff.rs, makernotes/nikon` | `implemented (read-only)` | `applicable` | Nikon Capture offsets, `PreviewIFD`, `JpgFromRaw`/`PreviewImage` tested (`Nikon.nef`); dynamic encrypted layouts and NEF writes open; `5227.nef` matches. |
| `PMP` | `R--` | PMP (`0x7c` + JPEG) | Sony DSC-F1 Cyber-Shot PMP | `formats/pmp.rs` | `implemented (read-only)` | `applicable` | Sony DSC-F1 header and embedded JPEG tested (`Sony.pmp`); read-only in ExifTool too. |
| `RAF` | `RW-` | RAF (`FUJIFILMCCD-RAW `) | FujiFilm RAW Format | `formats/raf.rs, makernotes/fujifilm` | `implemented (read-only)` | `applicable` | Header, JPEG EXIF/preview, `RAF`/`RAF2`, FujiIFD and RAFData reads match on `FujiFilm.raf`, `2726.raf` and `3918.raf`. M-RAW and writes remain open. |
| `RW2` | `RW-` | Panasonic TIFF (`IIU\0`) | Panasonic RAW 2 | `formats/tiff.rs, exif/panasonic_raw.rs` | `implemented (read-only)` | `applicable` | `PanasonicRaw` IFD0, `WBInfo`/`DistortionInfo`, `JpgFromRaw` read tested (`Panasonic.rw2`); writes refused (`WriteJpgFromRaw`/`PatchRawDataOffset` pending); `7010.rw2` matches; `CameraIFD` open. |
| `SRF` | `R--` | TIFF (`RAW_TYPES`) | Sony RAW Format | `formats/tiff.rs, makernotes/sony` | `implemented (read-only)` | `applicable` | The SRF0-SRF6 maker-note chain decrypts and reads as the reference; `1351.srf` matches. Writes are refused (ExifTool: "Can't write SRF files", ours an UnsafeRewrite error). |
| `SEQ` | `R--` | FLIR | FLIR image Sequence | `formats/flir.rs, makernotes/flir` | `implemented (read-only)` | `applicable` | The first frame of an AFF or FFF sequence (AFF1/AFF5 sensor records) matches on `tests/data/thermal.seq`; later frames need ExtractEmbedded, as in ExifTool. A `.seq` FFF file is typed SEQ by the reference's sub-type rule. |
| `X3F` | `RW-` | X3F (`FOVb`) | Sigma RAW format | `formats/x3f.rs, makernotes/sigma` | `implemented (read-only)` | `applicable` | Properties, embedded JPEG EXIF/MakerNotes, `JpgFromRaw`/`PreviewImage` tested (`Sigma.x3f`, `SigmaDP2.x3f`); writes deferred; `1116.x3f` matches. |

### partial (19)

| Extension | R/W/C | Carrier | Description | Implementation | Implementation status | Applicability | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `3FR` | `RW-` | TIFF (`RAW_TYPES`) | Hasselblad RAW format | `formats/tiff.rs` | `partial` | `applicable` | Extension typed in `RAW_TYPES`; `2851.3fr` matches; ExifTool 13.70 writes 3FR, ours are unverified. |
| `ARW` | `RW-` | TIFF (`RAW_TYPES`) | Sony Alpha RAW format | `formats/tiff.rs, exif/mod.rs` | `partial` | `applicable` | Extension typed in `RAW_TYPES` with IFD0 `0x201`/`0x202` `PreviewImage` pointer; SR2Private and the decrypted SR2SubIFD read; `1582.arw` matches; Sony RAW writes open. |
| `DCR` | `R--` | TIFF (`RAW_TYPES`) | Kodak Digital Camera RAW | `formats/tiff.rs, exif/kodak.rs` | `partial` | `applicable` | The Kodak DCS760C `1347.dcr` matches grouped reads and expansion-table extraction. Other DCR variants remain unverified. |
| `ERF` | `RW-` | TIFF (`RAW_TYPES`) | Epson Raw Format | `formats/tiff.rs` | `partial` | `applicable` | Extension typed in `RAW_TYPES`; `2680.erf` matches; Epson RAW writes open. |
| `FFF` | `RW-` | TIFF (`RAW_TYPES`) / FLIR | Hasselblad Flexible File Format (TIFF) / FLIR thermal (FLIR) | `formats/tiff.rs, formats/flir.rs` | `partial` | `applicable` | Hasselblad TIFF mode typed in `RAW_TYPES` (`1640.fff` open); a FLIR thermal `FFF` (magic `FFF\0`) reads as FileType FLIR (see the `FLIR` row). Hasselblad writes unimplemented. |
| `INSP` | `RW-` | JPEG | Insta360 Picture | `formats/jpeg/mod.rs` | `partial` | `applicable` | The INSP alias and ordinary EXIF edits match ExifTool. The Insta360 camera trailer remains open. |
| `K25` | `R--` | TIFF (`RAW_TYPES`) | Kodak DC25 RAW | `formats/tiff.rs` | `partial` | `applicable` | Extension typed in `RAW_TYPES`; untested against Kodak DC25 fixtures. |
| `KDC` | `R--` | TIFF (`RAW_TYPES`) | Kodak Digital Camera RAW | `formats/tiff.rs, exif/kodak.rs` | `partial` | `applicable` | Grouped reads match on the Kodak DC120 `2338.kdc`. Newer `KDC_IFD` and other KDC layouts remain open. |
| `MEF` | `RW-` | TIFF (`RAW_TYPES`) | Mamiya (RAW) Electronic Format | `formats/tiff.rs` | `partial` | `applicable` | Extension typed in `RAW_TYPES`; Mamiya RAW writes and fixtures open. |
| `MOS` | `RW-` | TIFF (`RAW_TYPES`) | Creo Leaf Mosaic | `formats/tiff.rs` | `partial` | `applicable` | Extension typed in `RAW_TYPES`; Leaf RAW writes and `3196.mos` open. |
| `MRW` | `RW-` | MRW (`\0MRM`) | Minolta RAW format | `formats/mrw.rs, makernotes/minoltaraw` | `partial` | `applicable` | TTW metadata reads and rewrites match on `Minolta.mrw` and `7795.mrw`. PRD, WBG and RIF edits remain open. |
| `NRW` | `RW-` | TIFF (`RAW_TYPES`) | Nikon RAW (2) | `formats/tiff.rs, exif/mod.rs` | `partial` | `applicable` | Grouped reads and both extracted image payloads match on `3381.nrw`. Nikon Coolpix RAW writes remain open. |
| `PEF` | `RW-` | TIFF (`RAW_TYPES`) | Pentax (RAW) Electronic Format | `formats/tiff.rs` | `partial` | `applicable` | Extension typed in `RAW_TYPES`; Pentax RAW writes and `2239.pef` open. |
| `RAW` | `RW-` | Kyocera (`ARECOYK`) / Panasonic TIFF | Panasonic RAW (TIFF) / Kyocera Contax N Digital RAW (RAW) | `formats/kyocera.rs` | `partial` | `applicable` | Kyocera Contax N Digital read tested (`KyoceraRaw.raw`); Panasonic TIFF-based `RAW` (`RW-`, `2282.raw`) is typed from its header and matches; writes refused. |
| `RWL` | `RW-` | Panasonic TIFF (`IIU\0`) | Leica RAW | `formats/tiff.rs, exif/mod.rs` | `partial` | `applicable` | Typed in `RAW_TYPES`, `IIU\0` Leica branch handled, writes refused; `2811.rwl` matches. |
| `SR2` | `RW-` | TIFF (`RAW_TYPES`) | Sony RAW Format 2 | `formats/tiff.rs, exif/mod.rs` | `partial` | `applicable` | Extension typed in `RAW_TYPES` with IFD0 `0x201`/`0x202` `PreviewImage` pointer; SR2Private and the decrypted SR2SubIFD read; `3221.sr2` matches; Sony writes open. |
| `SRW` | `RW-` | TIFF (`RAW_TYPES`) | Samsung RAW format | `formats/tiff.rs, makernotes/samsung` | `partial` | `applicable` | Samsung Type2 maker notes (with the encrypted integer fields), the PreviewIFD, both SubIFDs and LensID read as the reference; `3668.srw` matches. Samsung RAW writes open. |
| `DR4` | `RWC` | DR4 | Canon VRD version 4 Recipe | `formats/canon_vrd.rs, makernotes/canonvrd` | `partial` | `applicable` | The DR4 directory, its header and the tone-curve, gamma, crop, stamp and dust sub-tables read as the reference (`CanonVRD.dr4`). DR4 writes and creation (`RWC`) open. |
| `VRD` | `RWC` | VRD | Canon VRD Recipe Data | `formats/canon_vrd.rs, formats/crw.rs, makernotes/canonvrd` | `partial` | `applicable` | Standalone VRD files and the CRW trailer read the edit data (Ver1, StampTool, Ver2, DLO), DR4 edit records, IHL blocks and XMP as the reference (`CanonVRD.vrd`, a synthetic DR4 and IHL record). CanonVRD trailers in JPEG, PSD, TIFF-based files and MIE read the same. VRD writes (`RWC`) open. |

### other format entries (9)

| Extension | R/W/C | Carrier | Description | Implementation | Implementation status | Applicability | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `ARQ` | `RW-` | TIFF | Sony Alpha Pixel-Shift RAW format | `formats/tiff.rs, exif/mod.rs` | `partial` | `applicable` | Read as ARW once SetARW names it, as the reference does; `3255.arq` matches; writes follow the ARW policy. |
| `CS1` | `RW-` | PSD | Sinar CaptureShop 1-Shot RAW | `—` | `not implemented` | `applicable` | Sinar CaptureShop 1-shot RAW uses PSD container (waits for M4 PSD + Sinar support). |
| `DCP` | `RW-` | TIFF | DNG Camera Profile | `formats/tiff.rs, exif/mod.rs` | `partial` | `applicable` | Typed from the `IIRC`/`MMCR` header and read as TIFF; `DCP` profile tables open, writes refused. |
| `EIP` | `R--` | ZIP | Capture One Enhanced Image Package | `—` | `not implemented` | `not applicable` | Capture One Enhanced Image Package requires a ZIP container. |
| `GPR` | `RW-` | TIFF / DNG | General Purpose RAW | `formats/tiff.rs` | `partial` | `applicable` | In `RAW_TYPES` and kept over the DNGVersion override, as the reference does; `2908.gpr` matches; writes follow the TIFF path. |
| `KVAR` | `R--` | KVAR | Kandao Video Asset Resource | `—` | `not implemented` | `applicable` | Kandao Video Asset Resource. |
| `ORF` | `RW-` | Olympus TIFF (`IIRO`) | Olympus RAW format | `formats/tiff.rs, exif/mod.rs` | `partial` | `applicable` | Typed from the `IIRO`/`IIRS`/`MMOR` header and read; `1799.orf` matches; writes refused. |
| `ORI` | `RW-` | Olympus TIFF (`IIRO`) | Olympus RAW format | `formats/tiff.rs, exif/mod.rs` | `partial` | `applicable` | Read as ORF; `2857.ori` matches; writes refused. |
| `RWZ` | `R--` | RWZ | Rawzor compressed image | `—` | `not implemented` | `applicable` | Rawzor compressed RAW wrapper. |
