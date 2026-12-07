#!/usr/bin/perl
# Run with the pinned ExifTool 13.64 lib directory on Perl's @INC.
# perl -Isandbox/exiftool-13.64/lib crates/prasasti-gambar/tools/gen_dicom.pl > crates/prasasti-gambar/src/formats/dicom/catalog.rs
use strict;
use warnings;
use Image::ExifTool::DICOM;

sub quote {
    my ($text) = @_;
    $text =~ s/([\\"])/\\$1/g;
    return qq{"$text"};
}

my %tags = %Image::ExifTool::DICOM::Main;
my @keys = sort grep { /^[0-9A-Fx]{4},[0-9A-Fx]{4}$/ } keys %tags;

sub info {
    my ($tag) = @_;
    my $entry = $tags{$tag};
    my ($name, $vr, $binary) = ref $entry eq 'HASH'
        ? ($entry->{Name}, $entry->{VR} || '  ', $entry->{Binary})
        : ($entry, '  ', 0);
    return sprintf '(b%s, %s, %s)', quote($vr), quote($name), $binary ? 'true' : 'false';
}

print "// Generated from the ExifTool 13.64 DICOM tables by tools/gen_dicom.pl.\n\n";
print "pub(super) type TagInfo = (&'static [u8; 2], &'static str, bool);\n\n";
print "#[rustfmt::skip]\n";

print "pub(super) const TAGS: &[(u32, TagInfo)] = &[\n";
for my $tag (grep { !/x/ } @keys) {
    (my $id = $tag) =~ s/,//;
    print "    (0x$id, ", info($tag), "),\n";
}
print "];\n\n";
print "#[rustfmt::skip]\n";

print "pub(super) const WILDCARDS: &[(u32, u32, TagInfo)] = &[\n";
for my $pattern ('HHxx,HHHH', 'HHHH,HHxx', 'HHHH,HHxH', 'HHHH,xxxH', 'HHHH,xxxx') {
    (my $regex = $pattern) =~ s/H/[0-9A-F]/g;
    for my $tag (grep { /^$regex$/ } @keys) {
        (my $id = $tag) =~ s/,//;
        (my $mask = $id) =~ tr/0-9A-Fx/FFFFFFFFFFFFFFFF0/;
        $id =~ s/x/0/g;
        print "    (0x$id, 0x$mask, ", info($tag), "),\n";
    }
}
print "];\n\n";

print "#[rustfmt::skip]\n";

print "pub(super) const UIDS: &[(&str, &str)] = &[\n";
for my $uid (sort keys %Image::ExifTool::DICOM::uid) {
    print "    (", quote($uid), ", ", quote($Image::ExifTool::DICOM::uid{$uid}), "),\n";
}
print "];\n";
