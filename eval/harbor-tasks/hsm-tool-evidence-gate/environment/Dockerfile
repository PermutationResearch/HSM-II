FROM python:3.13-slim-bookworm
WORKDIR /app

RUN apt-get update \
    && apt-get install -y --no-install-recommends asciinema tmux \
    && python -m pip install --no-cache-dir pytest==8.4.1 \
    && rm -rf /var/lib/apt/lists/*

COPY turn_summary.json /app/turn_summary.json
