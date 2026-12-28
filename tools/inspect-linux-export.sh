#!/bin/sh
# Read an ELF player without running it. GNU readelf comes with binutils.
set -eu
export LC_ALL=C
if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
	echo "usage: sh tools/inspect-linux-export.sh dist/PROGRAM" >&2
	exit 2
fi
if ! command -v readelf >/dev/null; then
	echo "readelf is missing. Install binutils and try again." >&2
	exit 1
fi
# Keep a leading dash or @ in a file name out of readelf's option parser.
case $1 in
/*) file=$1 ;;
*) file=./$1 ;;
esac
info=$(readelf -W -h -l -d -V "$file")
report=$(printf '%s\n' "$info" | awk '
	/^[[:space:]]*(Class|Machine):|Requesting program interpreter:|\((NEEDED|RPATH|RUNPATH)\)/ { print }
	/Version needs section/ { needs = 1 }
	needs && /Name: / {
		for (i = 1; i < NF; i++) if ($i == "Name:") print "  needs " $(i + 1)
	}
')
printf '%s\n' "$report"
# Version order matters for e.g. 2.9 and 2.10. Other ABI tags still count and are listed above.
glibc=$(printf '%s\n' "$report" | sed -nE 's/^  needs (GLIBC_[0-9]+(\.[0-9]+)+)$/\1/p' | sort -Vu | tail -n 1)
printf 'Highest numbered glibc requirement: %s\n' "${glibc:-none recorded}"
