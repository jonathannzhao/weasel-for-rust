# English words, and words that are partly Chinese, with how often they are written among Chinese ones.
#   perl english.pl <fineweb.words.tsv> <wanxiang en.dict.yaml> <wanxiang mixed.dict.yaml> <syllables> > smart_pinyin.english.txt
# Counted in the Chinese part of FineWeb 2 (test split, ODC-By 1.0; https://huggingface.co/datasets/HuggingFaceFW/fineweb-2), each
# spelling apart; words that are rare there, and those that are partly Chinese, come from the dictionaries of 万象拼音
# (https://github.com/amzxyz/rime_wanxiang, CC BY 4.0). What is Pinyin (TA, Li, Beijing) is left out unless it is a usual
# English word as well (can, long, women); <syllables> is a list of all that there are.
use strict; use warnings; use utf8; use open qw(:std :utf8);
my ($web, $english, $mixed, $syllables) = @ARGV; my (%n, %known, %usual);
open my $f, "<", $syllables or die "$syllables: $!"; my $s = join "|", sort { length $b <=> length $a } map { chomp; $_ } <$f>; my $pinyin = qr/^(?:$s)+$/;
open $f, "<", $english or die "$english: $!"; while (<$f>) { my ($w, $letters, $k) = split /\t/; $usual{lc $w} = 1 if $k && $k =~ /^\d+$/ && $k >= 500 && $w =~ /^[a-z]+$/ }
$usual{$_} = 1 for qw(nasa siri nike temu bilibili);
# what nobody types who writes to somebody: from advertisements for gambling and worse, and pieces of addresses
my %no = map { $_ => 1 } qw(ta av sm ntn aspx htm href nbsp amp quot bbin porn sex xxx casino jav qvod carib);
open $f, "<", $web or die "$web: $!";
while (<$f>) { chomp; my ($w, $n, @forms) = split /\t/; next if length $w < 2 || $w !~ /^[a-z]+$/ || $no{$w} || length $w > 20 || ($w =~ $pinyin && !$usual{$w} && $w !~ /^(?:ai|a[eiou]|e[ai]|ou?)$/);
  $known{$w} = $n; next if $n < 2;
  for (split / /, join ' ', @forms) { my ($form, $k) = /^(.+):(\d+)$/ or next; next if $k < 2 || $k < 0.03 * $n; $n{$form} += $k } }
# the rest by how often they are used in English: together as many as a tenth of the others
open $f, "<", $english or die "$english: $!"; my (%rare, $all);
while (<$f>) { chomp; my ($w, $letters, $k) = split /\t/; next unless $k && $k =~ /^\d+$/ && $w =~ /^[A-Za-z]{2,20}$/; next if $no{lc $w} || $n{$w} || $k < 20 || (lc $w =~ $pinyin && !$usual{lc $w}); $rare{$w} = $k; $all += $k }
my $web_total = 0; $web_total += $_ for values %n;
for (keys %rare) { my $c = 0.1 * $web_total * $rare{$_} / $all; $n{$_} = $c if $c >= 0.02 && !$n{lc $_} }
my @lines = map { sprintf "%s\t%.4g", $_, $n{$_} } keys %n;
open $f, "<", $mixed or die "$mixed: $!";
while (<$f>) { chomp; my ($w, $p) = split /\t/; next unless $p && $w =~ /\p{Han}/ && $w =~ /[A-Za-z]/ && $w !~ /[0-9]/;
  use Unicode::Normalize; my $l = lc NFD($p); $l =~ s/u\x{308}/v/g; $l =~ s/[^a-z]//g; push @lines, "$w\t1\t$l" if length $l >= 3 && length $l <= 20 }
print "$_\n" for sort { (split /\t/, $b)[1] <=> (split /\t/, $a)[1] || $a cmp $b } @lines;
