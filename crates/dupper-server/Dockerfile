# Library server for the NAS. Build from the repository root:
#   docker build -f crates/dupper-server/Dockerfile -t dupper-server .
# trixie: the prebuilt ONNX Runtime needs glibc 2.38+.
FROM rust:1-trixie AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release -p dupper-server \
    && mkdir /out && cp target/release/dupper-server /out/ \
    && (cp target/release/*.so* /out/ 2>/dev/null || true)

# Microsoft's official ONNX Runtime (runs on CPUs without AVX, like the J4125),
# from its NuGet package, checked by SHA-256.
FROM debian:trixie-slim AS ort
RUN apt-get update && apt-get install -y --no-install-recommends curl ca-certificates unzip \
    && curl -fsSL -o /ort.nupkg https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.32.0/microsoft.ml.onnxruntime.1.32.0.nupkg \
    && echo "a9150bc2992cbbb6722070da9910e1ffa989a8bfc67bdd5bb8e745ca755641db  /ort.nupkg" | sha256sum -c - \
    && mkdir /ort && unzip -j /ort.nupkg 'runtimes/linux-x64/native/*' -d /ort

FROM debian:trixie-slim
# FFmpeg makes previews of HEIC, RAW and video frames.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ffmpeg ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/ /app/
COPY --from=ort /ort/ /app/
ENV LD_LIBRARY_PATH=/app \
    ORT_DYLIB_PATH=/app/libonnxruntime.so \
    DUPPER_DATA=/data \
    DUPPER_PORT=8790 \
    DUPPER_PATHS="Z:\\=/media"
VOLUME /data
EXPOSE 8790
ENTRYPOINT ["/app/dupper-server"]