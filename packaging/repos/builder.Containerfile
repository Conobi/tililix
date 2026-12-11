# Pinned by digest: this image runs with the signing key mounted. Bump it deliberately.
FROM docker.io/library/debian:13@sha256:3cda3ca472ce45507a5109c6a3907093e24d9ae67d55954c9a07a45665dafba2
ENV PYTHONDONTWRITEBYTECODE=1 DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
 && apt-get install -y --no-install-recommends apt-utils ca-certificates createrepo-c gnupg python3 python3-defusedxml python3-pytest rpm xz-utils \
 && rm -rf /var/lib/apt/lists/*
