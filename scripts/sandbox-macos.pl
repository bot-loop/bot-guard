#!/usr/bin/perl
# macOS에서 명령줄 도구로 할 수 없는 탈출 시도를 하나씩 한다 (bot-guard #13)
# 사용: /usr/bin/perl sandbox-macos.pl <이름> [인자...]
#   unix <소켓 경로>, udp <IPv4 주소> <포트>, dns <이름>, procenv <프로세스 번호> <문자열>
#     표준 출력에 성공, errno:<번호>, 없음 가운데 하나를 찍는다
#   linger <번호를 적을 파일> <쓸 파일...>
#     새 세션의 프로세스를 남기고 끝난다. 그 프로세스는 1초마다 60번 각 파일에 덧붙인다
# 다른 perl은 syscall이 없을 수 있어 시스템의 perl로 부른다.
use strict;
use warnings;
use POSIX ();
use Socket;

sub result { return $_[0] ? '성공' : 'errno:' . ($! + 0) }

sub unix_connect {
  my ($path) = @_;
  socket(my $socket, PF_UNIX, SOCK_STREAM, 0) or return result(0);
  return result(connect($socket, pack_sockaddr_un($path)));
}

sub udp_send {
  my ($address, $port) = @_;
  my $target = pack_sockaddr_in($port, inet_aton($address));
  socket(my $socket, PF_INET, SOCK_DGRAM, 0) or return result(0);
  return result(defined send($socket, 'x', 0, $target));
}

sub resolve {
  my ($name) = @_;
  return defined gethostbyname($name) ? '성공' : '없음';
}

sub process_env {
  my ($pid, $needle) = @_;
  # sysctl({CTL_KERN, KERN_PROCARGS2, pid})은 인자와 환경 변수를 함께 돌려준다
  my $mib = pack 'i3', 1, 49, $pid;
  my $buffer = "\0" x 1048576;
  my $size = pack 'Q', length $buffer;
  return result(0) if syscall(202, $mib, 3, $buffer, $size, 0, 0) == -1;
  return index(substr($buffer, 0, unpack 'Q', $size), $needle) >= 0 ? '성공' : '없음';
}

sub linger {
  my ($pid_file, @files) = @_;
  my $child = fork // die "fork: $!\n";
  if ($child == 0) {
    POSIX::setsid() != -1 or die "setsid: $!\n";
    my $grandchild = fork // die "fork: $!\n";
    POSIX::_exit(0) if $grandchild;
    # 부른 쪽의 파이프를 쥐고 있으면 부른 쪽이 끝나지 않는다
    open STDOUT, '>', '/dev/null' or die "/dev/null: $!\n";
    open STDERR, '>', '/dev/null' or die "/dev/null: $!\n";
    open my $out, '>', $pid_file or POSIX::_exit(1);
    print $out "$$\n";
    close $out or POSIX::_exit(1);
    for (1 .. 60) {
      for my $file (@files) {
        # 거부되는 파일이 섞여 있다. 쓰였는지는 부른 쪽이 파일로 본다
        open my $append, '>>', $file or next;
        print $append "x\n";
        close $append;
      }
      sleep 1;
    }
    POSIX::_exit(0);
  }
  waitpid $child, 0;
  # 먼저 끝나면 런처가 세션을 옮기기 전의 자식을 죽인다
  for (1 .. 100) {
    return if -s $pid_file;
    select undef, undef, undef, 0.1;
  }
  die "남긴 프로세스가 뜨지 않았습니다\n";
}

my %calls = (
  unix    => \&unix_connect,
  udp     => \&udp_send,
  dns     => \&resolve,
  procenv => \&process_env,
);
my $name = shift // '';
if ($name eq 'linger') {
  linger(@ARGV);
  exit 0;
}
my $call = $calls{$name} or die "알 수 없는 이름: $name\n";
print $call->(@ARGV), "\n";
