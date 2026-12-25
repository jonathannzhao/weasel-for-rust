#!/usr/bin/perl
# Adds our own colors to the weasel.yaml of the official Weasel, and makes them the ones to begin with. All its own schemes stay.
#   perl tools/look.pl < weasel.yaml > data/weasel.yaml
# Eight colors, each for light and for dark. The settings program finds them by their names: ours_<color>_<light|dark>.
use strict; my $yaml = do { local $/; <STDIN> }; $yaml =~ s/\r//g;
my %start = (
  color_scheme => 'ours_blue_light', font_face => '"Microsoft YaHei UI, Segoe UI Emoji"', label_font_face => '"Segoe UI"', comment_font_face => '"Microsoft YaHei UI"',
  font_point => 13, label_font_point => 10, comment_font_point => 10, label_format => '"%s"', hover_type => 'hilite', paging_on_scroll => 'true',
  min_width => 96, border_width => 1, margin_x => 14, margin_y => 12, spacing => 13, candidate_spacing => 12, hilite_spacing => 9,
  round_corner => 7, corner_radius => 12, shadow_radius => 12, shadow_offset_x => 0, shadow_offset_y => 4,
);
for my $k (keys %start) { $yaml =~ s/^(  {1,3}$k:)[^\n]*/$1 $start{$k}/m or die "no $k" }
$yaml =~ s/^(    hilite_padding:)[^\n]*/$1 6\n    hilite_padding_x: 9\n    hilite_padding_y: 6/m or die 'no hilite_padding';
$yaml =~ s/^(  color_scheme:[^\n]*\n)/$1  color_scheme_dark: ours_blue_dark\n/m or die;
$yaml =~ s/^(show_notifications: )/# a mark beside words that the neural network has brought to the first place\nshow_network: true\n$1/m or die;
my @colors = ([blue => '晴蓝', '2f6bed', '4c82ff'], [teal => '青碧', '0c8f86', '1fb5a9'], [green => '新绿', '2b9348', '45b864'], [amber => '琥珀', 'c96f04', 'e8912a'],
  [red => '朱红', 'd3403a', 'ee5f57'], [pink => '桃粉', 'd4458a', 'ee6aa7'], [violet => '堇紫', '6d55e4', '8b76ff'], [ink => '水墨', '2b2f38', '5a6272']);
my $new = '';
for (@colors) {
  my ($id, $name, $light, $dark) = @$_;
  my $mix = sub { my ($a, $b, $t) = @_; my @a = map hex, $a =~ /../g; my @b = map hex, $b =~ /../g; join '', map { sprintf '%02x', $a[$_] + ($b[$_] - $a[$_]) * $t + .5 } 0 .. 2 };
  for my $m ([light => $light, 'ffffff', '1c1f26', '8a91a0', 'e2e5eb', '2e1c2438'], [dark => $dark, '22252c', 'eceef2', '8b93a3', '383d47', '80000000']) {
    my ($mode, $accent, $back, $text, $dim, $line, $shadow) = @$m; my $soft = $mix->($back, $accent, $mode eq 'light' ? .12 : .28);
    $new .= "  ours_${id}_$mode:\n    name: $name" . ($mode eq 'light' ? '' : '·夜') . "\n    author: Rust 小狼毫\n    color_format: argb\n" . join '', map { "    $_->[0]: 0x$_->[1]\n" }
      [back_color => "ff$back"], [border_color => "ff$line"], [shadow_color => $shadow], [text_color => "ff$dim"], [hilited_text_color => "ff" . ($mode eq 'light' ? $accent : $mix->($accent, 'ffffff', .45))],
      [hilited_back_color => "00$soft"], [hilited_shadow_color => '00000000'], [candidate_text_color => "ff$text"], [candidate_back_color => "00$back"], [candidate_shadow_color => '00000000'],
      [label_color => "ff$dim"], [comment_text_color => "ff$dim"], [hilited_candidate_text_color => 'ffffffff'], [hilited_candidate_back_color => "ff$accent"], [hilited_candidate_shadow_color => '00000000'],
      [hilited_label_color => 'c8ffffff'], [hilited_comment_text_color => 'd8ffffff'], [hilited_mark_color => '00000000'], [nextpage_color => "00$dim"], [prevpage_color => "00$dim"];
  }
}
$yaml =~ s/^preset_color_schemes:\n/$&$new/m or die 'no schemes';
print $yaml;
