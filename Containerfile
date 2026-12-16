# Package the release from a bookworm-compatible builder after tests pass.
FROM docker.io/library/debian:bookworm-slim@sha256:311f7a192fd9a92b165a86b32fa3aae9005b11849bfb1db2d4fd784559ee464f
COPY --chmod=0755 target/release/familiar /usr/local/bin/familiar
ENV FAMILIAR_LISTEN=0.0.0.0:8787 FAMILIAR_DB=/data/familiar.db FAMILIAR_TOKEN_FILE=/data/familiar.token
EXPOSE 8787
ENTRYPOINT ["/usr/local/bin/familiar"]
CMD ["serve"]
