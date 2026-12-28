-- One row per device: the latest ping wins, so a reinstall (same device id) updates the row instead of adding one.
CREATE TABLE IF NOT EXISTS devices (
  device_id   TEXT PRIMARY KEY,      -- HMAC of the client's device hash with the server pepper
  first_seen  INTEGER NOT NULL,      -- unix seconds
  last_seen   INTEGER NOT NULL,
  payload     TEXT NOT NULL          -- the validated ping, JSON
);
-- One row per (device, OS user): counts users separately from devices. Only standard-level pings carry a user id,
-- so minimal devices have no row here.
CREATE TABLE IF NOT EXISTS users (
  user_id     TEXT PRIMARY KEY,
  device_id   TEXT NOT NULL,
  last_seen   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS devices_last_seen ON devices(last_seen);
CREATE INDEX IF NOT EXISTS users_last_seen ON users(last_seen);
-- The per-device user count and the forget route look users up by device.
CREATE INDEX IF NOT EXISTS users_device ON users(device_id);

-- New devices counted per UTC day: the cheap one-row read behind the daily new-device cap, and the operator's view of
-- how many devices appeared each day.
CREATE TABLE IF NOT EXISTS daily_counts (
  day         TEXT PRIMARY KEY,      -- YYYY-MM-DD, UTC
  new_devices INTEGER NOT NULL
);
