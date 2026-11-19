# The clean room: a plain distribution image plus an unprivileged user.
# Nothing else is installed here on purpose: the package's own dependencies
# must pull everything it needs (see pkg-smoke.sh).
ARG BASE
FROM ${BASE}
RUN useradd --create-home --uid 1001 --shell /bin/sh smoke
# Ubuntu's image drops translations and docs at install time; a real system
# keeps them, and the smoke test checks the package ships them.
RUN rm -f /etc/dpkg/dpkg.cfg.d/excludes
# Arch's image keeps translations and docs out of every package (NoExtract).
RUN if [ -f /etc/pacman.conf ]; then sed -i '/^NoExtract/d' /etc/pacman.conf; fi
# Marks the images run.sh prunes: only dangling images carrying it are removed.
LABEL tililix.smoke=1
