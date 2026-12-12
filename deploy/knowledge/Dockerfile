FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates ffmpeg \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o 65532 -g 65532 -m 0700 /data
COPY --chmod=0755 wisland-knowledge-server /usr/local/bin/
USER 65532:65532
WORKDIR /data
ENTRYPOINT ["/usr/local/bin/wisland-knowledge-server"]
