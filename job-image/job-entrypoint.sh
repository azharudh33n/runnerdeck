#!/usr/bin/env bash
# Entrypoint of one job container. Starts a private Docker engine, then
# runs the GitHub runner with a single-use (JIT) config. The runner takes
# exactly one job and exits; Docker then deletes this container.
set -euo pipefail

: "${JIT_CONFIG:?JIT_CONFIG is required}"

# cgroup v2 nesting, as in the official docker:dind entrypoint, so that
# containers with CPU or memory limits work inside this container.
if [ -f /sys/fs/cgroup/cgroup.controllers ]; then
  mkdir -p /sys/fs/cgroup/init
  xargs -rn1 < /sys/fs/cgroup/cgroup.procs > /sys/fs/cgroup/init/cgroup.procs || :
  sed -e 's/ / +/g' -e 's/^/+/' < /sys/fs/cgroup/cgroup.controllers \
    > /sys/fs/cgroup/cgroup.subtree_control
fi

# Private Docker engine for this job only (needs a privileged container).
if command -v dockerd >/dev/null 2>&1; then
  rm -f /var/run/docker.pid
  dockerd >/var/log/dockerd.log 2>&1 &
  for _ in $(seq 1 60); do
    docker info >/dev/null 2>&1 && break
    sleep 1
  done
  if docker info >/dev/null 2>&1; then
    chmod 666 /var/run/docker.sock
  else
    echo "warning: dockerd did not start; jobs cannot use Docker" >&2
    tail -n 20 /var/log/dockerd.log >&2 || true
  fi
fi

# Run the job as the unprivileged runner user, like GitHub-hosted runners.
export HOME=/home/runner
cd /actions-runner
exec gosu runner ./run.sh --jitconfig "$JIT_CONFIG"
