# tsuburu in a container.
#
# The program is the same one the downloads carry; what the image adds is the
# two things its Linux recognition needs and a desktop would have to install by
# hand - tesseract, with the languages hitomi's pages are actually written in,
# and ffmpeg to decode an AVIF page for it.

# Each base is held to the digest its tag pointed at when it was last checked,
# so a tag that moves cannot change what is built. The tag stays beside it as
# the name to look up when refreshing the digest.
FROM node:22-slim@sha256:c88745c2d38bc82ba20d2bdfdb18423b1d2b8968dbcfc6dbae140044ed14b31e AS web
WORKDIR /web
# The lockfile alone first, so a change to the source does not re-resolve every
# dependency.
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1-slim-bookworm@sha256:47145dcd375f5f2a29b245a79009b5a341c6001cf42e9bff5f5e5ab9f4abf16a AS build
WORKDIR /src
# `ring` compiles C, so the toolchain needs a C compiler.
RUN apt-get update && apt-get install -y --no-install-recommends \
        build-essential \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
# rust-embed reads this at compile time; the frontend is already built.
COPY --from=web /web/dist/ web/dist/
# Where this was published from, so the program can offer the corpus and say
# when there is a newer one. Not written in the source: the image may be built
# somewhere other than where it is published.
ARG TSUBURU_RELEASES=""
RUN TSUBURU_RELEASES="$TSUBURU_RELEASES" cargo build --release --locked -p tsuburu

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
# kor/jpn/eng/chi_sim/chi_tra are what the works are in; Chinese comes in
# both scripts because hitomi does not say which a work uses, and the
# recognition asks for the two together. `osd` is what tesseract wants for
# page orientation.
#
# ImageMagick is what turns an AVIF page into something tesseract reads. It is
# third in the list the recognition tries, and the one worth carrying: ffmpeg
# is first but brings four hundred megabytes of codecs for the one it needs,
# and avifdec is small but cannot resize, which is the step the recognition
# depends on - a page read at its full two thousand pixels comes back worse
# than the same page at eleven hundred.
RUN apt-get update && apt-get install -y --no-install-recommends \
        tesseract-ocr \
        tesseract-ocr-kor \
        tesseract-ocr-jpn \
        tesseract-ocr-eng \
        tesseract-ocr-chi-sim \
        tesseract-ocr-chi-tra \
        tesseract-ocr-osd \
        imagemagick \
        ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=build /src/target/release/tsuburu /usr/local/bin/tsuburu

# Not root: the only thing this writes is its own data directory. The
# directory is made and handed over before it is declared a volume, so an
# empty named volume inherits the ownership rather than arriving root-owned.
RUN useradd --create-home --uid 10001 tsuburu \
    && mkdir -p /data && chown tsuburu:tsuburu /data
USER tsuburu
WORKDIR /home/tsuburu

# Where `directories` puts a Linux data directory, and so where the databases,
# the model and anything imported live. Mount this to keep them.
ENV XDG_DATA_HOME=/data
# Tells the program its update button cannot work here: the binary belongs to
# root and goes with the image. Updating is pulling a newer image.
ENV TSUBURU_CONTAINER=1
VOLUME ["/data"]

EXPOSE 8420
# 0.0.0.0 because a port published out of a container never reaches the
# loopback inside it, and no browser to open.
ENTRYPOINT ["tsuburu"]
CMD ["serve", "--host", "0.0.0.0", "--port", "8420", "--no-open"]
