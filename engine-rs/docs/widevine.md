# Widevine CDM specification for the Rust port

Source of truth: `engine/utils/aacstream/cdm/*.go` (package `wv`), its caller
`engine/utils/aacstream/wvkey/key.go`, and the glue in `engine/utils/aacstream/aacstream.go`. Every claim
carries `file:line` (paths relative to the repository root). Claims not verifiable from the code are marked
**unverified**. The real device identity files were not read; only their names and locations are cited.
Nothing was changed in the code.

Contents

1. Summary and surprises
2. End-to-end flow
3. Init data (PSSH) construction
4. Identity files and selection
5. License request: every operation in order
6. Transport wrapper (JSON) and response handling
7. License response: every operation in order
8. Protobuf messages and fields used
9. Randomness
10. Error cases and panics
11. Mapping to Rust crates
12. The `rsa` crate timing advisory (RUSTSEC-2023-0071) and the libcrypto alternative
13. Test fixtures, known-answer vectors, randomised steps

---

## 1. Summary and surprises

The CDM is a small software Widevine L3 client: one RSA-2048 device key, one pre-serialised
`ClientIdentification` blob, no service-certificate exchange, no response-signature check. The spec the Rust
port needs is short: 1 request-building routine (about 100 lines of Go) and 1 key-unwrapping routine
(about 60 lines). Where the code differs from what the task assumed:

* **There is no service-certificate parsing and privacy mode is dead code.** `CDM.privacyMode` and
  `CDM.signedDeviceCertificate` are declared (`cdm/cdm.go:29-30`), read inside the `if c.privacyMode` branch
  (`:130-171`), and **never assigned anywhere** (grep over the module finds no other reference; there is no
  `SetServiceCertificate`). The branch would nil-dereference if it ever ran. The shipped flow always sends
  the plain `ClientIdentification` (`:172-177`). The privacy-mode algorithm is documented below only for
  completeness (5.8); a Rust port should not implement it.
