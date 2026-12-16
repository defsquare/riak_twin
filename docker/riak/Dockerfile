# syntax=docker/dockerfile:1

# Single-node Riak KV 2.x with Riak Search (Yokozuna) and its embedded Solr.
#
# The Solr version is fixed by the Riak package, it cannot be chosen separately:
#
#   Riak KV   embedded Solr   RIAK_SERIES  RIAK_SHA256
#   2.2.3     4.10.4          2.2          81085956a7a8bdcd8637bb7ae6a691653b0157f94b5910c8480257790013601e
#   2.2.0     4.10.4          2.2          e613725c86c01f9d7c817ea0878a7a7b99867b5d8d0eb3608021cd842f5aa1b1
#   2.0.7     4.7.0           2.0          72c45d735b490de06a6dff61a9c79433da3ca1b50ec3745a69609b6218b8fd4b
#
# Build (default: Riak KV 2.2.3, Solr 4.10.4):
#   docker build -t riak-kv:2.2.3 docker/riak
#
# Build another version:
#   docker build -t riak-kv:2.0.7 docker/riak \
#     --build-arg RIAK_SERIES=2.0 --build-arg RIAK_VERSION=2.0.7 \
#     --build-arg RIAK_SHA256=72c45d735b490de06a6dff61a9c79433da3ca1b50ec3745a69609b6218b8fd4b
#
# Run:
#   docker run -d --name riak -v riak-data:/var/lib/riak \
#     -p 8098:8098 -p 8087:8087 -p 8093:8093 riak-kv:2.2.3
#
#   8098  Riak HTTP API (KV, /search/..., /stats)
#   8087  Riak protocol buffers API
#   8093  embedded Solr (/internal_solr/...)

FROM scratch AS package
ARG RIAK_SERIES=2.2
ARG RIAK_VERSION=2.2.3
ARG RIAK_SHA256=81085956a7a8bdcd8637bb7ae6a691653b0157f94b5910c8480257790013601e
ADD --checksum=sha256:${RIAK_SHA256} \
    https://files.tiot.jp/riak/kv/${RIAK_SERIES}/${RIAK_VERSION}/ubuntu/trusty/riak_${RIAK_VERSION}-1_amd64.deb \
    /riak.deb

# Ubuntu 14.04 is the newest release these packages were built for, and it still
# ships Java 7: the default Solr JVM options (-XX:+UseStringCache) do not start
# on Java 8 or later.
FROM ubuntu:14.04

RUN --mount=type=bind,from=package,source=/riak.deb,target=/tmp/riak.deb \
    apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      openjdk-7-jre-headless curl logrotate sudo libssl1.0.0 \
 && dpkg -i /tmp/riak.deb \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /var/run/riak \
 && chown riak:riak /var/run/riak

# - listen on every interface, so that the published ports answer
# - turn Riak Search on, and give Solr more time to start than the default 30s
# - the node name stays riak@127.0.0.1: a single node needs no reachable name,
#   and a fixed one keeps the data volume valid when the container is recreated
RUN sed -i \
      -e 's|^listener.http.internal = .*|listener.http.internal = 0.0.0.0:8098|' \
      -e 's|^listener.protobuf.internal = .*|listener.protobuf.internal = 0.0.0.0:8087|' \
      -e 's|^search = .*|search = on|' \
      -e 's|^search.solr.start_timeout = .*|search.solr.start_timeout = 120s|' \
      /etc/riak/riak.conf \
 && grep -q '^listener.http.internal = 0.0.0.0:8098$' /etc/riak/riak.conf \
 && grep -q '^listener.protobuf.internal = 0.0.0.0:8087$' /etc/riak/riak.conf \
 && grep -q '^search = on$' /etc/riak/riak.conf \
 && grep -q '^search.solr.start_timeout = 120s$' /etc/riak/riak.conf

# `riak start` runs the node as a daemon, so this script stays in the foreground
# as PID 1: it prints the logs, stops the node cleanly on `docker stop`, and
# exits when the node dies.
COPY --chmod=755 <<'EOF' /usr/local/bin/riak-foreground
#!/bin/bash

# Stop the node cleanly on `docker stop`. Set before anything starts: PID 1
# ignores the signals it has no handler for, so a stop sent during startup
# would be lost and end in a kill.
trap 'riak stop; exit 0' TERM INT

# Erlang R16 sizes its tables on the open file limit, and Docker's default can
# be huge: bring it down to what Riak recommends.
ulimit -n 65536 2>/dev/null || true

# A node that was killed leaves its Bitcask lock files behind. In a container
# the next node gets the same process id, so Bitcask takes those locks for live
# ones and skips the data files they name: the last writes would look lost.
# Nothing else runs here yet, so any lock found at this point is stale.
find /var/lib/riak/bitcask -name 'bitcask.*.lock' -delete 2>/dev/null || true

# Print what the node logs from now on. The files are created first because
# this old `tail` prints nothing for a file that appears later, and its stderr
# is dropped because it complains about the container file system on every start.
touch /var/log/riak/console.log /var/log/riak/solr.log
tail -n 0 -F /var/log/riak/console.log /var/log/riak/solr.log 2>/dev/null &

riak start || exit 1
riak-admin wait-for-service riak_kv || exit 1
riak-admin wait-for-service yokozuna || exit 1

# Wait for the node to exit. Getting past this line means it died on its own.
tail --pid="$(riak getpid)" -f /dev/null 2>/dev/null &
wait $!
exit 1
EOF

# How long `riak start` waits for the Erlang node before it gives up (default 15s)
ENV WAIT_FOR_ERLANG=60

USER riak
WORKDIR /var/lib/riak
VOLUME /var/lib/riak

EXPOSE 8087 8098 8093

HEALTHCHECK --interval=10s --timeout=5s --start-period=90s --retries=6 \
  CMD curl -fsS -o /dev/null http://127.0.0.1:8098/ping \
   && curl -fsS -o /dev/null "http://127.0.0.1:8093/internal_solr/admin/cores?wt=json"

CMD ["riak-foreground"]
