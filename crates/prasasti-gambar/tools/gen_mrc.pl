#!/usr/bin/perl
# perl -Isandbox/exiftool-13.64/lib crates/prasasti-gambar/tools/gen_mrc.pl > crates/prasasti-gambar/src/formats/mrc/fei.rs
use strict;
use warnings;
use Image::ExifTool::MRC;

my %tags = %Image::ExifTool::MRC::FEI12;
my %formats = (
    'int8u' => 'U8', 'int32u' => 'U32', 'int64u' => 'Timestamp',
    'double' => 'Double', 'string[16]' => 'Text16', 'string[80]' => 'Text80',
);
print "// Generated from ExifTool 13.64 by tools/gen_mrc.pl.\n\n";
print "use super::{Field, Kind};\n\n";
print "#[rustfmt::skip]\npub(super) const FIELDS: &[Field] = &[\n";
for my $offset (sort { $a <=> $b } grep { /^\d+$/ } keys %tags) {
    my $tag = $tags{$offset};
    my $kind = $formats{$tag->{Format}} or die "Unexpected format";
    my $name = $tag->{Name};
    $kind = 'Days' if $name eq 'TimeStamp';
    $kind = 'Mask' if $name =~ /^Bitmask/;
    my $mask = $tag->{Condition} ? ($tag->{Condition} =~ /(0x[0-9a-f]+)$/i)[0] : 0;
    my $print = $tag->{PrintConv};
    my $labels = ref $print eq 'HASH'
        ? join(', ', map { qq{($_, "$print->{$_}")} } sort { $a <=> $b } keys %$print)
        : '';
    print qq{    Field($offset, "$name", Kind::$kind, $mask, &[$labels]),\n};
}
print "];\n";
