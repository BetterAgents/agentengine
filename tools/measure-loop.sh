#!/bin/sh
# Run from the checkout to measure. The first build and the wait for a turn are outside the times.
#   sh tools/measure-loop.sh [seconds between edit and restart]   # also with AGENTENGINE_EAGER=off
#   sh tools/measure-loop.sh --tests [cargo test options]         # default: --workspace
set -eu
now() { perl -MTime::HiRes=time -e 'printf "%.6f\n", time'; }

case ${1-} in
--program)
	# Only the outer cargo gets this runner. Games built by the tests see the usual one.
	cli=$2
	shift 2
	began=$(now)
	code=0
	"$cli" turn --tests "$@" || code=$?
	awk -v name="${1##*/}" -v t="$began" -v end="$(now)" 'BEGIN {printf "program %8.3f s  %s\n", end-t, name}' >&2
	exit "$code" ;;
--inside) shift ;;
*) unset CARGO_TARGET_DIR
	exec cargo run -q -p agentengine-cli -- turn --long -- sh "$0" --inside "$@" ;;
esac

cli=$PWD/target/debug/agentengine
git describe --always --dirty
uptime
if [ "${1-}" = --tests ]; then
	shift
	[ "$#" -gt 0 ] || set -- --workspace
	host=$(rustc -vV | awk '/^host:/ {print $2}')
	script=$(cd "$(dirname "$0")" && pwd)/$(basename "$0")
	exec /usr/bin/time -p cargo test --config "target.$host.runner=['sh','$script','--program','$cli']" "$@"
fi

delay=${1-0}
if [ "$#" -gt 1 ] || ! printf '%s\n' "$delay" | grep -Eq '^[0-9]+([.][0-9]+)?$'; then
	echo "usage: $0 [DELAY_SECONDS | --tests [cargo test options]]" >&2
	exit 2
fi
echo "delay $delay s, AGENTENGINE_EAGER=${AGENTENGINE_EAGER-default}"
tmp=$(mktemp -d)
cleanup() {
	if [ -d "$tmp/loopgame/.x/run" ]; then "$cli" -C "$tmp/loopgame" quit --all >/dev/null || :; fi
	rm -rf "$tmp"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
unset AGENTENGINE_GAME
"$cli" new "$tmp/loopgame" --start shooter --engine "$PWD" --no-build >/dev/null
cd "$tmp/loopgame"
# Timestamp cargo build without parsing its progress bar or the rounded time in the answer.
real_cargo=$(command -v cargo)
export real_cargo
cat > ../cargo <<'WRAPPER'
#!/bin/sh
[ "$1" = build ] || exec "$real_cargo" "$@"
: > .x/building
"$real_cargo" "$@" || exit $?
: > .x/built
WRAPPER
chmod +x ../cargo
export PATH="$tmp:$PATH"
mkdir -p .x
# The log name timestamps the launch just before the copy. The first line tells when main begins.
perl -pi -e 'if (/^fn main\(\) \{/) { $_ .= q{    eprintln!("entry 0 {}", std::time::UNIX_EPOCH.elapsed().unwrap().as_secs_f64());} . "\n" }' src/main.rs
"$cli" run --timeout 20m "step 1; shot" >/dev/null

echo "seconds       build   launch     rest    total"
for i in 1 2 3 4 5; do
	for kind in unchanged edited; do
		if [ "$kind" = edited ]; then
			perl -pi -e "s/entry [0-9]/entry $i/" src/main.rs
			[ "$delay" = 0 ] || sleep "$delay"
		fi
		: > .x/start
		"$cli" restart "step 1; shot" >/dev/null
		: > .x/end
		perl -MTime::HiRes=stat -e '
			my ($kind, $i) = @ARGV;
			my ($start, $end, $from, $to) = map { (stat ".x/$_")[9] // die "$_: $!" } qw(start end building built);
			my $log = (sort glob ".x/log/loopgame-*.log")[-1];
			$log =~ /-(\d+)\.log$/ or die "missing launch time";
			my $launch = $1 / 1000;
			open my $file, "<", $log or die "$log: $!";
			my $wanted = $i - ($kind eq "unchanged");
			<$file> =~ /^entry $wanted ([\d.]+)/ or die "wrong build or no entry in $log";
			my $first = $1 - $launch;
			# Only count the part of a background build that the caller waited for.
			my $build = $to < $start ? 0 : $to - ($from < $start ? $start : $from);
			printf "%-10s %8.3f %8.3f %8.3f %8.3f\n", $kind, $build, $first, $end-$start-$build-$first, $end-$start;
		' "$kind" "$i" >> .x/times
		tail -n 1 .x/times
	done
done
echo "medians"
for kind in unchanged edited; do
	printf '%-10s' "$kind"
	for field in 2 3 4 5; do
		awk -v k="$kind" -v n="$field" '$1==k {print $n}' .x/times | sort -n | awk 'NR==3 {printf " %8.3f", $1}'
	done
	echo
done
uptime
