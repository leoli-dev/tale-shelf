FROM node:22.16.0-bookworm-slim AS thorium
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl fonts-noto-cjk libnss3 libnspr4 libatk1.0-0 libatk-bridge2.0-0 libatspi2.0-0 libcups2 libdbus-1-3 libdrm2 libxkbcommon0 libxcomposite1 libxdamage1 libxfixes3 libxrandr2 libgbm1 libasound2 libgtk-3-0 libpango-1.0-0 libcairo2 libx11-xcb1 libxcb1 libxext6 libx11-6 libxshmfence1 libxrender1 libxss1 libxtst6 && rm -rf /var/lib/apt/lists/*
RUN curl -fL --retry 2 -o /tmp/thorium.deb https://github.com/Alex313031/Thorium-Raspi/releases/download/M138.0.7204.303/thorium-browser_138.0.7204.303_arm64.deb && (dpkg -i /tmp/thorium.deb || (apt-get update && apt-get install -fy))
WORKDIR /work
RUN npm install --no-save playwright-core@1.53.2

FROM thorium AS https-audio
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg libnss3-tools python3 && rm -rf /var/lib/apt/lists/*

FROM thorium AS shell-checks

FROM https-audio AS acceptance-capture
# Only the video encoder utility; no Playwright browser is downloaded.
RUN npx playwright-core install ffmpeg
