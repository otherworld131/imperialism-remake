#!/usr/bin/env bash
set -euo pipefail

if (( $# == 0 )); then
    echo 'Usage: scripts/cargo-slot.sh COMMAND [ARG ...]' >&2
    exit 2
fi

lock_path=${IMPERIALISM_CARGO_SLOT:-}
if [[ $lock_path != /* ]]; then
    echo 'Set IMPERIALISM_CARGO_SLOT to an absolute lock-file path shared by the worktrees.' >&2
    exit 2
fi

export CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 CMAKE_BUILD_PARALLEL_LEVEL=1

# A git hook can run inside an existing slot and inherit its lock descriptor.
if [[ ${IMPERIALISM_CARGO_SLOT_HELD:-} == 1 && /dev/fd/9 -ef $lock_path ]]; then
    exec "$@"
fi

if ! command -v flock >/dev/null; then
    echo 'scripts/cargo-slot.sh requires flock.' >&2
    exit 2
fi

exec 9>>"$lock_path"
status=0
flock --exclusive --nonblock --conflict-exit-code 75 9 || status=$?
if (( status == 75 )); then
    echo "Another build or simulation holds $lock_path. Retry after it releases the slot." >&2
fi
if (( status != 0 )); then
    exit "$status"
fi

minimum=${IMPERIALISM_CARGO_MIN_KIB:-}
if [[ -n $minimum ]]; then
    if [[ ! $minimum =~ ^[1-9][0-9]{0,11}$ ]] || [[ ! -r /proc/meminfo ]]; then
        echo 'IMPERIALISM_CARGO_MIN_KIB requires a positive integer and readable /proc/meminfo.' >&2
        exit 2
    fi
    available=$(awk '$1 == "MemAvailable:" { print $2; exit }' /proc/meminfo)
    if [[ ! $available =~ ^[0-9]+$ ]]; then
        echo 'Could not read MemAvailable from /proc/meminfo.' >&2
        exit 2
    fi
    if (( available < minimum )); then
        echo "Only $available KiB RAM available, below the requested $minimum KiB. Retry when memory is available." >&2
        exit 75
    fi
fi

export IMPERIALISM_CARGO_SLOT_HELD=1
exec "$@"
