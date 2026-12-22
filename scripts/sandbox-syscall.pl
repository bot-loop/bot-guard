#!/usr/bin/perl
# 시스템 호출 하나를 번호로 직접 부른다 (bot-guard #12). 명령줄 도구는 버전마다 부르는 호출이 다르다.
# 사용: perl sandbox-syscall.pl <이름>. 표준 출력에 성공 또는 errno:<번호>를 찍는다.
use strict;
use warnings;
use POSIX ();

# unshare, clone, socket의 번호. clone3은 두 아키텍처가 같다
my %numbers = (
  x86_64  => [272, 56, 41],
  aarch64 => [97, 220, 198],
);
my $machine = (POSIX::uname())[4];
my ($unshare, $clone, $socket) = @{ $numbers{$machine} or die "지원하지 않는 아키텍처: $machine\n" };

my $CLONE_NEWUSER = 0x10000000;
my $SIGCHLD = 17;
# struct clone_args: flags, pidfd, child_tid, parent_tid, exit_signal과 나머지 6개
my $clone_args = pack 'Q11', $CLONE_NEWUSER, 0, 0, 0, $SIGCHLD, (0) x 6;

my %calls = (
  'unshare-none' => sub { syscall($unshare, 0) },
  'unshare-user' => sub { syscall($unshare, $CLONE_NEWUSER) },
  'clone-none'   => sub { syscall($clone, $SIGCHLD, 0, 0, 0, 0) },
  'clone-user'   => sub { syscall($clone, $CLONE_NEWUSER | $SIGCHLD, 0, 0, 0, 0) },
  'clone3-user'  => sub { syscall(435, $clone_args, 88) },
  'socket-inet'  => sub { syscall($socket, 2, 1, 0) },
  'socket-unix'  => sub { syscall($socket, 1, 1, 0) },
);
my $name = shift // '';
my $call = $calls{$name} or die "알 수 없는 이름: $name\n";

my $result = $call->();
my $errno = $! + 0;
# clone과 clone3은 자식에게 0을 돌려준다
POSIX::_exit(0) if $result == 0 && $name =~ /^clone/;
if ($result == -1) {
  print "errno:$errno\n";
} else {
  waitpid($result, 0) if $name =~ /^clone/;
  print "성공\n";
}
