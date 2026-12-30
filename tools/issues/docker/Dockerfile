# Both containers of compose.yml run this image. `./build.sh` makes bin/ first.
FROM debian:trixie-slim

# What `issues`, `code-agent` and `checkout` run, and what most checks need.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      bubblewrap build-essential ca-certificates curl gh git openssh-client python3 tini \
 && rm -rf /var/lib/apt/lists/*

# No root inside. The folders exist, so that new volumes take over their owner.
RUN useradd --uid 10001 --create-home --home-dir /data/home worker \
 && mkdir -p /data/home /data/issues /repos /mirrors \
 && chown -R worker:worker /data /repos /mirrors \
 && chmod 700 /data/issues

COPY bin/ /usr/local/bin/

ENV HOME=/data/home ISSUES_HOME=/data/issues AGENT_BIN=code-agent
USER worker
WORKDIR /data/home
ENTRYPOINT ["/usr/bin/tini", "--", "issues"]
