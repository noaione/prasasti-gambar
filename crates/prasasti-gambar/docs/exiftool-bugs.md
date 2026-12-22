# exiftool bugs we do not copy

ExifTool is the reference, but not where it is wrong. Each entry was reproduced
with the version named and says what we expect instead, which is what
`prasasti-gambar` does. Add an entry when porting turns up another one.

## JPEG XL with JPEG reconstruction data (`jbrd`), 13.70

The expected result of an edit is the one ExifTool's own notes promise: it works
as on the JPEG, and `djxl` rebuilds the edited JPEG. So the test of our output
is that `djxl` gives the same bytes as our JPEG writer gives for the original
JPEG.

The shims that let ExifTool use the `brotli` command in place of the Perl
modules change nothing below.

| what ExifTool does | how to reproduce | expected, and what we do |
|---|---|---|
| Corrupts the file when an edit changes nothing: the saved `jbrd`, `Exif` and `xml ` boxes are written as type then length. It reports success | `-XMP-dc:Creator=` on `t/images/JXL3.jxl` | Leave the file as it is |
| Never finishes reading a `jbrd` box that ends early: past the end every marker reads as `0xc0`, so the end marker never comes | cut the `jbrd` box of `JXL3.jxl` short | Report damaged data. Removing `JPEGReconstructionData` still works |
| Drops Adobe APP14 on `-all=`, which changes how the colours of the JPEG decode. The same edit on the JPEG keeps it | `-all=` on a JPEG with APP14 | Clear what clearing the JPEG clears |
| Moves comments before the APP segments, so JFIF no longer follows the start of the image, and new EXIF misses the JFIF resolution | `-Artist=me` on a JPEG with JFIF and a comment | Keep every segment where it was |
| Leaves MPF image offsets and AFCP positions wrong, as it computes them on a JPEG without the scan | `-Artist=me` on `tests/data/jbrd-mpf.jxl` or `jbrd-afcp.jxl` | Offsets that are right in the rebuilt JPEG |
| Drops a new tag without a word when removing the data from a file without that box | `-JPEGReconstructionData= -Artist=me` on `tests/data/jbrd-afcp.jxl` | Create the box |
| Fails with `XMP format error` when removing the data moves some extended XMP into the box | `-JPEGReconstructionData=` on a transcode of `t/images/ExtendedXMP.jpg` | One XMP packet with both parts |
| Keeps `xmpNote:HasExtendedXMP` after moving the extension into the box | `-JPEGReconstructionData=` on a transcode of `t/images/Google.jpg` | No pointer to an extension that is gone |

## MPF offsets in a plain JPEG, 13.70

| what ExifTool does | how to reproduce | expected, and what we do |
|---|---|---|
| Leaves `MPImageStart` where the other images were when an edit moves them | `-Artist=me` on `tests/data/mpf-three.jpg` | Offsets that point at the images |

## offsets in the `EXIF` of a HEIC file, 13.70

| what ExifTool does | how to reproduce | expected, and what we do |
|---|---|---|
| Counts the position of the `EXIF` item twice in offset tags such as `StripOffsets` and `PreviewJXLStart`, so they can point past the end of the file and `-PreviewJXL` fails with `Error reading PreviewJXL from file` | a HEIC made by `heif-enc` from a JPEG with a JPEG XL strip in IFD1 | The position of the data in the file, and the preview |

## JPEG XL reconstruction data: behaviour we keep, but say out loud

Removing `JPEGReconstructionData` leaves a plain JPEG XL file, which has no
place for IPTC, comments, other APP segments or a trailer. ExifTool drops them
silently. We drop them too and return a warning.

## lists in a property list under `-struct`, 13.70

| what ExifTool does | how to reproduce | expected, and what we do |
|---|---|---|
| Keeps only the last item of a `PLIST` list with `-struct`; without it every item is there | `-struct -j -PLIST:all` on a Hasselblad `FFF`, or on any `.plist` with an array of numbers | Every item |
