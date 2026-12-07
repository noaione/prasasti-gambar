#!/usr/bin/perl
# Dumps ExifTool's XMP tag tables as JSON for tools/gen_xmp_catalog.py.
#
#   perl -I sandbox/exiftool-13.64/lib crates/prasasti-gambar/tools/dump_xmp.pl > xmp.json
#
# Every namespace table reachable from XMP::Main is loaded, its structures
# are flattened as ExifTool does, and each tag carries the property path
# ExifTool writes it at. Perl code is kept as source text or a sub name.
use strict;
use warnings;
use B ();
use JSON::PP ();
use Image::ExifTool qw(:Public GetTagTable);
use Image::ExifTool::XMP;
require 'Image/ExifTool/WriteXMP.pl';

sub code {
    my ($value) = @_;
    return undef unless defined $value;
    my $kind = ref $value;
    return "$value" unless $kind;
    if ($kind eq 'CODE') {
        my $gv = B::svref_2object($value)->GV;
        return 'sub ' . $gv->STASH->NAME . '::' . $gv->NAME;
    }
    return { map { $_ => "$$value{$_}" } grep { !ref $$value{$_} } keys %$value }
        if $kind eq 'HASH';
    return [ map { code($_) } @$value ] if $kind eq 'ARRAY';
    return "$value";
}

# the namespaces known before any table is loaded; loading registers more
my %namespaces = %Image::ExifTool::XMP::nsURI;
my (%seen, @tables, @queue);
push @queue, 'Image::ExifTool::XMP::Main';
while (my $name = shift @queue) {
    next if $seen{$name}++;
    my $table = GetTagTable($name) or next;
    push @tables, $name if $name ne 'Image::ExifTool::XMP::Main';
    for my $id (Image::ExifTool::TagTableKeys($table)) {
        my $info = $$table{$id};
        next unless ref $info eq 'HASH' and $$info{SubDirectory};
        my $sub = $$info{SubDirectory}{TagTable};
        push @queue, $sub if $sub;
    }
}

my @out;
for my $name (@tables) {
    my $table = GetTagTable($name);
    next unless $$table{GROUPS} and ($$table{GROUPS}{0} // '') eq 'XMP';
    Image::ExifTool::XMP::AddFlattenedTags($table);
    my @tags;
    for my $id (sort(Image::ExifTool::TagTableKeys($table))) {
        my $info = $$table{$id};
        next unless ref $info eq 'HASH';
        my $path = eval { Image::ExifTool::XMP::GetPropertyPath($info) };
        my $struct = $$info{Struct};
        push @tags, {
            id => "$id",
            name => $$info{Name},
            writable => code($$info{Writable}),
            has_writable => exists $$info{Writable} ? 1 : 0,
            list => code($$info{List}),
            flat => defined $$info{Flat} ? 0 + $$info{Flat} : undef,
            avoid => $$info{Avoid} ? 1 : 0,
            not_writable => (defined $$info{Writable} and !$$info{Writable}) ? 1 : 0,
            protected => $$info{Protected} ? 1 : 0,
            resource => $$info{Resource} ? 1 : 0,
            value_conv => code($$info{ValueConv}),
            value_conv_inv => code($$info{ValueConvInv}),
            print_conv => code($$info{PrintConv}),
            print_other => ref $$info{PrintConv} eq 'HASH' ? code($$info{PrintConv}{OTHER}) : undef,
            print_bitmask => ref $$info{PrintConv} eq 'HASH' ? code($$info{PrintConv}{BITMASK}) : undef,
            binary => $$info{Binary} ? 1 : 0,
            raw_join => $$info{RawJoin} ? 1 : 0,
            path => $path,
            struct => $struct ? 1 : 0,
            struct_type => ref $struct eq 'HASH' ? $$struct{TYPE} : undef,
            struct_namespace => ref $struct eq 'HASH' ? $$struct{NAMESPACE} : undef,
            struct_name => ref $struct eq 'HASH'
                ? ($$struct{STRUCT_NAME} // 'XMP ' . ($$struct{NAMESPACE} // '')) : undef,
            root => $$info{RootTagInfo} ? "$$info{RootTagInfo}{TagID}" : undef,
        };
    }
    push @out, {
        table => $name,
        namespace => $$table{NAMESPACE},
        group1 => $$table{GROUPS}{1},
        writable => $$table{WRITABLE} ? 1 : 0,
        tags => \@tags,
    };
}

print JSON::PP->new->canonical->pretty->encode({
    tables => \@out,
    namespaces => \%namespaces,
    # structures register their own namespaces as they are loaded
    loaded_namespaces => \%Image::ExifTool::XMP::nsURI,
});
