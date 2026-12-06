FROM debian:trixie-slim AS base
RUN apt-get update && apt-get install -y --no-install-recommends fish ca-certificates && rm -rf /var/lib/apt/lists/*

FROM base AS build
RUN apt-get update && apt-get install -y --no-install-recommends build-essential libssl-dev zlib1g-dev curl gnupg && rm -rf /var/lib/apt/lists/*
WORKDIR /src
ARG OPENSSH=openssh-10.6p2
ARG SHA256=9ae44872090cf2f06b3cf9ff147e7f16f309671340763ed2f99248398ae29d5b
ARG SIGNER=7168B983815A5EEF59A4ADFD2A3F414E736060BA
RUN B=https://cdn.openbsd.org/pub/OpenBSD/OpenSSH \
 && curl -fsSLO $B/portable/$OPENSSH.tar.gz \
 && curl -fsSLO $B/portable/$OPENSSH.tar.gz.asc \
 && curl -fsSLO $B/RELEASE_KEY.asc \
 && echo "$SHA256  $OPENSSH.tar.gz" | sha256sum -c - \
 && gpg --import RELEASE_KEY.asc \
 && gpg --status-fd 1 --verify $OPENSSH.tar.gz.asc $OPENSSH.tar.gz | grep -q "VALIDSIG $SIGNER" \
 && tar xzf $OPENSSH.tar.gz \
 && cd $OPENSSH \
 && ./configure --prefix=/usr/local --sysconfdir=/etc/ssh --with-privsep-path=/var/empty --with-privsep-user=sshd \
 && make -j2 && make install-nokeys

FROM base AS new
COPY --from=build /usr/local /usr/local
COPY entrypoint.sh /entrypoint.sh
RUN useradd -r -d /var/empty -s /usr/sbin/nologin sshd && mkdir -p /var/empty /run/sshd \
 && useradd -m -s /bin/sh alice && echo 'alice:s3cret' | chpasswd \
 && useradd -m -s /usr/bin/fish fisher && echo 'fisher:s3cret' | chpasswd \
 && mkdir -p /etc/ssh && printf 'PasswordAuthentication yes\nPubkeyAuthentication yes\nLogLevel VERBOSE\n' > /etc/ssh/sshd_config
ENV SSHD=/usr/local/sbin/sshd
ENTRYPOINT ["/entrypoint.sh"]

FROM base AS stock
RUN apt-get update && apt-get install -y --no-install-recommends openssh-server && rm -rf /var/lib/apt/lists/*
COPY entrypoint.sh /entrypoint.sh
RUN mkdir -p /run/sshd \
 && useradd -m -s /bin/sh alice && echo 'alice:s3cret' | chpasswd \
 && useradd -m -s /usr/bin/fish fisher && echo 'fisher:s3cret' | chpasswd \
 && printf 'PasswordAuthentication yes\nPubkeyAuthentication yes\nUsePAM no\nLogLevel VERBOSE\n' > /etc/ssh/sshd_config.d/overseer.conf
ENV SSHD=/usr/sbin/sshd
ENTRYPOINT ["/entrypoint.sh"]
