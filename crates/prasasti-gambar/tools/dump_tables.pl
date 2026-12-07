#!/usr/bin/perl
# Dumps ExifTool tag tables as JSON for the prasasti-gambar catalog generator.
#
#   perl -I sandbox/exiftool-13.64/lib crates/prasasti-gambar/tools/dump_tables.pl \
#       Image::ExifTool::Canon::Main > canon.json
#
# Every table reachable through SubDirectory entries from the named roots is
# included. A root starting with `@` names a list of conditional entries, as
# @Image::ExifTool::MakerNotes::Main, which is dumped under `lists` without
# following its subdirectories. Perl code cannot be translated here: string conversions are kept
# as source text and code references by their function name, so the Rust side
# can map each one it has ported and keep the raw value for the rest.
use strict;
use warnings;
use B ();
use JSON::PP ();
use Image::ExifTool qw(:Public);

my $exif = Image::ExifTool->new;
my (%tables, @queue);

sub code_name {
    my ($ref) = @_;
    my $gv = B::svref_2object($ref)->GV;
    return 'sub ' . $gv->STASH->NAME . '::' . $gv->NAME;
}

# a conversion: a lookup hash, a list of them, Perl source text, or a sub
sub conversion {
    my ($value) = @_;
    return undef unless defined $value;
    my $kind = ref $value;
    return { code => $value } unless $kind;
    return { code => code_name($value) } if $kind eq 'CODE';
    return { list => [ map { conversion($_) } @$value ] } if $kind eq 'ARRAY';
    if ($kind eq 'HASH') {
        my (%map, %extra);
        for my $key (keys %$value) {
            my $item = $$value{$key};
            if ($key =~ /^(BITMASK|OTHER|Notes|PrintHex|PrintString|PrintSort|SeparateTable)$/) {
                $extra{$key} = ref $item eq 'HASH'
                    ? { map { $_ => "$$item{$_}" } keys %$item }
                    : ref $item eq 'CODE' ? code_name($item) : "$item";
            } else {
                $map{$key} = "$item";
            }
        }
        return { map => \%map, %extra ? (extra => \%extra) : () };
    }
    return { code => "$value" };
}

sub field {
    my ($info, $key) = @_;
    my $value = $$info{$key};
    return undef unless defined $value;
    return ref $value eq 'CODE' ? code_name($value) : ref $value ? undef : "$value";
}

sub tag_info {
    my ($info) = @_;
    return { name => "$info" } unless ref $info eq 'HASH';
    my %out = (name => $$info{Name});
    # ProcessEditData's section size: a number, 0 for a leading int32u size,
    # or undefined for the rest of the record
    $out{size} = defined $$info{Size} ? "$$info{Size}" : 'rest' if exists $$info{Size};
    for my $key (qw(Format Count Condition Writable Groups Unknown Hidden
                    Binary Flags Priority Avoid Permanent List Mask BitShift NotIFD IsOffset
                    DataMember PrintHex Hook RawConvInv ValueConvInv PrintConvInv BitsPerWord Notes)) {
        next unless exists $$info{$key};
        my $value = $$info{$key};
        if ($key eq 'Groups') {
            $out{groups} = { map { $_ => "$$value{$_}" } keys %$value };
        } elsif ($key eq 'Flags') {
            $out{flags} = ref $value eq 'ARRAY' ? [@$value] : ref $value eq 'HASH' ? [sort keys %$value] : ["$value"];
        } elsif ($key eq 'Notes') {
            next;
        } else {
            my $text = field($info, $key);
            $out{lc $key} = $text if defined $text;
        }
    }
    $out{relist} = $$info{Relist} if ref $$info{Relist} eq 'ARRAY';
    for my $key (qw(RawConv ValueConv PrintConv)) {
        $out{lc $key} = conversion($$info{$key}) if exists $$info{$key};
    }
    if (my $sub = $$info{SubDirectory}) {
        my %dir;
        for my $key (keys %$sub) {
            my $value = $$sub{$key};
            $dir{$key} = ref $value eq 'CODE' ? code_name($value) : ref $value ? undef : "$value";
        }
        $out{subdirectory} = \%dir;
        push @queue, $$sub{TagTable} if $$sub{TagTable};
    }
    return \%out;
}

sub dump_table {
    my ($name) = @_;
    return if $tables{$name};
    my $table = Image::ExifTool::GetTagTable($name) or return;
    my %out = (tags => {});
    for my $key (qw(FORMAT FIRST_ENTRY WRITABLE IS_OFFSET DATAMEMBER
                    VARS NOTES TAG_PREFIX PRIORITY)) {
        next unless exists $$table{$key};
        my $value = $$table{$key};
        next if $key eq 'NOTES';
        $out{lc $key} = ref $value eq 'ARRAY' ? [@$value]
            : ref $value eq 'HASH' ? { map { $_ => ref $$value{$_} ? undef : "$$value{$_}" } keys %$value }
            : "$value";
    }
    for my $key (qw(PROCESS_PROC WRITE_PROC CHECK_PROC)) {
        $out{lc $key} = code_name($$table{$key}) if ref $$table{$key} eq 'CODE';
    }
    $out{groups} = { map { $_ => "$$table{GROUPS}{$_}" } keys %{ $$table{GROUPS} } }
        if $$table{GROUPS};
    $tables{$name} = \%out;
    for my $id (Image::ExifTool::TagTableKeys($table)) {
        my $info = $$table{$id};
        my @list = ref $info eq 'ARRAY' ? @$info : ($info);
        $out{tags}{$id} = [ map { tag_info($_) } @list ];
    }
}

my @roots = @ARGV or die "usage: dump_tables.pl TABLE...\n";
my %lists;
for my $root (@roots) {
    if ($root =~ /^\@(.*)/) {
        no strict 'refs';
        my $name = $1;
        (my $module = $name) =~ s/::[^:]+$//;
        eval "require $module; 1" or die "cannot load $module: $@";
        my @kept = @queue;
        $lists{$name} = [ map { tag_info($_) } @{$name} ];
        @queue = @kept;
    } else {
        push @queue, $root;
    }
}
while (my $name = shift @queue) {
    eval { dump_table($name); 1 } or warn "skipped $name: $@";
}
print JSON::PP->new->canonical->pretty->encode({ roots => \@roots, tables => \%tables, lists => \%lists });
