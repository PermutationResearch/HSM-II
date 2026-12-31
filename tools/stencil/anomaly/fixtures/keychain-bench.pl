#!/usr/bin/perl
# Stands in for macOS's `security` in tests, which must never reach the real
# keychain: it keeps what it is given in $AGENT_CONFIG/bench-keychain.
use strict;
use warnings;

my $folder = $ENV{AGENT_CONFIG} || die "keychain-bench: AGENT_CONFIG is not set\n";
my $file = "$folder/bench-keychain";
my %kept;
if (open my $in, '<', $file) {
    while (<$in>) { chomp; my ($k, $v) = split /\t/, $_, 2; $kept{$k} = $v }
}

sub keep {
    mkdir $folder;
    open my $out, '>', "$file.$$" or die "keychain-bench: $!\n";
    print $out "$_\t$kept{$_}\n" for sort keys %kept;
    close $out;
    rename "$file.$$", $file;
}

# As `security` writes an attribute: in hex, with an escaped copy, once it has
# other than ASCII.
sub blob {
    my ($v) = @_;
    return qq("$v") unless $v =~ /[^\x20-\x7e]/;
    (my $escaped = $v) =~ s/([^\x20-\x7e])/sprintf('\\%03o', ord $1)/ge;
    return sprintf('0x%s  "%s"', uc unpack('H*', $v), $escaped);
}

sub run {
    my ($verb, @words) = @_;
    if (open my $seen, '>>', "$folder/bench-keychain.log") { print $seen "$verb\n" }
    if ($verb eq 'dump-keychain') {
        for my $name (sort keys %kept) {
            my ($service, $account) = split m{/}, $name, 2;
            # A locked keychain: the listing stops, with an error.
            if (-e "$folder/bench-keychain-locked") { print STDERR "locked\n"; return 1 }
            print qq(keychain: "bench"\nattributes:\n    "acct"<blob>=), blob($account),
              qq(\n    "svce"<blob>=), blob($service), "\n";
        }
        return 0;
    }
    my %given = ('-s' => '', '-a' => '');
    while (defined(my $w = shift @words)) { $given{$w} = shift @words if $w =~ /^-[saX]$/ }
    my $name = "$given{-s}/$given{-a}";
    if ($verb eq 'add-generic-password') {
        my $text = defined $given{-X} ? pack('H*', $given{-X}) : <STDIN>;
        chomp $text;
        $text =~ s/\n/ /g;
        $kept{$name} = $text;
        keep();
        return 0;
    }
    unless (exists $kept{$name}) { print STDERR "could not be found\n"; return 44 }
    print "$kept{$name}\n" if $verb eq 'find-generic-password';
    if ($verb eq 'delete-generic-password') { delete $kept{$name}; keep() }
    return 0;
}

if (@ARGV && $ARGV[0] eq '-i') {
    my $code = 0;
    while (my $line = <STDIN>) {
        my @words;
        push @words, defined $1 ? $1 : $2 while $line =~ /"([^"]*)"|(\S+)/g;
        $code = run(@words) if @words;
    }
    exit $code;
}
exit run(@ARGV);