* **The PKCS#1 to PKCS#8 fallback is not in the CDM.** `NewCDM` accepts only a PEM block labelled exactly
  `RSA PRIVATE KEY` holding PKCS#1 (`cdm/cdm.go:41-49`). The fallback exists only in the identity validator
  `validKey`, which accepts PKCS#1 *or* PKCS#8 RSA keys (`cdm/identity.go:37-49`). A PKCS#8 identity would
  pass validation, be stored/migrated, and then fail every license request with a decode error. The Rust
  port should accept both formats in the CDM (a strict superset of Go's behaviour; section 4.3).
* **There are no cryptographic tests for the CDM.** `cdm/` has only `identity_test.go` (identity file
  handling, key generation, validation). `GetLicenseRequest` and `GetLicenseKeys` are not exercised by any
  test in the module and no known-answer vector for them exists in the repository (section 13).
* **The license response signature is not verified**: `SignedLicense.Signature` is ignored and only the
  encryption key is derived (`cdm/cdm.go:210-230`).
* **Malformed input panics instead of returning errors** in `GetLicenseKeys` (section 10). The Rust port
  must return errors in those cases.
* **Unknown protobuf fields are kept by Go and dropped by prost.** Go's `proto.Unmarshal`/`Marshal` round
  trip preserves unknown fields; prost does not. This matters for the client-ID blob (5.6) and for
  re-marshalling the request for the KDF context (7.4).
* **The key-derivation context is re-marshalled, not the original bytes**: the license request message is
  parsed back out of the request and marshalled again (`cdm/cdm.go:201-208`). The Rust port should keep the
  exact bytes it signed instead (they are the same bytes; section 7.4).
* **`InitConstants` runs on every key acquisition** (`wvkey/key.go:23-25`, `aacstream.go:289`), re-reading
  the identity files each time, while `NewDefaultCDM` reads the package globals `DefaultPrivateKey` and
  `DefaultClientID` **without** taking `initMu` (`cdm/cdm.go:82-84` vs `identity.go:35,95-97`): a benign
  data race in Go. The Rust port should load the identity once (reload on demand) and hand it to the CDM.
* **A built-in fallback identity (RSA key plus client-ID blob) is embedded in the source** at
  `cdm/consts.go:11-13` and used when no identity is found (`identity.go:135`). It was not copied anywhere
  in this document.
* The identity-generation path (`identity.go:141-203`) produces a self-signed certificate that the license
  server rejects (`identity.go:93-94`: code -42585, matching the project memory note). It is opt-in
  (`ADAM_GENERATE_IDENTITY=1`, `:123`). A port should not carry it by default (section 4.5).

---

## 2. End-to-end flow

`AcquireKey(ctx, adamID, kidBase64, uriPrefix, token, mutoken, forceRefresh)`
(`engine/utils/aacstream/aacstream.go:264-299`):

1. cache lookup by `(kid, uriPrefix)` unless `forceRefresh` (`:265-269`);
2. `getPSSH("", kidBase64)` builds the init data (section 3, `:42-82`);
3. HTTP headers `authorization: Bearer <token>` and `x-apple-music-user-token: <mutoken>` on the resty
   client (`:276-279`, resty client with `licenseTransport`);
4. `wvkey.Key.GetKey(...)` (`wvkey/key.go:28-90`): base64-decode the PSSH, `NewDefaultCDM(initData)`,
   `GetLicenseRequest()`, send it through `BeforeRequest`, unwrap the reply through `AfterRequest`,
   `GetLicenseKeys(request, response)`, select the keys;
5. URL: `https://play.itunes.apple.com/WebObjects/MZPlay.woa/wa/acquireWebPlaybackLicense` (`:292`);
6. `CdmInit()` = `InitConstants()` is called just before the request (`:289`);
7. result cached only if `err == nil && len(key) > 0` (`:294-296`).

Key selection (`wvkey/key.go:76-86`): for every returned key whose `Type == License_KeyContainer_CONTENT`
(value 2, `cdm/wv_proto2.pb.go:386`), `keybt = key.Value` (the **last** content key wins) and the hex of
each content key is concatenated into a `command` string that `AcquireKey` ignores (`:291`:
`_, keyBytes, ivBytes, err := k.GetKey(...)`). No content key gives an empty key and a nil error.
The IV is **not** read from the license: `AfterRequest` returns 16 zero bytes ("Apple Music's CBCS key
contexts use a fixed zero IV", `aacstream.go:169-170`).

---

## 3. Init data (PSSH) construction

`getPSSH(contentId, kidBase64)` (`aacstream.go:42-82`), tests `aacstream_test.go:16-59`:

1. KID bytes: `""` or the 22-character `"AAAAAAAAAAAAAAAAAAAAAA"` -> 16 zero bytes (`:47-51`); otherwise decode
   with the first alphabet that succeeds out of `StdEncoding`, `RawStdEncoding`, `URLEncoding`,
   `RawURLEncoding` after `TrimSpace` (`decodeKIDBase64`, `:85-98`).
2. If longer than 16 bytes, keep the first 16 ("Apple MV playlists encode a 56-byte value", `:58-62`); if
   not exactly 16 -> error `invalid KID length N, want 16 bytes` (`:63-65`).
3. `contentIdEncoded = base64.StdEncoding(contentId)` (`:66`). The caller always passes `""`, so this is the
   empty string.
4. Marshal `WidevineCencHeader` (section 8) with: `key_id = [kid]` (field 2), `algorithm = AESCTR (1)`
   (field 1), `provider = ""` (field 3, **present but empty**: `new(string)`), `content_id = []byte("")`
   (field 4, **present but empty**: a non-nil empty slice in a proto2 `bytes` field is serialised),
   `policy = ""` (field 6, present but empty) (`:67-74`). prost: use `Option<String>`/`Option<Vec<u8>>` set to
   `Some("")`/`Some(vec![])` so the tags are emitted. Expected encoding for a given KID:
   `08 01 12 10 <kid> 1A 00 22 00 32 00` (verified by running `getPSSH` for the KID `0123456789abcdef`: `08011210303132333435363738396162636465661a0022003200`).
5. Prepend 32 bytes of ASCII `0123456789abcdef0123456789abcdef` (a fake PSSH box header, `:80-81`), then
   base64 (`StdEncoding`) (`:82-83`).

The CDM strips them again: `initData` shorter than 32 bytes -> error `initData not long enough`;
otherwise `proto.Unmarshal(initData[32:], &WidevineCencHeader)` (`cdm/cdm.go:50-56`).

---

## 4. Identity files and selection

### 4.1 Files (names and locations only)

* `device_private_key`: a PEM-encoded RSA private key.
* `device_client_id_blob`: raw bytes of a serialised `ClientIdentification` protobuf.
* Directory (`IdentityDir`, `cdm/identity.go:28-33`): `$ADAM_ADAMPLAY_DIR` if set, else `<appdir.Config()>/adamplay`
  (`appdir` is `engine/internal/appdir`; `configDir` is a variable only so tests can redirect it, `:23`).
* Legacy directories read for a one-way migration when `ADAM_ADAMPLAY_DIR` is **not** set
  (`:78-85,106-121`): `<cfg>/widevine` and `<parent of cfg>/musickit-sdk-linux/widevine`. The second
  belongs to another project: copy from it, never write to it or delete it (CLAUDE.md "musickit-sdk-linux").

### 4.2 Selection order (`InitConstants`, `:87-136`)

1. identity in `IdentityDir()` if `readIdentity` succeeds (both files readable, blob non-empty, key valid:
   `:54-64`);
2. a legacy identity (copied atomically into `IdentityDir()`, falling back to using it in place on copy
   failure, `:106-121`);
3. a freshly generated identity, only when `ADAM_GENERATE_IDENTITY=1` (`:123-134`);
4. the embedded default (`loadEmbedded`, `:135`, `consts.go:9-25`).

Writes are atomic: temp file in the same directory, `chmod`, write, `fsync`, rename (`writeFileAtomic`,
`:255-280`); the client-ID blob is written first and the key last (`persistIdentity`, `:68-76`), files mode
0600, directory mode 0700.

### 4.3 Key parsing

* In the CDM: `pem.Decode`; block must exist and `Type == "RSA PRIVATE KEY"`; `x509.ParsePKCS1PrivateKey`
  (`cdm/cdm.go:41-49`). Error text `failed to decode device private key`.
* In validation: any PEM block; PKCS#1 parse, else PKCS#8 parse requiring an RSA key (`identity.go:37-49`).
* Rust: parse with `rsa::RsaPrivateKey::from_pkcs1_pem` for `RSA PRIVATE KEY` and `from_pkcs8_pem` for
  `PRIVATE KEY`, trying both on either label (a superset of Go). Validation must use the same function as the
  CDM, so the two cannot disagree again.

### 4.4 Generated identity (documented, not recommended to port)

`generateIdentity` (`:141-203`): RSA-2048; PKCS#1 PEM `RSA PRIVATE KEY`; `DeviceCertificate{Type=USER_DEVICE(2),
SerialNumber=16 random bytes, CreationTimeSeconds=now, PublicKey=PKCS#1 DER of the public key,
SystemId=0x1000}` self-signed with RSA-PSS **SHA-256**, salt length = hash length, over the marshalled
certificate (`:176-184`); `ClientIdentification{Type=DEVICE_CERTIFICATE(1), Token=SignedDeviceCertificate{
DeviceCertificate, Signature}, ClientInfo=[company_name=Adam, model_name, architecture_name, device_name
(sanitised hostname), product_name=adam-<os>, build_info, widevine_cdm_version=14.0.0,
oem_crypto_security_patch_level=0]}` (`:186-251`). Per the comment and project memory the server rejects
such identities (code -42585), so there is no value in porting it unless the format changes.

---

## 5. License request: every operation in order

`CDM.GetLicenseRequest()` (`cdm/cdm.go:88-191`) with `NewCDM` (`:40-79`).

5.1 `NewCDM(privateKeyPEM, clientIDBlob, initData)`:
parse the key (4.3); check `len(initData) >= 32`; unmarshal `initData[32:]` into a `WidevineCencHeader`;
generate the 32-byte **session/request ID**: bytes `0..15` are random characters from the 16-character set
`ABCDEF0123456789` (uniform pick `frand.Intn(16)`), byte `16 = '0'`, byte `17 = '1'`, bytes `18..31 = '0'`
(`:58-69`).

5.2 Build the `SignedLicenseRequest` skeleton (`:89-100`):
`Type = LICENSE_REQUEST (1)`.

5.3 Build `LicenseRequest` (`:92-127`), field by field:

| Field (number) | Value |
|---|---|
| `ContentId.CencId.Pssh` (2.1.1) | the parsed `WidevineCencHeader` from 5.1 |
| `ContentId.CencId.LicenseType` (2.1.2) | `DEFAULT (1)` |
| `ContentId.CencId.RequestId` (2.1.3) | the 32-byte ID from 5.1 |
| `Type` (3) | `NEW (1)` |
| `RequestTime` (4) | `uint32(time.Now().Unix())` |
| `ProtocolVersion` (6) | `CURRENT (21)` (`wv_proto2.pb.go:90`) |
| `KeyControlNonce` (7) | `uint32(frand.Uint64n(math.MaxUint32))`, i.e. uniform in `[0, 2^32 - 2]` |

`KeyControlNonceDeprecated` (5) and `EncryptedClientId` (8) are not set.

5.4 Client identification, normal path (`:172-177`): `ClientId` (field 1) = `proto.Unmarshal(clientIDBlob)`
into a `ClientIdentification` (this validates required fields: `Type`, and `Name`/`Value` of every
`ClientInfo` entry, so a malformed blob errors here). The blob is then re-serialised by Go inside the
request. **Rust:** validate by decoding, but embed the **original blob bytes verbatim** as field 1
(length-delimited) so unknown fields survive; for a blob produced by Go or any canonical encoder the two
are byte-identical. Use a request-specific prost message with `bytes client_id = 1` (or write the tag/length
by hand) for this.

5.5 Serialise `LicenseRequest` -> `msgBytes` (`:179-183`). **These exact bytes are signed and used later as
the KDF context.**

5.6 Sign (`:184-188`): `hash = SHA-1(msgBytes)`; `signature = RSA-PSS-Sign(key, hash)` with hash SHA-1,
MGF1-SHA-1, **salt length = hash length (20 bytes)** (`PSSSaltLengthEqualsHash`), randomised by
`frand.Reader`. The signature is `modulus_bytes` long (256 for RSA-2048).

5.7 Output (`:190`): `proto.Marshal(SignedLicenseRequest{Type=1, Msg=<msgBytes>, Signature=sig})`. Field
order in the encoding is by field number (1, 2, 3).

5.8 Privacy mode (dead code, `:130-171`; for the record): `padlen = 16 - len(data) % 16` (PKCS#7, a full
block when already aligned; the `padlen == 0` check is unreachable); random 16-byte AES key and IV;
AES-128-CBC encrypt the padded client ID; `servicePublicKey = ParsePKCS1PublicKey(
signedDeviceCertificate.DeviceCertificate.PublicKey)`; `RSA-OAEP-SHA1` encrypt the AES key with an empty
label; `EncryptedClientId = {ServiceId=string(cert.ServiceId), ServiceCertificateSerialNumber=cert.SerialNumber,
EncryptedClientId=ciphertext, EncryptedClientIdIv=iv, EncryptedPrivacyKey=oaep}`; `ClientId` omitted. Not
reachable; do not port.

---

## 6. Transport wrapper (JSON) and response handling

`BeforeRequest` (`aacstream.go:113-140`): POST a JSON object (resty `SetBody(map)` -> JSON) to the license URL:

```
{"challenge": base64.Std(requestBytes), "key-system": "com.widevine.alpha",
 "uri": "<uriPrefix>,<kidBase64>", "adamId": "<adamID>", "isLibrary": false, "user-initiated": true}
```

`AfterRequest` (`aacstream.go:143-171`): parse the JSON body into
`PlaybackLicense{errorCode int, license string, renew-after int, status int}` (`:25-34`); if
`errorCode != 0 || status != 0` log (body truncated to 400 chars) and return `ErrLicenceRefused` wrapped as
`error in license response, code: N, status: M` (`:152-160`); otherwise `license = base64.Std.Decode(license)`
(error `failed to decode license: ...`) and return it with a 16-byte zero IV. The decoded bytes are the
serialised `SignedLicense`. Tests: `ckc_test.go:13-50`.

---

## 7. License response: every operation in order

`CDM.GetLicenseKeys(licenseRequest, licenseResponse)` (`cdm/cdm.go:195-257`).

7.1 `proto.Unmarshal(licenseResponse, &SignedLicense)` (field 4 `SessionKey`, field 2 `Msg` = `License`).
Error returned unchanged.

7.2 `proto.Unmarshal(licenseRequest, &SignedLicenseRequest)` and `msgForKdf = proto.Marshal(parsed.Msg)`
(`:201-208`). **Rust:** use the retained `msgBytes` from 5.5 instead (identical bytes, no round trip, no
dependence on prost's re-encoding).

7.3 **Session key unwrap** (`:210-213`): `RSA-OAEP-Decrypt(key, hash = SHA-1, MGF1 = SHA-1, label = empty)`
of `license.SessionKey` (field 4, 256 bytes for RSA-2048), with `frand.Reader` as the blinding source. The
plaintext is the AES session key (16 bytes in Widevine; Go accepts 16, 24 or 32 via `aes.NewCipher`
(`:215-218`) and errors otherwise).

7.4 **KDF, exactly** (`:220-230`):

```
kdf_input = 0x01                              // counter byte = 1 (encryption key)
          || "ENCRYPTION"  (10 ASCII bytes)   // 45 4E 43 52 59 50 54 49 4F 4E
          || 0x00                             // separator
          || msgBytes                         // the serialised LicenseRequest (5.5)
          || 0x00 0x00 0x00 0x80              // 128, big-endian u32 = key length in bits
enc_key   = AES-CMAC(session_key, kdf_input), tag size 16 bytes   // cmac.Sum(msg, block, block.BlockSize())
```

Literal in the source: `[]byte{1, 'E','N','C','R','Y','P','T','I','O','N', 0}` then the message then
`[]byte{0, 0, 0, 0x80}` (`:220-222`). The CMAC key is the session key, so the algorithm is AES-128-CMAC for
a 16-byte session key (AES-192/256 for longer keys). The 16-byte output is used as an AES-128 key
(`aes.NewCipher(encryptionKeyCmac)`, `:227`). **Only the encryption key (counter 1) is derived**; no
authentication keys, no MAC check on the response (section 1).

7.5 **Per-key decryption** (`:245-254`): for each entry `key` in `License.Key` (field 3 of the License,
`License_KeyContainer`: `Id` 1, `Iv` 2, `Key` 3, `Type` 4): AES-128-CBC decrypt `key.Key` with the derived
key and IV = `key.Iv` (16 bytes) without padding handling, then PKCS#7-style unpad by taking the last byte
`n` and dropping the last `n` bytes (`:232-244`, no validation). Output `Key{ID: key.Id, Type: *key.Type,
Value: unpadded}`. A real content key is 16 bytes (one padded 32-byte block).

7.6 Return all keys in order; the caller filters by `Type == CONTENT` (section 2).

---

## 8. Protobuf messages and fields used

Generated from `wv_proto2.pb.go` (proto2; line references are the Go struct fields). The Rust port needs
exactly these messages; field numbers are authoritative.

`WidevineCencHeader` (`pb.go:2605-2633`): `algorithm` 1 (enum, `AESCTR = 1`, `:879`), `key_id` 2 (repeated bytes),
`provider` 3 (string), `content_id` 4 (bytes), `policy` 6 (string); others unused (`track_type_deprecated` 5,
`crypto_period_index` 7, `grouped_license` 8, `protection_scheme` 9, `crypto_period_seconds` 10).

`SignedLicenseRequest` (`:2739-2749`): `Type` 1 (enum `LICENSE_REQUEST = 1`, `:934`), `Msg` 2 (`LicenseRequest`),
`Signature` 3 (bytes), `SessionKey` 4, `RemoteAttestation` 5 (both unused).

`LicenseRequest` (`:1813-1825`): `ClientId` 1 (`ClientIdentification`), `ContentId` 2
(`LicenseRequest.ContentIdentification`), `Type` 3 (enum `NEW = 1`, `:633`), `RequestTime` 4 (uint32),
`KeyControlNonceDeprecated` 5 (unused), `ProtocolVersion` 6 (enum, `CURRENT = 21`, `:90`),
`KeyControlNonce` 7 (uint32), `EncryptedClientId` 8 (unused).

`LicenseRequest.ContentIdentification` (`:3740-3747`): `CencId` 1 (used); `WebmId` 2, `License` 3 unused.
`...ContentIdentification.CENC` (`:3803-3811`): `Pssh` 1 (`WidevineCencHeader`), `LicenseType` 2
(enum `DEFAULT = 1`, `:30`), `RequestId` 3 (bytes).

`ClientIdentification` (`:1192-1204`): `Type` 1 (required enum, `DEVICE_CERTIFICATE = 1`, `:144`), `Token` 2
(`SignedDeviceCertificate`), `ClientInfo` 3 (repeated `NameValue`), `ProviderClientToken` 4, `LicenseCounter` 5,
`ClientCapabilities` 6, `FileHashes` 7. (Only handled opaquely on the request path; fully built only in the
unused generator.) `NameValue`: `Name` 1 (required string), `Value` 2 (required string) (`:3116-3122`).

`SignedDeviceCertificate` (`:2420-2428`): `DeviceCertificate` 1, `Signature` 2, `Signer` 3.
`DeviceCertificate` (`:1288-1299`): `Type` 1 (required enum, `USER_DEVICE = 2`, `:269`), `SerialNumber` 2,
`CreationTimeSeconds` 3, `PublicKey` 4, `SystemId` 5, `TestDeviceDeprecated` 6, `ServiceId` 7. (Generator and
dead privacy path only.)

`EncryptedClientIdentification` (`:1502-1511`), dead path only: `ServiceId` 1 (string), `ServiceCertificateSerialNumber` 2,
`EncryptedClientId` 3, `EncryptedClientIdIv` 4, `EncryptedPrivacyKey` 5.

`SignedLicense` (`:2900-2910`): `Type` 1 (enum, `LICENSE = 2`, `:1065`), `Msg` 2 (`License`), `Signature` 3
(unused), `SessionKey` 4, `RemoteAttestation` 5.
`License` (`:1668-1681`): `Id` 1, `Policy` 2, `Key` 3 (repeated `License.KeyContainer`), `LicenseStartTime` 4,
`RemoteAttestationVerified` 5, `ProviderClientToken` 6, `ProtectionScheme` 7; only `Key` is read.
`License.KeyContainer` (`:3377-3391`): `Id` 1 (bytes), `Iv` 2 (bytes), `Key` 3 (bytes), `Type` 4 (enum:
`SIGNING = 1`, `CONTENT = 2`, `KEY_CONTROL = 3`, `:385-387`), `Level` 5 and the rest unused.

The `.proto` source is not in the repository (only `wv_proto2.pb.go`); the raw descriptor is embedded in it.
For prost, either extract the file descriptor (`protoc --decode_raw`-style tooling on the descriptor bytes,
or a throwaway Go program printing `protodesc.ToFileDescriptorProto`) or hand-write a minimal `.proto` with
only the messages above using these field numbers. prost does not enforce proto2 `required`; the Go decode
path does (`ClientIdentification`, `NameValue`), so validate the blob in Rust (5.4).

Encoding order: Go's protobuf-go emits fields in ascending field-number order; prost does too. The signed
message has no maps and no oneofs, so the encoding is canonical. Cross-verify anyway (section 13).

---

## 9. Randomness

Source in Go: `lukechampine.com/frand` (`cdm/cdm.go:18`; `go.mod`: `lukechampine.com/frand v1.5.1`), a userspace
generator seeded from the OS. Uses:

| Use | Code |
|---|---|
| 16 session-ID characters | `frand.Intn(len(c))` (`cdm.go:61`) |
| `KeyControlNonce` | `frand.Uint64n(math.MaxUint32)` (`:126`) |
| RSA-PSS salt (and blinding) | `rsa.SignPSS(frand.Reader, ...)` (`:185`) |
| RSA-OAEP decrypt blinding | `rsa.DecryptOAEP(..., frand.Reader, ...)` (`:210`) |
| privacy-mode key, IV, OAEP seed (dead) | `frand.Read`, `rsa.EncryptOAEP(..., frand.Reader, ...)` (`:141-158`) |
| generated identity: key and serial | `crypto/rand` (`identity.go:142,157,180`) |
| wall clock | `time.Now().Unix()` (`:116`) |

Rust: use the OS CSPRNG everywhere (`getrandom`, or `rand_core::OsRng` from the `getrandom` feature). Nothing
here needs a deterministic RNG except tests, which should inject one (section 13).

---

## 10. Error cases and panics

Returned errors in Go:

* `NewCDM`: `failed to decode device private key`; PKCS#1 parse error; `initData not long enough`;
  protobuf unmarshal error of the header (`cdm.go:41-56`).
* `GetLicenseRequest`: protobuf unmarshal of the client ID (including missing required fields), marshal
  errors, `rsa.SignPSS` errors (`:174-188`).
* `GetLicenseKeys`: protobuf unmarshal of the response or request; OAEP decryption error (wrong key,
  corrupted `SessionKey`); `aes.NewCipher` error for a session key not 16/24/32 bytes; `cmac.Sum` error
  (`:196-230`). `wvkey` wraps it as `parse license keys: %w` (`key.go:73-76`).
* Transport: HTTP error from resty; `ErrLicenceRefused`; JSON parse failure
  (`failed to parse response JSON: ...`); license base64 failure.

**Panics in Go** (reachable on hostile or corrupt responses; the Rust port must return errors):

* `license.Msg == nil` -> nil dereference on `license.Msg.Key` (`cdm.go:245`);
* `*key.Type` with `Type` unset (`:251`);
* `cipher.NewCBCDecrypter(block, key.Iv)` panics when `len(key.Iv) != 16` (`:246`);
* `CryptBlocks` panics when `len(key.Key)` is not a multiple of 16 (`:248`);
* `unpad` slices `b[0:len(b)-count]` without a bound check, so a last byte larger than the length panics
  and a last byte of 0 returns the data unchanged (`:232-244`).
Rust: validate these (IV exactly 16, ciphertext a non-empty multiple of 16, pad byte in `1..=16` and
`<= len`) and return `Err`. Decide explicitly whether pad byte 0 stays accepted as "no padding" (Go's
behaviour); real licenses never hit it. Do not add PKCS#7 strictness without a decision, since Apple could in
principle send other paddings (no evidence in the code).

---

## 11. Mapping to Rust crates

| Operation | Go | Rust crate and call |
|---|---|---|
| PEM key parse (PKCS#1, PKCS#8) | `encoding/pem`, `x509.ParsePKCS1PrivateKey` | `rsa` with features `pem`, using `pkcs1`/`pkcs8` (`RsaPrivateKey::from_pkcs1_pem`, `from_pkcs8_pem`); or `pem-rfc7468` + `pkcs1`/`pkcs8` directly |
| SHA-1 | `crypto/sha1` | `sha1` (RustCrypto) |
| RSA-OAEP-SHA1 decrypt, empty label | `rsa.DecryptOAEP(sha1.New(), rng, key, ct, nil)` | `rsa::Oaep::new::<Sha1>()` (MGF1 also SHA-1; label empty); `key.decrypt_blinded(&mut rng, padding, ct)` where available, else `decrypt`; see section 12 for a libcrypto alternative |
| RSA-PSS-SHA1 sign, salt = 20 | `rsa.SignPSS(rng, key, SHA1, sha1(msg), {SaltLength: Equals})` | `rsa::pss::SigningKey::<Sha1>::new_with_salt_len(key, 20)` with `RandomizedSigner::sign_with_rng(&mut OsRng, msgBytes)` (the signer hashes the message itself; pass the message, not the digest) |
| AES-128-CMAC | `github.com/aead/cmac` `cmac.Sum(msg, block, 16)` | `cmac::Cmac<aes::Aes128>` (dispatch to `Aes192`/`Aes256` by session-key length; reject others) |
| AES-128-CBC decrypt, no padding | `cipher.NewCBCDecrypter` | `cbc::Decryptor<aes::Aes128>` with `decrypt_padded_mut::<NoPadding>` or `decrypt_blocks_mut`, then manual unpad per 7.5 |
| Protobuf | `google.golang.org/protobuf` | `prost` / `prost-build` (proto2 file with the fields in section 8); raw-embed the client-ID blob |
| Randomness | `frand` | `getrandom` (`OsRng`) |
| Time | `time.Now().Unix()` | `SystemTime::now().duration_since(UNIX_EPOCH)` cast to `u32` |
| base64 (KID, `challenge`, license) | `encoding/base64` | `base64` crate (`STANDARD`, `STANDARD_NO_PAD`, `URL_SAFE`, `URL_SAFE_NO_PAD` for the KID) |
| JSON wrapper | `resty` + `encoding/json` | `serde_json` (response struct section 6) and the HTTP client chosen for the port |

Protocol constants to keep literally: KDF label bytes `01 45 4E 43 52 59 50 54 49 4F 4E 00`, trailer
`00 00 00 80`; protocol version 21; license type 1; request type 1; message type 1; PSSH prefix
`0123456789abcdef0123456789abcdef`; fixed zero IV.

---

## 12. The `rsa` crate timing advisory (RUSTSEC-2023-0071, "Marvin") and the libcrypto alternative

**The advisory** (from my own knowledge, not from the repository; check `cargo audit` and the advisory
database for the current status): RUSTSEC-2023-0071 (CVE-2023-49092, "Marvin Attack: potential key recovery
through timing sidechannels") affects the pure-Rust `rsa` crate. Its modular exponentiation and PKCS#1 v1.5
decryption are not constant-time, so an attacker who can submit many ciphertexts and measure how long
decryption takes could, in principle, recover the private key. As far as I know there was no patched
release when the advisory was published and the crate's 0.10 line (a rewrite on constant-time bignum
arithmetic) was still in pre-release; **unverified for the pinned version, check before deciding**.

**Does it apply here?** Weakly:

* The only private-key operations are the OAEP unwrap (7.3) and the PSS signature (5.6); neither is the
  PKCS#1 v1.5 decryption oracle the published attack targets, but non-constant-time exponentiation affects
  both in principle.
* The ciphertext is the license server's `SessionKey` arriving over TLS, and the decrypt result and any error
  are never returned to a remote party. A practical attack needs an attacker who can feed chosen ciphertexts
  to this process and time it precisely: a local attacker. A local attacker with the same user ID can already
  read `device_private_key` (mode 0600, same user).
* The key is a Widevine L3 software device key, not a user credential.

So the exposure is low, but a dependency audit gate (`cargo audit`/`cargo deny`) will fail on the crate
unless the advisory is explicitly ignored.

**Alternative: bind the system libcrypto** (OpenSSL 3 API through the `openssl` crate, or direct FFI),
whose RSA code uses blinding and constant-time arithmetic. State of the platforms in this repository:

* Linux: already linked. `adamplay_backend.go:7` has `-lcrypto -lssl`, and `libdrm_client.so` links `-lcrypto
  -lssl -lcurl` (`drm/Makefile:15`).
* Windows: **the DRM DLL does not link libcrypto** per the Makefile (`WINDOWS_LIBS ?= -lws2_32 -lwinpthread`,
  `drm/Makefile:72`), contrary to the CLAUDE.md summary ("`drm_linux.c` + libcrypto only"). Using libcrypto on
  Windows means shipping `libcrypto-3-x64.dll` or linking it statically (`openssl` crate `vendored` feature;
  needs Perl and a C toolchain at build time). The alternative on Windows is CNG (`BCryptDecrypt` with
  `BCRYPT_OAEP_PADDING_INFO` SHA-1, `BCryptSignHash` with `BCRYPT_PSS_PADDING_INFO` SHA-1 and salt 20, key
  imported as a `BCRYPT_RSAFULLPRIVATE_BLOB`), at the cost of a second code path.
* `ring` has neither RSA-OAEP decryption nor SHA-1 PSS signing; `aws-lc-rs` has OAEP, but I believe not
  SHA-1 PSS signing (**unverified**, check before relying on it).

**Recommendation.**

1. Put the two RSA private-key operations behind a one-method-each trait (`unwrap_oaep_sha1`,
   `sign_pss_sha1_salt20`), and keep every other step (SHA-1, CMAC, CBC, protobuf, JSON) in pure RustCrypto.
2. Default implementation: the `openssl` crate with the `vendored` feature (static libcrypto), so Linux
   and Windows behave identically, no runtime DLL question arises, and the audit is clean without an
   ignore entry. If the packaging cost of vendored OpenSSL on the Windows runner is unacceptable, use the
   system libcrypto on Linux and CNG or the `rsa` crate on Windows.
3. Second implementation: the `rsa` crate behind a cargo feature, compiled in **tests only** (cross-check
   that both backends produce the same unwrap result and mutually verifiable signatures). In
   `deny.toml`, ignore RUSTSEC-2023-0071 only for that dev-dependency, with the exposure analysis above as
   the justification. If the project would rather not take any C dependency in this crate, shipping the `rsa`
   implementation as the default with the same ignore entry is defensible given the low exposure, but
   record the decision.

---

## 13. Test fixtures, known-answer vectors, randomised steps

### 13.1 Existing Go tests that are usable

* `cdm/identity_test.go`: identity directory behaviour (preference order, persistence, atomic write,
  legacy migration, corrupt files, concurrency); `validKey` cases; key/blob generation shape. These use
  keys generated at run time (`testKeyPEM`, `identity_test.go:251-261`); **there is no fixed key or vector**.
  Portable as behaviour tests for the identity loader (`TestValidKey`, `:291-300`;
  `TestCorruptIdentityFallsThroughToTheNextSource`, `:263-289`; `TestWriteFileAtomic`, `:175-197`).
* `aacstream_test.go:16-59`: `getPSSH` with padded/unpadded KIDs and the bad-length case. Deterministic: port
  as known-answer tests for section 3 (expected bytes `<32-byte prefix> 08 01 12 10 <kid> 1A 00 22 00 32 00`).
* `ckc_test.go:13-50` and `license_request_test.go:14-34` (`BeforeRequest` body fields, `AfterRequest`
  error mapping): portable known-answer tests for section 6.
* No test covers `NewCDM`, `GetLicenseRequest` or `GetLicenseKeys`.

### 13.2 What is deterministic

* `GetLicenseKeys` is fully deterministic for a given (private key, request bytes, license bytes): OAEP
  decryption, CMAC and CBC have no randomness (blinding does not change the result). This is the right place
  for known-answer vectors, which must be **generated once by a Go test helper** (nothing exists) with a
  throw-away key kept in the test fixtures (never the device identity): generate an RSA-2048 key; build a
  request with fixed `msgBytes`; play the server: pick a session key, OAEP-encrypt it to the public key
  (store the resulting ciphertext), derive `enc_key` per 7.4, CBC-encrypt a padded 16-byte content key with a
  fixed IV, serialise a `SignedLicense`; expected output = the content key. Rust must reproduce the key from
  the stored bytes.
* Primitive vectors: AES-CMAC (RFC 4493 examples, e.g. empty message under key
  `2b7e151628aed2a6abf7158809cf4f3c` gives `bb1d6929e95937287fa37d129b756746`), AES-CBC (NIST SP 800-38A),
  RSA-OAEP-SHA1 decryption and RSA-PSS-SHA1 verification (Project Wycheproof 2048-bit SHA-1/MGF1 files;
  names from memory, verify). The Rust crates ship these; use them to guard the crate selection and the
  SHA-1/salt-20 parameters.
* PSSH, JSON challenge body and response parsing are deterministic.

### 13.3 What is randomised and how to test it

Randomised: the 16 random characters of the request ID, the key-control nonce, the request time, the RSA-PSS
salt (so the signature), and OAEP blinding (no visible effect). Cross-verify instead of comparing bytes:

1. **Go -> Rust.** A Go helper writes a generated request. A Rust test decodes it, checks every field of
   section 5.3 (`Type`, `LicenseType`, `RequestId` is 32 bytes matching `[A-F0-9]{16}01` followed by 14
   `'0'`, protocol version 21, PSSH round trip, `ClientId` bytes equal to the blob), and **verifies the PSS
   signature** (SHA-1, MGF1-SHA1, salt 20) with the public key against the exact `msgBytes`.
2. **Rust -> Go.** A Rust helper writes a request; a Go test (`proto.Unmarshal` into `SignedLicenseRequest`,
   re-marshal `Msg`, and `rsa.VerifyPSS` with `SaltLength: PSSSaltLengthEqualsHash`) checks the same.
3. **End to end** with a simulated server written in Go: the Rust request is accepted, a license is built
   against *that* request (`msgBytes` from the Rust output), and Rust must recover the planted content key;
   repeat the other way round with a Go request and a Rust-built license.
4. **Injected RNG** for deterministic snapshot tests of everything else: make the Rust request builder take a
   `&mut impl RngCore` plus a clock closure, so a fixed seed fixes the ID, nonce, salt and time; the
   unwrapped-key path needs no RNG.
5. Re-marshal stability: assert that decoding the Go request and re-encoding it in prost yields the same
   bytes for `msgBytes` (guards the unknown-field and field-order concerns), and that embedding the raw
   client-ID bytes (5.4) is byte-identical to Go's output for a canonical blob.

### 13.4 Behavioural tests to port

Identity selection order (4.2); PKCS#8 identity accepted by the Rust CDM (a deliberate divergence from Go;
document it in the test); malformed-response cases from section 10 each return an `Err` (no panics);
`ErrLicenceRefused` for `errorCode != 0` or `status != 0`; the zero IV; last-content-key-wins selection.
