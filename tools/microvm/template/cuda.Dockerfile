FROM nvidia/cuda:13.0.3-runtime-ubuntu24.04
USER root
ENV VMON_GPUS=1
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends python3 python3-pip python3-venv sudo && rm -rf /var/lib/apt/lists/*
RUN useradd --create-home --shell /bin/bash user && echo 'user ALL=(ALL) NOPASSWD:ALL' >/etc/sudoers.d/user && chmod 0440 /etc/sudoers.d/user
COPY gpu-check.py /usr/local/bin/vmon-gpu-check
RUN chmod 0755 /usr/local/bin/vmon-gpu-check
USER user
WORKDIR /home/user
