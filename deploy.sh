#!/bin/bash
# Puts build.sh's binary on a machine that runs bettertest services, over ssh:
#   ./deploy.sh root@host                       # boss + worker at /usr/bin/bettertest, plus /dl
#   ./deploy.sh --worker user@host [target]     # worker only (default /usr/local/bin/bettertest), via sudo
# Run ./build.sh first (for the machine's architecture: ./build.sh aarch64 for an arm one),
# or pass DEPLOY_BINARY=/path/to/bettertest.
set -euo pipefail

mode=full
if [ "${1:-}" = "--worker" ]; then
    mode=worker
    shift
fi

host=${1:?usage: ./deploy.sh [--worker] user@host [target]}
target=${2:-/usr/local/bin/bettertest}
ssh_opts=()
if [ -n "${SSH_OPTS:-}" ]; then
    # shellcheck disable=SC2206
    ssh_opts=($SSH_OPTS)
fi

arch=$(ssh "${ssh_opts[@]}" "$host" uname -m)
binary=${DEPLOY_BINARY:-target/$arch-unknown-linux-musl/release/bettertest}
if [ ! -f "$binary" ]; then
    echo "no $binary: run ./build.sh $arch first" >&2
    exit 1
fi

if [ "$mode" = "worker" ]; then
    # Stream directly into a new inode in the destination directory (never stage in /tmp and mv,
    # which preserves user_tmp_t and causes SELinux to block systemd init_t with 203/EXEC).
    # The fresh inode inherits the destination directory's bin_t context at creation time and is
    # atomically renamed over the running binary to avoid ETXTBSY.
    q_target=$(printf '%q' "$target")
    ssh "${ssh_opts[@]}" "$host" "sudo sh -eu -c '
        target=\"\$1\"
        tmp=\"\$target.new\"
        umask 022
        cat > \"\$tmp\"
        chown root:root \"\$tmp\"
        chmod 755 \"\$tmp\"
        if command -v restorecon >/dev/null; then restorecon \"\$tmp\" || true; fi
        mv -f \"\$tmp\" \"\$target\"
        systemctl restart bettertest-worker
        sleep 1
        systemctl is-active bettertest-worker
        \"\$target\" --version
    ' _ $q_target" < "$binary"
    exit 0
fi

commit=$(git rev-parse --short HEAD)
# A copy of the db as it was before this binary touched it, named for the commit that replaced it.
ssh "${ssh_opts[@]}" "$host" "sqlite3 /var/tmp/bettertest/bettertest.db \".backup /var/tmp/bettertest/bettertest.db.bak-$(date -u +%Y%m%dT%H%M%SZ)-pre-$commit\""
scp -q "${ssh_opts[@]}" "$binary" "$host:/usr/bin/bettertest.new"
# The running binary cannot be written to ("text file busy"), but it can be renamed over. The
# capability lets a boss told --boss-port 443 bind it without running as root. restorecon keeps
# SELinux policy contexts intact before the atomic rename on Fedora/RHEL hosts.
ssh "${ssh_opts[@]}" "$host" 'setcap cap_net_bind_service=+ep /usr/bin/bettertest.new && (command -v restorecon >/dev/null && restorecon /usr/bin/bettertest.new || true) && mv -f /usr/bin/bettertest.new /usr/bin/bettertest && systemctl restart bettertest-boss bettertest-worker && sleep 1 && systemctl is-active bettertest-boss bettertest-worker && bettertest --version'
# Strangers pipe this to a shell, so it stays root's and 0644, not the 0666 of the db.
dl=/var/tmp/bettertest/dl
ssh "${ssh_opts[@]}" "$host" "mkdir -p $dl && chmod 755 $dl"
scp -q "${ssh_opts[@]}" "$binary" "$host:$dl/bettertest-$arch.new"
ssh "${ssh_opts[@]}" "$host" "mv -f $dl/bettertest-$arch.new $dl/bettertest-$arch && chmod 644 $dl/bettertest-$arch"
