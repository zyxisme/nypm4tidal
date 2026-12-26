# syntax=docker/dockerfile:1
# The release binary is a static musl executable with the frontend and the
# TIDAL API client embedded, so a scratch image is enough.
FROM scratch
WORKDIR /data
ENV NYPMTIDAL_HOST=0.0.0.0 \
    NYPMTIDAL_PORT=3000 \
    NYPMTIDAL_DATA_DIR=/data
COPY target/x86_64-unknown-linux-musl/release/nypm4tidal /nypm4tidal
EXPOSE 3000
VOLUME ["/data"]
ENTRYPOINT ["/nypm4tidal"]
