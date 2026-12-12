# Build environment of the patched WPE WebKit: the Debian testing toolchain and the build dependencies of the wpewebkit source
# package, on aarch64 (the box's architecture; the host is an Apple silicon Mac, so Docker runs it natively).
# Used by build.sh. The image holds no sources; they are fetched and built in the mounted work directory.
FROM debian:testing

ENV DEBIAN_FRONTEND=noninteractive
# The Debian source index is needed for build-dep.
RUN sed -i 's/^Types: deb$/Types: deb deb-src/' /etc/apt/sources.list.d/debian.sources \
 && apt-get update -qq \
 && apt-get install -y -qq --no-install-recommends \
        build-essential devscripts dpkg-dev fakeroot quilt ccache ca-certificates curl xz-utils git ninja-build \
 && apt-get build-dep -y -qq wpewebkit \
 && apt-get clean && rm -rf /var/lib/apt/lists/*

# ccache keeps the objects in the mounted work directory, so that a rebuild after a change of the patches recompiles only what the
# patches touch.
ENV CCACHE_DIR=/work/ccache CCACHE_MAXSIZE=20G CCACHE_COMPRESS=1 CCACHE_SLOPPINESS=pch_defines,time_macros
WORKDIR /work
