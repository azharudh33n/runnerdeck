# Job image for runnerdeck.
#
# Base: catthehacker/ubuntu:full-24.04, a weekly filesystem copy of
# GitHub's ubuntu-24.04 runner image, so jobs see the same preinstalled
# tools as on GitHub-hosted runners. It is large (about 20 GB). For a
# smaller image, use catthehacker/ubuntu:act-24.04 and add what you need.
#
# Added here: the GitHub Actions runner agent, gosu, and an entrypoint that
# starts a private Docker engine and then runs exactly one job as the
# unprivileged `runner` user.
#
# Build: docker build -t runnerdeck-job:local job-image
ARG BASE=ghcr.io/catthehacker/ubuntu:full-24.04
FROM ${BASE}

USER root
ARG RUNNER_VERSION=2.338.2

RUN set -e; \
    id runner >/dev/null 2>&1 || useradd -m -u 1001 -s /bin/bash runner; \
    usermod -aG docker runner 2>/dev/null || { groupadd -f docker; usermod -aG docker runner; }; \
    echo 'runner ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/runner; chmod 0440 /etc/sudoers.d/runner; \
    apt-get update -qq; \
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends gosu; \
    rm -rf /var/lib/apt/lists/*; \
    mkdir -p /actions-runner; cd /actions-runner; \
    curl -fsSL "https://github.com/actions/runner/releases/download/v${RUNNER_VERSION}/actions-runner-linux-x64-${RUNNER_VERSION}.tar.gz" | tar -xz; \
    ./bin/installdependencies.sh >/dev/null; \
    chown -R runner:runner /actions-runner; \
    git config --system --add safe.directory '*'

COPY job-entrypoint.sh /usr/local/bin/job-entrypoint.sh
RUN chmod +x /usr/local/bin/job-entrypoint.sh

ENTRYPOINT ["/usr/local/bin/job-entrypoint.sh"]
