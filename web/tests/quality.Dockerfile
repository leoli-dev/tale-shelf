# From the repository root, build a static gateway with the synthetic UI only.
# docker build -f web/tests/quality.Dockerfile -t fe23-ui .
# docker run --rm -p 127.0.0.1:18423:443 fe23-ui
# https://localhost:18423/tests/quality.html  (also ?glass&dark or ?empty)
# In-memory examples only. CSP blocks media. Never enter actual credentials.
# ?case=quote412 or ?case=412 — choose a new model in personal history,
# request a quote, then (412 only) check all three grants and submit.
# ?case=422 — approve a review or request repair. Simulates invalidation.
# ?case=unknown — a committed write loses its reply. Compare retry key,
# grants and payload in the write log after closing the report.
# ?case=exhaust — select segment 2 and a defect, grant both costs and repair.
# ?case=local-unknown&glass&dark&checkOnly — at 320px verify disclosure,
# two separate report actions, retry after lost reply with identical key.
# Repeat without glass & dark for Reading Room.
# ?case=local — check a rendition in the section panel, consent, then
# open its private review. Shift+L simulates playing with CSP blocking media.
# Confirm segment 3, both charges, then inspect the new unselected version.
# ?partial — resume only the ordinary paused member. Running reserved
# jobs appear in the queue, second batch and section panel in all scenarios.
# Job controls simulate pause, plus ordinary resume for the mixed batch.
# Reset with reload. No worker, billing, actual playback or persistence.
FROM node:22.16.0-bookworm-slim AS fixture
WORKDIR /web
COPY web/package*.json ./
RUN npm ci
COPY web/tsconfig.json ./
COPY web/src ./src
COPY web/tests/quality.html web/tests/quality.tsx web/tests/quality-fixture.mjs ./tests/
RUN node --input-type=module -e 'import {build} from "vite"; await build({build:{rollupOptions:{input:"tests/quality.html"}}})'

FROM caddy:2.10.0-alpine AS gateway
COPY --from=fixture /web/dist /fixture
RUN printf 'localhost {\n tls internal\n root * /fixture\n file_server\n}\n' > /etc/caddy/Caddyfile
