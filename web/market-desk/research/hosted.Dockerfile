# The hosted Research Chat desk (hosting plan Phase 2, slice 2c): one customer's desk in hosted mode
# (research/hosted-desk.mjs), behind the credits gateway that holds the account, the credits and every provider key.
#
# Build it with scripts/build-research-desk-image.sh, which sends only a commit's tracked files from web/market-desk
# and web/research, without their tests: no node_modules, no secrets, nothing from a working tree.
#
# Run it with RESEARCH_GATEWAY_SECRET, RESEARCH_DESK_TOKEN, RESEARCH_PUBLIC_ORIGIN and RESEARCH_MODEL_GATEWAY set, and
# a volume at /data for the customer's research home. The desk listens on 8080 and serves /<RESEARCH_GATEWAY_SECRET>/.
FROM node:24.22.1-bookworm-slim

WORKDIR /app

# Packages first, from the lockfiles, so a code change reuses the installed layers. Install scripts are not run.
COPY web/research/core/json-runtime/package.json web/research/core/json-runtime/package-lock.json web/research/core/json-runtime/
RUN npm ci --omit=dev --ignore-scripts --prefix web/research/core/json-runtime
COPY web/market-desk/package.json web/market-desk/package-lock.json web/market-desk/
RUN npm ci --omit=dev --ignore-scripts --prefix web/market-desk

COPY web/research web/research
COPY web/market-desk web/market-desk

# The customer's research home: the desk creates its stores here at 0700/0600.
RUN mkdir -p /data && chown node:node /data
ENV RESEARCH_HOSTED=1 \
    MARKET_DESK_HOME=/data \
    RESEARCH_HOME=/data \
    RESEARCH_WORKSPACE_PORT=8080 \
    RESEARCH_LISTEN_HOST=0.0.0.0

USER node
WORKDIR /app/web/market-desk
VOLUME ["/data"]
EXPOSE 8080
CMD ["node", "research/local-workspace-server.mjs"]
