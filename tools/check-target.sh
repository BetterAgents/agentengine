#!/bin/sh
# Shared by check-linux.sh and check-windows.sh. Only the Rust code is checked. The build scripts need a C compiler
# and archiver, but a type check never links their results, so write empty files instead.
set -e
if [ -n "$AGENTENGINE_NO_C" ]; then
	# A build script calls it as `cc -o FILE ..`, `cl -FoFILE ..`, `lib -out:FILE ..` or `ar cq FILE ..`.
	next=
	for word; do
		[ -n "$next" ] && : >"$word" && exit
		case $word in
		-o) next=1 ;;
		-Fo* | /Fo*) : >"${word#?Fo}" && exit ;;
		-out:* | /out:* | -OUT:* | /OUT:*) : >"${word#?????}" && exit ;;
		*.a | *.lib) : >"$word" && exit ;;
		# pkg-config for ALSA and libudev needs a line for the version and no flags.
		--modversion) echo 0 && exit ;;
		esac
	done
	exit 0
fi
cd "$(dirname "$0")/.."
system=$1
target=$2
shift 2
rustup target list --installed | grep -qx "$target" || rustup target add "$target"
me=$PWD/tools/check-target.sh
chmod +x "$me"
suffix=$(echo "$target" | tr - _)
for tool in CC CXX AR RANLIB; do
	export "${tool}_$suffix=$me"
done
if [ "$system" = linux ]; then
	export "PKG_CONFIG_$suffix=$me"
fi
# In a folder of its own, because an empty library must never reach a build that links.
AGENTENGINE_NO_C=1 RUSTC_WRAPPER= exec cargo clippy --workspace --all-targets --target "$target" \
	--target-dir "target/$system" "$@" -- -D warnings
