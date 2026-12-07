#!/usr/bin/perl
# Dumps the Composite tables of the named ExifTool modules as JSON for
# tools/gen_composites.py: each tag's name, Require, Desire and Inhibit
# entries by index, and its Priority.
#
#   perl -I sandbox/exiftool-13.64/lib crates/prasasti-gambar/tools/dump_composites.pl Exif Canon
use strict;
use warnings;
use JSON::PP ();

my %out;
for my $module (@ARGV) {
    eval "require Image::ExifTool::$module; 1" or die $@;
    no strict 'refs';
    my $table = \%{"Image::ExifTool::${module}::Composite"};
    for my $key (sort keys %$table) {
        my $info = $$table{$key};
        next unless ref $info eq 'HASH' and $key ne 'GROUPS';
        my %entry = (name => $$info{Name} || $key);
        for my $kind (qw(Require Desire Inhibit)) {
            my $tags = $$info{$kind};
            next unless defined $tags;
            $tags = { 0 => $tags } unless ref $tags;
            $entry{lc $kind} = { %$tags };
        }
        $entry{priority} = $$info{Priority} if defined $$info{Priority};
        $out{$module}{$key} = \%entry;
    }
}
print JSON::PP->new->canonical->encode(\%out);
