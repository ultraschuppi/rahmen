# syntax=docker/dockerfile:1
# Container image of rahmen, built by the release workflow from the release's program files
# (they are static, so the image holds nothing else). The build context is a folder with
#   bin/amd64, bin/arm64, bin/armv7, bin/armv6   the program for each platform
#   data/                                         an empty folder
# To build it yourself, put your program at bin/<platform> and run
#   docker build -f deploy/Dockerfile -t rahmen <context>
FROM scratch
ARG TARGETARCH
ARG TARGETVARIANT
COPY --chmod=755 bin/${TARGETARCH}${TARGETVARIANT} /rahmen
COPY --chown=1000:1000 data/ /data/
ENV RAHMEN_DATA=/data \
    RAHMEN_LISTEN=0.0.0.0:8765 \
    RAHMEN_CONTAINER=1
# not root; a mounted data folder must be writable for user 1000 (or start with --user)
USER 1000:1000
VOLUME /data
EXPOSE 8765
LABEL org.opencontainers.image.title="rahmen" \
      org.opencontainers.image.description="Home server for the Samsung EM32DX e-paper photo frame" \
      org.opencontainers.image.source="https://github.com/ultraschuppi/rahmen" \
      org.opencontainers.image.licenses="MIT"
ENTRYPOINT ["/rahmen"]
