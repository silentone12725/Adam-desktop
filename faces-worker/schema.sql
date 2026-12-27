-- What the first app to look at a picture found. `key` is the SHA-256 of the picture's address.
CREATE TABLE IF NOT EXISTS entries (
  key      TEXT PRIMARY KEY,
  payload  TEXT NOT NULL          -- {"width":…,"height":…,"faces":[[x,y,w,h],…]}
);
-- The operator's own coordinates, served ahead of what the app sent. No route of the worker writes here:
-- only `override.mjs`, through the operator's Cloudflare login.
CREATE TABLE IF NOT EXISTS overrides (
  key      TEXT PRIMARY KEY,
  url      TEXT NOT NULL,         -- the picture, so that the list can be read
  payload  TEXT NOT NULL
);
