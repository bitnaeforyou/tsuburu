# The Android build, as a container on a build server.
#
# The release APK is built here, unsigned, and signed afterwards on the machine
# that holds the key (tools/publish-release.sh). Every version below is the one
# the last release built on that machine was made with, so a package built here
# carries the same toolchain; change one only on purpose.
#
# The SDK is read-only at run time (the build runs as an unprivileged user),
# so every package Gradle could want has to be installed here.

# Held to the digest its tag pointed at when it was last checked, so a tag that
# moves cannot change what is built. JDK 21: the Android gradle plugin refuses
# a newer one.
FROM eclipse-temurin:21-jdk-noble@sha256:94b1944cddd1829ecf6adec6f7b0dd9eb8727320d91309cf053ee9429baf5630

# Build scripts are compiled for the build machine itself, so a host C
# compiler and linker are needed beside the NDK's.
RUN apt-get update && apt-get install -y --no-install-recommends \
        build-essential \
        ca-certificates \
        curl \
        unzip \
        xz-utils \
    && rm -rf /var/lib/apt/lists/*

ARG CMDLINE_TOOLS=commandlinetools-linux-17093898_latest.zip
ARG CMDLINE_TOOLS_SHA256=c71a5ad028f8cd0ed744b0876beb0007f93d082a7ba3e215685bb2b6420da9d3
# sdkmanager always installs a package's newest revision and cannot be asked
# for another, so the revision is checked instead: a new one stops the image
# build rather than slipping into a release.
ARG PLATFORM_REVISION=2
ENV ANDROID_HOME=/opt/android-sdk
RUN curl -fsSL -o /tmp/cmdline-tools.zip "https://dl.google.com/android/repository/$CMDLINE_TOOLS" \
    && echo "$CMDLINE_TOOLS_SHA256  /tmp/cmdline-tools.zip" | sha256sum -c - \
    && mkdir -p "$ANDROID_HOME/cmdline-tools" \
    && unzip -q /tmp/cmdline-tools.zip -d "$ANDROID_HOME/cmdline-tools" \
    && mv "$ANDROID_HOME/cmdline-tools/cmdline-tools" "$ANDROID_HOME/cmdline-tools/latest" \
    && rm /tmp/cmdline-tools.zip \
    && yes | "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" --licenses > /dev/null \
    && "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" --install \
        "platforms;android-36" \
        "build-tools;35.0.0" \
        "ndk;27.1.12297006" \
    && grep -qx "Pkg.Revision=$PLATFORM_REVISION" "$ANDROID_HOME/platforms/android-36/source.properties" \
    && chmod -R a+rX "$ANDROID_HOME"
ENV NDK_HOME=/opt/android-sdk/ndk/27.1.12297006

ARG NODE_VERSION=v22.23.2
ARG NODE_SHA256=d60acfe00a2932254bb0ad20e01b0d74397a0875595de719654b214f4b03f307
RUN curl -fsSL -o /tmp/node.tar.xz "https://nodejs.org/dist/$NODE_VERSION/node-$NODE_VERSION-linux-x64.tar.xz" \
    && echo "$NODE_SHA256  /tmp/node.tar.xz" | sha256sum -c - \
    && mkdir -p /opt/node \
    && tar -xJf /tmp/node.tar.xz -C /opt/node --strip-components=1 \
    && rm /tmp/node.tar.xz \
    && chmod -R a+rX /opt/node

# /cargo and /rustup are the names the build already maps every source path
# to, so here the mapping changes nothing and no path of this machine can be
# written into the binary. /cargo is left writable for cargo's lock and cache
# files; its registry and git caches are mounted over it at run time.
ARG RUSTUP_VERSION=1.29.4
ARG RUSTUP_SHA256=dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13
ARG RUST_TOOLCHAIN=1.98.0
ENV RUSTUP_HOME=/rustup \
    CARGO_HOME=/cargo \
    RUSTUP_TOOLCHAIN=$RUST_TOOLCHAIN
RUN curl -fsSL -o /tmp/rustup-init "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/x86_64-unknown-linux-gnu/rustup-init" \
    && echo "$RUSTUP_SHA256  /tmp/rustup-init" | sha256sum -c - \
    && chmod +x /tmp/rustup-init \
    && /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain "$RUST_TOOLCHAIN" \
        --target aarch64-linux-android \
    && rm /tmp/rustup-init \
    && chmod -R a+rX /rustup /cargo \
    && chmod a+rwx /cargo

ENV PATH=/cargo/bin:/opt/node/bin:$PATH
