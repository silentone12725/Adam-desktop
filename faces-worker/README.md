# Shared face coordinates

A Cloudflare Worker and D1 table holding where the faces are in artists' header pictures, so that the native app does
not have to run its face detector on a picture others already looked at. Deployed at
`https://adam-faces.technicalguy0725.workers.dev`.

- `GET /v1/faces/<sha256 of the picture's address>` answers with `{"width","height","faces":[[x,y,w,h]]}` or 404.
- `POST /v1/faces` takes `{"url","width","height","faces"}`. Only Apple picture addresses are accepted. A picture is given
  out only after **two different networks** (two providers, as Cloudflare's ASN) sent agreeing boxes; until then only a keyed hash of the
  first sender's network is kept. At most 50,000 pictures and 10,000 unconfirmed ones are kept (`MAX_ENTRIES`,
  `MAX_PENDING`); a full waiting list drops its oldest
  row, a full confirmed list takes no more. Uploads are limited to 20 a minute per address.
- **Overrides:** `node override.mjs` opens a page on this machine where you draw the boxes for an artist yourself. An
  override is served ahead of everything else and no request to the worker can change it: it is written only through
  your Cloudflare login. The app asks the service before its own cache, so a correction reaches it at its next start.

The app uses it only when telemetry is turned on and `ADAM_FACES_URL` names the service (no address is built in).

Run it on this machine:

    npx wrangler d1 execute adam-faces --local --file schema.sql
    npx wrangler dev --port 8799

Redeploy: `npx wrangler deploy`. A new account first needs `wrangler d1 create adam-faces` (put the id in
`wrangler.toml`).

Before deploying this version, apply the schema and set the secret (without it, uploads answer 503):

    npx wrangler d1 execute adam-faces --remote --file schema.sql
    npx wrangler secret put PEPPER
