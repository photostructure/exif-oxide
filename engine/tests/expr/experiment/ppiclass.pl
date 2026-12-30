#!/usr/bin/env perl
# Classify Perl expression strings with PPI (CPAN; not needed by the tests):
# L0_pure_expr and L0h_expr_with_helper are the single-expression candidates
# of the milestone-1 expression experiment. From the architecture analysis
# (opus-work/ppiclass.pl), extended to write each string's level.
# Usage: ppiclass.pl STRINGS.json LEVELS.json  (STRINGS: [[text, count], ...])
use strict; use warnings; use JSON::PP; use PPI;
my $d = do { local $/; open my $h, '<:raw', $ARGV[0] or die; JSON::PP->new->latin1->decode(<$h>) };
my %level_of; my %builtin_ok = map { $_ => 1 } qw(sprintf int abs exp log sqrt hex oct length substr defined uc lc ucfirst join split unpack pack ord chr not and or eq ne lt gt le ge cmp x undef reverse);
my (%lvl, %lvlsites, %why, %fn, @samples);
my %re = (look => 0, backref => 0, named => 0, total_re => 0, code_in_re => 0, posix => 0);
for my $p (@$d) {
  my ($txt, $n) = @$p;
  my $doc = PPI::Document->new(\$txt);
  my @reasons;
  if (!$doc) { push @reasons, 'unparsed'; }
  else {
    my @stmts = grep { $_->isa('PPI::Statement') } $doc->schildren;
    push @reasons, 'multi' if @stmts > 1;
    push @reasons, 'my' if $doc->find_first('PPI::Statement::Variable');
    push @reasons, 'compound' if $doc->find_first('PPI::Statement::Compound');
    push @reasons, 'return' if $doc->find_first(sub { $_[1]->isa('PPI::Token::Word') and $_[1]->content eq 'return' });
    push @reasons, 'subst' if $doc->find_first('PPI::Token::Regexp::Substitute');
    push @reasons, 'tr' if $doc->find_first('PPI::Token::Regexp::Transliterate');
    push @reasons, 'block' if $doc->find_first(sub { $_[1]->isa('PPI::Structure::Block') });
    for my $w (@{ $doc->find('PPI::Token::Word') || [] }) {
      my $c = $w->content;
      next if $builtin_ok{$c};
      my $next = $w->snext_sibling;
      my $prev = $w->sprevious_sibling;
      next if $prev && $prev->isa('PPI::Token::Operator') && $prev->content eq '->' ; # method name, counted below
      if ($c =~ /::/ or ($next && $next->isa('PPI::Structure::List'))) { $fn{$c}++; push @reasons, 'helper'; }
      elsif ($c =~ /^(map|grep|foreach|for|if|unless|while|my|return|local|eval|sub|last|next|qw|wantarray|ref|push|pop|shift|splice|keys|values|exists|delete|sort|scalar|index|rindex|lcfirst|sin|cos|atan2|pos|getpwuid|getgrgid|localtime|gmtime|time)$/) { push @reasons, "kw:$c"; }
    }
    for my $op (@{ $doc->find('PPI::Token::Operator') || [] }) {
      if ($op->content eq '->') { my $m = $op->snext_sibling; if ($m && $m->isa('PPI::Token::Word')) { $fn{'->'.$m->content}++; push @reasons, 'method'; } }
    }
    for my $r (@{ $doc->find('PPI::Token::Regexp') || [] }) {
      $re{total_re}++;
      my $c = $r->content;
      $re{look}++ if $c =~ /\(\?[=!<]/;
      $re{backref}++ if $c =~ /\\[1-9]/;
      $re{named}++ if $c =~ /\(\?</ && $c !~ /\(\?<[=!]/;
      $re{code_in_re}++ if $c =~ /\(\?\{/ or $c =~ /\$\w/;
    }
  }
  my %r = map { $_ => 1 } @reasons;
  my $level;
  if ($r{unparsed}) { $level = 'unparsed' }
  elsif (!@reasons) { $level = 'L0_pure_expr' }
  elsif (!grep { !/^(helper|method)$/ } keys %r) { $level = 'L0h_expr_with_helper' }
  elsif (!grep { !/^(helper|method|subst|tr|multi|my|return|compound|block|kw:if|kw:unless|kw:my|kw:return|kw:foreach|kw:for|kw:last|kw:next|kw:push|kw:shift|kw:scalar|kw:ref|kw:exists|kw:index|kw:keys|kw:sort|kw:map|kw:grep|kw:local|kw:qw|kw:pos|kw:sin|kw:cos|kw:atan2|kw:wantarray|kw:while|kw:delete|kw:splice|kw:values|kw:eval|kw:pop|kw:sub|kw:time|kw:localtime|kw:gmtime|kw:getpwuid|kw:getgrgid|kw:rindex|kw:lcfirst)$/ } keys %r) {
     $level = ($r{multi}||$r{my}||$r{compound}||$r{block}||$r{return}||grep(/^kw:/, keys %r)) ? 'L2_statements' : 'L1_subst_tr';
  } else { $level = 'L2_statements' }
  $level_of{$txt} = $level; $lvl{$level}++; $lvlsites{$level} += $n; $why{$_}++ for keys %r;
}
print "distinct=", scalar(@$d), "\n";
print "levels(distinct): ", join(" ", map {"$_=$lvl{$_}"} sort keys %lvl), "\n";
print "levels(sites):    ", join(" ", map {"$_=$lvlsites{$_}"} sort keys %lvlsites), "\n";
print "reasons: ", join(" ", map {"$_=$why{$_}"} sort { $why{$b} <=> $why{$a} } keys %why), "\n";
print "regex: ", join(" ", map {"$_=$re{$_}"} sort keys %re), "\n";
print "distinct helper/method names: ", scalar(keys %fn), "\n";
print "top: ", join(" ", map {"$_($fn{$_})"} (sort { $fn{$b} <=> $fn{$a} } keys %fn)[0..39]), "\n";
open my $o, '>:raw', $ARGV[1] or die; print $o JSON::PP->new->latin1->canonical->encode(\%level_of);
