# The Linux release tier's image, x64 and arm64 (docs/release-runners.md): ubuntu 22.04, so the archives keep glibc 2.35 as on GitHub's ubuntu-22.04 image,
# with the tools release.yml's build expects that image to have (wget for setup-mold; the libraries libcef.so links against, which GitHub's image has). The runner itself, rustup and every cache live in the volume at /home/runner
# (scripts/ci-linux/entrypoint.sh installs what is missing there), so the image is the same on any machine and holds no credential.
FROM ubuntu:22.04
ARG UID=1000
ENV DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends \
      ca-certificates curl git git-lfs sudo python3 python3-venv build-essential pkg-config clang libclang-dev lld perl make file binutils \
      xz-utils zstd unzip zip jq patchelf ninja-build libicu70 tzdata openssh-client rsync gnupg lsb-release wget \
      libnss3 libatk1.0-0 libatk-bridge2.0-0 libatspi2.0-0 libcups2 libdbus-1-3 libxdamage1 libxfixes3 libxcomposite1 libxrandr2 libxshmfence1 \
      libpango-1.0-0 libcairo2 libgbm1 libdrm2 libgtk-3-0 libasound2 \
    && rm -rf /var/lib/apt/lists/*
# pinned by sha256, for both architectures
RUN set -eu; cd /tmp; \
    get() { curl -sSfLo "$3" "$1"; echo "$2  $3" | sha256sum -c -; }; \
    case "$(uname -m)" in \
      x86_64) C=x86_64; N=x64; G=amd64; \
        CS=3cb3dd247b6a1de2d0f4b20c6fd4326c9024e894cebc9dc8699758887e566ca7; NS=cdeb8670a0c81f51b4dc4ac61919f9b1ad917b304bf8221eb939570663d240f8; \
        SS=aa73c7270c997894038c0d8f0d297865f57569e1687883322bc431713d4bb9dd; GS=09e70fd99387e52be0194131aafbac111d3404970ccc0a936f77654bba5f691e;; \
      aarch64) C=aarch64; N=arm64; G=arm64; \
        CS=a343c6294f770742904e6a6792e0956b5ff8212abfb63cac99237de2e210fa0f; NS=2babb9eb5264860d540849f4b064a6fbdebcdc323657d9d382ce23d313fd5e09; \
        SS=3e47fc4a71b1ddd1b4294a0de9d34498922fdf41e3cd0bda5df3954e3d6deb9d; GS=46bb1b078dc84ce817b6a14dc1eeb3e1d7c7e6c16f61a84b73ed8a2f4466df02;; \
      *) echo "no image for $(uname -m)" >&2; exit 1;; \
    esac; \
    get "https://github.com/Kitware/CMake/releases/download/v3.31.10/cmake-3.31.10-linux-$C.tar.gz" $CS c.tgz; \
    tar -xzf c.tgz -C /usr/local --strip-components=1; rm c.tgz; \
    get "https://nodejs.org/dist/v22.23.5/node-v22.23.5-linux-$N.tar.xz" $NS n.txz; \
    tar -xJf n.txz -C /usr/local --strip-components=1 --exclude='*.md' --exclude=LICENSE; rm n.txz; \
    get "https://github.com/mozilla/sccache/releases/download/v0.19.0/sccache-v0.19.0-$C-unknown-linux-musl.tar.gz" $SS s.tgz; \
    tar -xzf s.tgz; install -m755 sccache-*/sccache /usr/local/bin/sccache; rm -rf s.tgz sccache-*; \
    get "https://github.com/cli/cli/releases/download/v2.108.0/gh_2.108.0_linux_$G.tar.gz" $GS g.tgz; \
    tar -xzf g.tgz; install -m755 gh_*/bin/gh /usr/local/bin/gh; rm -rf g.tgz gh_*
# the job user, with sudo as GitHub's image has it (release.yml installs its system libraries with apt)
RUN useradd -m -u $UID -s /bin/bash runner && echo 'runner ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/runner && chmod 440 /etc/sudoers.d/runner
COPY entrypoint.sh /opt/bp/entrypoint.sh
USER runner
WORKDIR /home/runner
ENTRYPOINT ["/opt/bp/entrypoint.sh"]
