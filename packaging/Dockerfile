FROM debian:stable-slim
LABEL org.opencontainers.image.source="https://github.com/MadhuKoppu/netrai" \
      org.opencontainers.image.description="The browser for AI agents. Opens real websites and lets an agent read, click, type and sign in." \
      org.opencontainers.image.licenses="Apache-2.0" \
      io.modelcontextprotocol.server.name="io.github.MadhuKoppu/netrai"
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates fontconfig fonts-dejavu-core fonts-liberation && rm -rf /var/lib/apt/lists/*
RUN useradd --create-home netrai
ARG TARGETARCH
COPY dist/${TARGETARCH}/netrai /usr/local/bin/netrai
USER netrai
WORKDIR /home/netrai
ENTRYPOINT ["netrai"]
CMD ["mcp"]
