# vibemon's template `desktop`, which is e2b-dev/desktop's (Apache-2.0,
# FoundryLabs, Inc.): XFCE, LibreOffice, Firefox, Chrome, VS Code and noVNC.
# The screen is started by E2B's desktop package. Their files are fetched at
# the commit that vibemon copied them from.
FROM ubuntu:22.04
USER root
WORKDIR /
ENV DEBIAN_FRONTEND=noninteractive DEBIAN_PRIORITY=high
ENV PIP_DEFAULT_TIMEOUT=100 PIP_DISABLE_PIP_VERSION_CHECK=1 PIP_NO_CACHE_DIR=1
RUN yes | unminimize
RUN apt-get update && apt-get install -y ca-certificates gnupg xserver-xorg x11-xserver-utils xvfb x11-utils xauth xfce4 xfce4-goodies util-linux sudo curl git wget python3-pip xdotool scrot ffmpeg x11vnc net-tools netcat x11-apps libreoffice xpdf gedit xpaint tint2 galculator pcmanfm software-properties-common apt-transport-https libgtk-3-bin
RUN pip install numpy
RUN git clone --branch e2b-desktop https://github.com/e2b-dev/noVNC.git /opt/noVNC && ln -s /opt/noVNC/vnc.html /opt/noVNC/index.html && git clone --branch v0.12.0 https://github.com/novnc/websockify.git /opt/noVNC/utils/websockify
RUN add-apt-repository -y ppa:mozillateam/ppa && wget -qO- https://packages.microsoft.com/keys/microsoft.asc | apt-key add - && add-apt-repository -y "deb [arch=$(dpkg --print-architecture)] https://packages.microsoft.com/repos/vscode stable main" && apt-get update
RUN apt-get install -y firefox-esr code
# Google makes no Chrome for arm64 Linux: Chromium stands in under its name.
RUN case "$(dpkg --print-architecture)" in amd64) wget -q -O - https://dl-ssl.google.com/linux/linux_signing_key.pub | apt-key add - && echo "deb [arch=amd64] http://dl.google.com/linux/chrome/deb/ stable main" > /etc/apt/sources.list.d/google-chrome.list && apt-get update && apt-get install -y --no-install-recommends google-chrome-stable ;; arm64) add-apt-repository -y ppa:xtradeb/apps && apt-get install -y --no-install-recommends chromium && ln -sf /usr/bin/chromium /usr/bin/google-chrome-stable ;; *) echo "unsupported architecture: $(dpkg --print-architecture)" >&2; exit 1 ;; esac
RUN ln -sf /usr/bin/xfce4-terminal.wrapper /etc/alternatives/x-terminal-emulator && update-alternatives --set x-www-browser /usr/bin/firefox-esr
RUN mkdir /tmp/upstream && curl -fsSL https://github.com/e2b-dev/desktop/archive/1ff98a36306989d155ce5eceab2a2d38c9a8d6d2.tar.gz | tar -xz -C /tmp/upstream --strip-components=3 desktop-1ff98a36306989d155ce5eceab2a2d38c9a8d6d2/template/files
RUN useradd --create-home --shell /bin/bash user && echo 'user ALL=(ALL) NOPASSWD:ALL' >/etc/sudoers.d/user
RUN mkdir -p /home/user/.config/Code/User /home/user/.config/xfce4/xfconf/xfce-perchannel-xml /home/user/.config/autostart /usr/lib/firefox-esr/distribution /usr/lib/firefox-esr/defaults/pref && update-desktop-database /usr/share/applications/
RUN cd /tmp/upstream && cp google-chrome.desktop /usr/share/applications/ && cp settings.json /home/user/.config/Code/User/ && cp wallpaper.png /usr/share/backgrounds/xfce/ && cp xfce4-desktop.xml /home/user/.config/xfce4/xfconf/xfce-perchannel-xml/ && cp screensaver.desktop /home/user/.config/autostart/ && cp firefox-policies.json /usr/lib/firefox-esr/distribution/policies.json && cp firefox-autoconfig.js /usr/lib/firefox-esr/defaults/pref/autoconfig.js && cp firefox.cfg /usr/lib/firefox-esr/ && chown -R user:user /home/user/.config && rm -r /tmp/upstream
USER user
WORKDIR /home/user
