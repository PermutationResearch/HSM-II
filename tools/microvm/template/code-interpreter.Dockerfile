# vibemon's template `code-interpreter-v1`, which is e2b-dev/code-interpreter's
# (Apache-2.0, FoundryLabs, Inc.): a Jupyter server with kernels for Python,
# JavaScript, R, Bash and Java, and E2B's server over it on port 49999. Their
# files are fetched at the commit that vibemon copied them from.
FROM python:3.13
USER root
WORKDIR /root
ENV PIP_DEFAULT_TIMEOUT=100 PIP_DISABLE_PIP_VERSION_CHECK=1 PIP_NO_CACHE_DIR=1
ENV JAVA_VERSION=11 IJAVA_VERSION=1.3.0 R_VERSION=4.5.*
ENV JAVA_HOME=/usr/lib/jvm/jdk-11
RUN apt-get update && apt-get install -y build-essential curl git util-linux jq sudo fonts-noto-cjk ca-certificates unzip wget
RUN curl -fsSL https://deb.nodesource.com/setup_20.x | bash - && apt-get install -y nodejs
RUN mkdir /tmp/upstream && curl -fsSL https://github.com/e2b-dev/code-interpreter/archive/a4934a5dfc6b0763efaa867ef54d07d49bdb1fb1.tar.gz | tar -xz -C /tmp/upstream --strip-components=2 code-interpreter-a4934a5dfc6b0763efaa867ef54d07d49bdb1fb1/template
RUN pip install --no-cache-dir -r /tmp/upstream/requirements.txt
RUN ipython kernel install --name python3 --user
RUN apt-get install -y "r-base=${R_VERSION}" "r-base-dev=${R_VERSION}" && R -e "install.packages('IRkernel', repos='https://cloud.r-project.org')" && R -e "IRkernel::installspec(user = FALSE, name = 'r', displayname = 'R')"
RUN npm install -g --unsafe-perm git+https://github.com/e2b-dev/ijavascript.git && ijsinstall --install=global
RUN pip install --no-cache-dir bash_kernel && python -m bash_kernel.install
# Upstream's JDK 11 on x86_64; there is none for aarch64, where it is Temurin's.
RUN mkdir -p $JAVA_HOME && case "$(uname -m)" in x86_64) curl -fsSL https://download.java.net/java/ga/jdk11/openjdk-11_linux-x64_bin.tar.gz | tar -xz --strip-components=1 -C $JAVA_HOME ;; aarch64) curl -fsSL https://api.adoptium.net/v3/binary/latest/11/ga/linux/aarch64/jdk/hotspot/normal/eclipse | tar -xz --strip-components=1 -C $JAVA_HOME ;; *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;; esac
RUN update-alternatives --install /usr/bin/java java $JAVA_HOME/bin/java 1 && update-alternatives --install /usr/bin/javac javac $JAVA_HOME/bin/javac 1
RUN wget -q https://github.com/SpencerPark/IJava/releases/download/v${IJAVA_VERSION}/ijava-${IJAVA_VERSION}.zip && unzip -q ijava-${IJAVA_VERSION}.zip && python install.py --sys-prefix && rm -r ijava-${IJAVA_VERSION}.zip install.py java
RUN cp -r /tmp/upstream/server .server && python -m venv .server/.venv && .server/.venv/bin/pip install --no-cache-dir -r .server/requirements.txt
RUN mkdir -p .config/matplotlib .jupyter .ipython/profile_default/startup && cp /tmp/upstream/matplotlibrc .config/matplotlib/.matplotlibrc && cp /tmp/upstream/jupyter-healthcheck.sh /tmp/upstream/jupyter_server_config.py .jupyter/ && chmod +x .jupyter/jupyter-healthcheck.sh && cp /tmp/upstream/ipython_kernel_config.py .ipython/profile_default/ && cp /tmp/upstream/startup_scripts/* .ipython/profile_default/startup/ && rm -r /tmp/upstream
# E2B's server asks envd inside the sandbox for its environment variables; here
# envd is outside, and leaves them in a file.
RUN mkdir -p /opt/microvm && printf '%s\n' 'import http.server, pathlib' 'class Envs(http.server.BaseHTTPRequestHandler):' '    def do_GET(self):' '        try: body = pathlib.Path("/run/e2b/.E2B_ENVS").read_bytes()' '        except OSError: body = b"{\"E2B_SANDBOX\": \"true\"}"' '        self.send_response(200)' '        self.send_header("Content-Type", "application/json")' '        self.send_header("Content-Length", str(len(body)))' '        self.end_headers()' '        self.wfile.write(body)' '    def log_message(self, *said): pass' 'http.server.ThreadingHTTPServer(("127.0.0.1", 49983), Envs).serve_forever()' >/opt/microvm/envs.py
# vibemon's two units, for an image whose first program is the guest's: the
# server over Jupyter is started once Jupyter answers, and both again if one ends.
RUN mkdir -p /opt/microvm && printf '%s\n' '#!/bin/bash' 'export HOME=/root MATPLOTLIBRC=/root/.config/matplotlib/.matplotlibrc' 'mkdir -p -m 700 /run/e2b-jupyter' 'python3 /opt/microvm/envs.py &' 'while :; do' '  jupyter server --IdentityProvider.token="" >/dev/null 2>>/var/log/jupyter.log & jupyter=$!' '  server=' '  if /root/.jupyter/jupyter-healthcheck.sh; then (cd /root/.server && exec .venv/bin/uvicorn main:app --host 0.0.0.0 --port 49999 --workers 1 --no-access-log --no-use-colors --timeout-keep-alive 640) >>/var/log/code-interpreter.log 2>&1 & server=$!; wait -n $jupyter $server; fi' '  kill $jupyter $server 2>/dev/null; wait; sleep 1' 'done' >/opt/microvm/jupyter.sh && chmod +x /opt/microvm/jupyter.sh
RUN useradd --create-home --shell /bin/bash user && echo 'user ALL=(ALL) NOPASSWD:ALL' >/etc/sudoers.d/user
USER user
WORKDIR /home/user
