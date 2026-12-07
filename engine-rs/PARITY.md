# Go to Rust test parity

One row per Go test, fuzz target, benchmark and example in the `engine` module
(default build plus `-tags adamplay_backend`). The `package`, `test`, `kind` and
`file` columns are generated; `behaviour`, `status`, `rust_tests` and `reason`
are edited by hand and survive `sync`.

- Inventory: `scripts/go-test-inventory.sh` writes `engine-rs/parity/go-tests.tsv`.
- Update: `python3 -I scripts/parity.py sync`.
- Validate: `python3 -I scripts/parity.py check` (`--no-cargo` skips the Rust test lookup).

Statuses:

- `open`: not yet looked at or not yet ported. A `hint:` in `reason` notes a build constraint or a tag-only test.
- `ported`: has a Rust counterpart; list its id(s) in `rust_tests` (comma separated, as printed by `cargo test --workspace -- --list`).
- `covered-by-another-test`: the behaviour is asserted by other Rust test(s); list them in `rust_tests` and state the behaviour in `behaviour`.
- `inapplicable`: needs no Rust test; `reason` is one of `go-runtime`, `race-or-pprof`, `build-tag-variant`, `other-os-stub`, `go-library-test`, `benchmark`; `rust_tests` stays empty.

A file cell of `(removed from Go)` means the Go test no longer exists; delete the row once its Rust test is dealt with.

## Summary

| package | total | open | ported | covered | inapplicable |
|---|---|---|---|---|---|
| engine/cmd | 215 | 214 | 0 | 1 | 0 |
| engine/core/apple | 38 | 0 | 30 | 8 | 0 |
| engine/core/archtest | 13 | 13 | 0 | 0 | 0 |
| engine/core/autoeq | 17 | 17 | 0 | 0 | 0 |
| engine/core/cavern | 11 | 11 | 0 | 0 | 0 |
| engine/core/diskcache | 39 | 0 | 37 | 2 | 0 |
| engine/core/drm | 139 | 0 | 32 | 107 | 0 |
| engine/core/e2e | 10 | 10 | 0 | 0 | 0 |
| engine/core/export | 135 | 135 | 0 | 0 | 0 |
| engine/core/fairplay | 43 | 0 | 34 | 9 | 0 |
| engine/core/ffmpeg | 14 | 14 | 0 | 0 | 0 |
| engine/core/hls | 39 | 0 | 34 | 3 | 2 |
| engine/core/library | 28 | 28 | 0 | 0 | 0 |
| engine/core/media | 1 | 0 | 1 | 0 | 0 |
| engine/core/pipeline | 14 | 0 | 10 | 0 | 4 |
| engine/core/playback | 56 | 0 | 54 | 0 | 2 |
| engine/core/prefetch | 32 | 0 | 32 | 0 | 0 |
| engine/core/tracer | 1 | 1 | 0 | 0 | 0 |
| engine/core/vlc | 10 | 10 | 0 | 0 | 0 |
| engine/internal/appdir | 8 | 0 | 8 | 0 | 0 |
| engine/internal/m3u8safe | 3 | 0 | 2 | 1 | 0 |
| engine/internal/pq | 10 | 0 | 10 | 0 | 0 |
| engine/internal/ring | 6 | 0 | 6 | 0 | 0 |
| engine/internal/safehttp | 5 | 0 | 4 | 1 | 0 |
| engine/internal/vlog | 2 | 2 | 0 | 0 | 0 |
| engine/utils/aacstream | 87 | 0 | 47 | 39 | 1 |
| engine/utils/aacstream/cdm | 24 | 0 | 20 | 4 | 0 |
| engine/utils/aacstream/wvkey | 4 | 0 | 4 | 0 | 0 |
| engine/utils/alacstream | 28 | 0 | 27 | 1 | 0 |
| engine/utils/ampapi | 12 | 0 | 5 | 7 | 0 |
| engine/utils/lyrics | 22 | 0 | 8 | 14 | 0 |
| engine/utils/mvlabel | 1 | 0 | 1 | 0 | 0 |
| **all** | 1067 | 455 | 406 | 197 | 9 |

## Ledger

| package | test | kind | file | behaviour | status | rust_tests | reason |
|---|---|---|---|---|---|---|---|
| engine/cmd | TestALACGate_BackgroundParksUntilForegroundHasStartBytes | Test | engine/cmd/alacgate_test.go:37 |  | open |  |  |
| engine/cmd | TestALACGate_ContextCancelUnparks | Test | engine/cmd/alacgate_test.go:87 |  | open |  |  |
| engine/cmd | TestALACGate_DoneReleases | Test | engine/cmd/alacgate_test.go:58 |  | open |  |  |
| engine/cmd | TestALACGate_NewForegroundSupersedes | Test | engine/cmd/alacgate_test.go:79 |  | open |  |  |
| engine/cmd | TestALACGate_NilIsTransparent | Test | engine/cmd/alacgate_test.go:105 |  | open |  |  |
| engine/cmd | TestALACGate_NoHoldNeverParks | Test | engine/cmd/alacgate_test.go:72 |  | open |  |  |
| engine/cmd | TestALACRangeRequestsDuringADownloadInProgress | Test | engine/cmd/handlers_session_test.go:387 |  | open |  |  |
| engine/cmd | TestAcceptLanguageIsReducedToTheFirstTag | Test | engine/cmd/handlers_misc_test.go:237 |  | open |  |  |
| engine/cmd | TestAllowLocalOriginsOptIn | Test | engine/cmd/cors_guard_test.go:138 |  | open |  |  |
| engine/cmd | TestArtworkSizeClamp_AboveMax | Test | engine/cmd/http_middleware_test.go:105 |  | open |  |  |
| engine/cmd | TestArtworkSizeClamp_BelowMin | Test | engine/cmd/http_middleware_test.go:93 |  | open |  |  |
| engine/cmd | TestArtworkSizeClamp_InRange | Test | engine/cmd/http_middleware_test.go:114 |  | open |  |  |
| engine/cmd | TestAudioCacheMissFailureBeforeAnyByteIsABadGatewayAndCachesNothing | Test | engine/cmd/handlers_session_test.go:346 |  | open |  |  |
| engine/cmd | TestAudioCacheMissStreamsWhileCachingThenReplaysFromCache | Test | engine/cmd/handlers_session_test.go:321 |  | open |  |  |
| engine/cmd | TestAudioForUnknownAndVideoOnlySessions | Test | engine/cmd/handlers_session_test.go:282 |  | open |  |  |
| engine/cmd | TestAudioServesACommittedCacheFileWithRanges | Test | engine/cmd/handlers_session_test.go:293 |  | open |  |  |
| engine/cmd | TestAudioWhileAnotherSessionIsCachingTheSameTrackStreamsUncached | Test | engine/cmd/handlers_session_test.go:359 |  | open |  |  |
| engine/cmd | TestCORSGuard | Test | engine/cmd/cors_guard_test.go:11 |  | open |  |  |
| engine/cmd | TestCORSHeadersForPrivateNetworkPreflight | Test | engine/cmd/handlers_misc_test.go:354 |  | open |  |  |
| engine/cmd | TestCacheConfigAppliesToSchedulerAndDiskCache | Test | engine/cmd/handlers_data_test.go:65 |  | open |  |  |
| engine/cmd | TestCacheConfigValidation | Test | engine/cmd/handlers_data_test.go:46 |  | open |  |  |
| engine/cmd | TestCachePlaybackDeleteClearsOnlyWhatWasAsked | Test | engine/cmd/handlers_data_test.go:124 |  | open |  |  |
| engine/cmd | TestCachePlaybackDeleteWithoutDiskCache | Test | engine/cmd/handlers_data_test.go:155 |  | open |  |  |
| engine/cmd | TestCacheStatsWithoutAndWithDiskCache | Test | engine/cmd/handlers_data_test.go:87 |  | open |  |  |
| engine/cmd | TestCatalogIDRe | Test | engine/cmd/vlcgate_test.go:49 |  | open |  |  |
| engine/cmd | TestCatalogParamsValidation | Test | engine/cmd/cors_guard_test.go:54 |  | open |  |  |
| engine/cmd | TestCatalogRoutesRejectMalformedIDsAndStorefronts | Test | engine/cmd/handlers_data_test.go:460 |  | open |  |  |
| engine/cmd | TestCircuitBreakerStates | Test | engine/cmd/cors_guard_test.go:113 |  | open |  |  |
| engine/cmd | TestCircuitBreaker_ConcurrentSafe | Test | engine/cmd/circuitbreaker_test.go:64 |  | open |  |  |
| engine/cmd | TestCircuitBreaker_RecordSuccessClearsFailures | Test | engine/cmd/circuitbreaker_test.go:51 |  | open |  |  |
| engine/cmd | TestCircuitBreaker_ResetsAfterTimeout | Test | engine/cmd/circuitbreaker_test.go:34 |  | open |  |  |
| engine/cmd | TestCircuitBreaker_StartsClose | Test | engine/cmd/circuitbreaker_test.go:8 |  | open |  |  |
| engine/cmd | TestCircuitBreaker_TripsAtThreshold | Test | engine/cmd/circuitbreaker_test.go:18 |  | open |  |  |
| engine/cmd | TestClampQuality | Test | engine/cmd/quality_clamp_test.go:11 |  | open |  |  |
| engine/cmd | TestConfigCompatWrite | Test | engine/cmd/config_compat_test.go:73 | Go records what yaml.v2 makes of 28 config.yaml inputs; the Rust test asserts the same outcome for each | covered-by-another-test | config::tests::matches_yaml_v2_on_every_go_fixture_case |  |
| engine/cmd | TestContentFailuresDoNotAccumulate | Test | engine/cmd/handlers_playback_test.go:133 | A content failure must actively RESET the breaker, since it proves the | open |  |  |
| engine/cmd | TestCountingWriterCountsBytesActuallyWritten | Test | engine/cmd/handlers_playback_test.go:213 |  | open |  |  |
| engine/cmd | TestCreatePlaybackFailureStatusesAndCircuitBreaker | Test | engine/cmd/handlers_session_test.go:174 |  | open |  |  |
| engine/cmd | TestCreatePlaybackOpensASessionAndAnnouncesIt | Test | engine/cmd/handlers_session_test.go:138 |  | open |  |  |
| engine/cmd | TestCreatePlaybackValidation | Test | engine/cmd/handlers_session_test.go:118 |  | open |  |  |
| engine/cmd | TestDRMAvailabilityIsReportedForABuildWithoutDRM | Test | engine/cmd/handlers_status_flags_test.go:12 | Without a DRM manager (a build without adamplay_backend) the session can never become ready, which the rest | open |  |  |
| engine/cmd | TestDRMCapabilitiesAreNoneWithoutALayer | Test | engine/cmd/quality_clamp_test.go:39 |  | open |  |  |
| engine/cmd | TestDRMEndpointsWithoutABackend | Test | engine/cmd/handlers_data_test.go:398 |  | open |  |  |
| engine/cmd | TestDRMRequestValidation | Test | engine/cmd/handlers_data_test.go:417 |  | open |  |  |
| engine/cmd | TestDRMStatusReportsSessionAgeOnceFairPlayWasReady | Test | engine/cmd/handlers_data_test.go:435 |  | open |  |  |
| engine/cmd | TestDeletePlaybackReleasesAndAnnounces | Test | engine/cmd/handlers_session_test.go:207 |  | open |  |  |
| engine/cmd | TestDeletePlaybackRemovesAnEphemeralMVFile | Test | engine/cmd/handlers_session_test.go:233 |  | open |  |  |
| engine/cmd | TestDiagnosticsHandlerIsAJSONGet | Test | engine/cmd/diagnostics_test.go:72 |  | open |  |  |
| engine/cmd | TestDiagnosticsLeaksNoPathsOrProbeErrors | Test | engine/cmd/diagnostics_test.go:45 | Nothing from the probe except the version and encoder booleans may reach the body, and no path-shaped value. | open |  |  |
| engine/cmd | TestDiagnosticsWithMissingRuntimeInfo | Test | engine/cmd/diagnostics_test.go:28 | A bare server (no DRM, cache, VLC) must still answer, with the optional sections omitted. | open |  |  |
| engine/cmd | TestDirectSeekDisabledByRequestOrEnv | Test | engine/cmd/vseg_direct_test.go:207 |  | open |  |  |
| engine/cmd | TestDirectSeekServesFragmentsWithoutFFmpeg | Test | engine/cmd/vseg_direct_test.go:142 |  | open |  |  |
| engine/cmd | TestDiskAudioCache_TailErrorsOnDiscard | Test | engine/cmd/export_cache_test.go:59 |  | open |  |  |
| engine/cmd | TestDiskAudioCache_TailOnlyWhileStreaming | Test | engine/cmd/export_cache_test.go:11 |  | open |  |  |
| engine/cmd | TestDowngradeExportCapabilities | Test | engine/cmd/handlers_export_test.go:37 |  | open |  |  |
| engine/cmd | TestEpoch_AdvanceIncrementsGeneration | Test | engine/cmd/lifecycle_test.go:20 |  | open |  |  |
| engine/cmd | TestEpoch_CurrentReturnsLatest | Test | engine/cmd/lifecycle_test.go:35 |  | open |  |  |
| engine/cmd | TestEpoch_SinceIsRecentTimestamp | Test | engine/cmd/lifecycle_test.go:44 |  | open |  |  |
| engine/cmd | TestEpoch_StartsAtGenerationOne | Test | engine/cmd/lifecycle_test.go:10 |  | open |  |  |
| engine/cmd | TestEventBusIDsAreStrictlyOrdered | Test | engine/cmd/handlers_misc_test.go:340 |  | open |  |  |
| engine/cmd | TestEventBus_ConcurrentEmitAndSubscribe | Test | engine/cmd/eventbus_test.go:153 |  | open |  |  |
| engine/cmd | TestEventBus_EmitDeliveredToSubscriber | Test | engine/cmd/eventbus_test.go:15 |  | open |  |  |
| engine/cmd | TestEventBus_IDsMonotonicallyIncreasing | Test | engine/cmd/eventbus_test.go:31 |  | open |  |  |
| engine/cmd | TestEventBus_LastEventIDFromBeforeARestartIsTruncated | Test | engine/cmd/eventbus_test.go:218 | After an engine restart event IDs start over, so a client's Last-Event-ID can be | open |  |  |
| engine/cmd | TestEventBus_NoReplayOnFirstConnect | Test | engine/cmd/eventbus_test.go:85 |  | open |  |  |
| engine/cmd | TestEventBus_ReplayAfterReconnect | Test | engine/cmd/eventbus_test.go:55 |  | open |  |  |
| engine/cmd | TestEventBus_RingBoundsEmptyBus | Test | engine/cmd/eventbus_test.go:113 |  | open |  |  |
| engine/cmd | TestEventBus_RingBoundsNonEmpty | Test | engine/cmd/eventbus_test.go:121 |  | open |  |  |
| engine/cmd | TestEventBus_SlowConsumerIsDisconnected | Test | engine/cmd/eventbus_test.go:180 | A consumer that stops reading must be disconnected, not silently dropped from: it | open |  |  |
| engine/cmd | TestEventBus_TruncatedWhenRingEvicted | Test | engine/cmd/eventbus_test.go:98 |  | open |  |  |
| engine/cmd | TestEventBus_UnsubscribeClosesChan | Test | engine/cmd/eventbus_test.go:136 |  | open |  |  |
| engine/cmd | TestEventsAskTheClientToResyncWhenItsHistoryIsUnknown | Test | engine/cmd/handlers_stream_test.go:176 |  | open |  |  |
| engine/cmd | TestEventsEndWhenTheServerShutsDown | Test | engine/cmd/handlers_stream_test.go:219 |  | open |  |  |
| engine/cmd | TestEventsIgnoreAMalformedLastEventID | Test | engine/cmd/handlers_stream_test.go:196 |  | open |  |  |
| engine/cmd | TestEventsReplayWhatTheClientMissed | Test | engine/cmd/handlers_stream_test.go:152 |  | open |  |  |
| engine/cmd | TestEventsStartWithASnapshotThenDeliverLiveEvents | Test | engine/cmd/handlers_stream_test.go:111 |  | open |  |  |
| engine/cmd | TestEventsTellASlowClientToReconnect | Test | engine/cmd/handlers_stream_test.go:235 |  | open |  |  |
| engine/cmd | TestEventsUnsubscribeWhenTheClientLeaves | Test | engine/cmd/handlers_stream_test.go:210 |  | open |  |  |
| engine/cmd | TestEveryDocumentedRouteIsRegisteredWithItsMethod | Test | engine/cmd/route_wiring_test.go:93 |  | open |  |  |
| engine/cmd | TestEveryVLCEndpointAnswers503WithoutAPlayer | Test | engine/cmd/handlers_misc_test.go:24 |  | open |  |  |
| engine/cmd | TestExportCreateAfterTheQueueClosedIsRejectedAndDowngradesUndecryptableQuality | Test | engine/cmd/handlers_misc_test.go:183 |  | open |  |  |
| engine/cmd | TestExportCreateNeedsCredentials | Test | engine/cmd/handlers_misc_test.go:153 |  | open |  |  |
| engine/cmd | TestExportCreateRejectsBadRequests | Test | engine/cmd/handlers_misc_test.go:166 |  | open |  |  |
| engine/cmd | TestExportJobLookupsForUnknownIDs | Test | engine/cmd/handlers_misc_test.go:195 |  | open |  |  |
| engine/cmd | TestExportRetryNeedsCredentialsThenReportsUnknownJobs | Test | engine/cmd/handlers_misc_test.go:216 |  | open |  |  |
| engine/cmd | TestExportRootsDefaultToHomeAndHonourTheEnvironment | Test | engine/cmd/handlers_misc_test.go:314 |  | open |  |  |
| engine/cmd | TestFirstByteWriterSetHeaderOnlyBeforeTheFirstByte | Test | engine/cmd/handlers_session_test.go:97 |  | open |  |  |
| engine/cmd | TestFmtArtworkURL_SubstitutesSize | Test | engine/cmd/http_middleware_test.go:66 |  | open |  |  |
| engine/cmd | TestFmtArtworkURL_ZeroWidth | Test | engine/cmd/http_middleware_test.go:75 |  | open |  |  |
| engine/cmd | TestGuardWrapsEveryRoute | Test | engine/cmd/route_wiring_test.go:144 |  | open |  |  |
| engine/cmd | TestHandleExportPriority_BadRequestAndNotFound | Test | engine/cmd/handlers_export_test.go:15 | Queue semantics (200/409 paths) are covered in core/export; this pins the | open |  |  |
| engine/cmd | TestHandleMetrics_ResponseShape | Test | engine/cmd/http_middleware_test.go:177 |  | open |  |  |
| engine/cmd | TestHandshakeNoiseFilterDropsOnlyEOFHandshakes | Test | engine/cmd/handlers_vlc_test.go:72 |  | open |  |  |
| engine/cmd | TestIdentityApplyIsRefusedWhileSignedIn | Test | engine/cmd/handlers_identity_test.go:166 |  | open |  |  |
| engine/cmd | TestIdentityApplyPresetWipesTheOldIdentity | Test | engine/cmd/handlers_identity_test.go:144 |  | open |  |  |
| engine/cmd | TestIdentityApplyValidatesTheTarget | Test | engine/cmd/handlers_identity_test.go:192 |  | open |  |  |
| engine/cmd | TestIdentityChangesNeedTheToken | Test | engine/cmd/handlers_identity_test.go:128 |  | open |  |  |
| engine/cmd | TestIdentityExportImportOverHTTP | Test | engine/cmd/handlers_identity_test.go:271 |  | open |  |  |
| engine/cmd | TestIdentityFailuresNeverEchoInternalDetail | Test | engine/cmd/handlers_identity_test.go:358 |  | open |  |  |
| engine/cmd | TestIdentityRoutesAnswer503WithoutDRM | Test | engine/cmd/handlers_identity_test.go:323 |  | open |  |  |
| engine/cmd | TestIdentitySaveApplyAndRestoreFlow | Test | engine/cmd/handlers_identity_test.go:217 |  | open |  |  |
| engine/cmd | TestIdentitySaveRejectsBadLabels | Test | engine/cmd/handlers_identity_test.go:260 |  | open |  |  |
| engine/cmd | TestIdentityStateRouteHidesSecretsAndIssuesAToken | Test | engine/cmd/handlers_identity_test.go:106 |  | open |  |  |
| engine/cmd | TestIdentityTokenRotatesButTheLastOneStillWorks | Test | engine/cmd/handlers_identity_test.go:336 |  | open |  |  |
| engine/cmd | TestImprovement02_TranscodePathAdvertisesNoRanges | Test | engine/cmd/improvements_decision_test.go:31 | ── #2 The live video/transcode path advertises no byte ranges ── | open |  |  |
| engine/cmd | TestImprovement04_CoalescingIsSafeAtFragmentBoundaries | Test | engine/cmd/flush_coalescing_decision_test.go:66 |  | open |  |  |
| engine/cmd | TestImprovement04_FlushesOnEveryWrite | Test | engine/cmd/improvements_decision_test.go:51 | ── #4 firstByteWriter flushes on every write ── | open |  |  |
| engine/cmd | TestInvalidateALACCacheRemovesBothTiersOnce | Test | engine/cmd/quality_clamp_test.go:70 | Files cached before the tiers were told apart do not say which tier they hold, so the version bump must | open |  |  |
| engine/cmd | TestInvalidateALACCacheRemovesOnlyALACFilesOnce | Test | engine/cmd/handlers_vlc_test.go:13 |  | open |  |  |
| engine/cmd | TestInvalidateALACCacheToleratesMissingDir | Test | engine/cmd/handlers_vlc_test.go:48 |  | open |  |  |
| engine/cmd | TestItunLive | Test | engine/cmd/itun_live_test.go:22 | Live check of the itun progressive-MV path against Apple, with the DRM session on disk. | open |  | hint: tag-only; build: adamplay_backend && itunlive |
| engine/cmd | TestLibraryEndpointsWithoutAStore | Test | engine/cmd/handlers_data_test.go:251 |  | open |  |  |
| engine/cmd | TestLibraryIngestRejectsBadBody | Test | engine/cmd/handlers_data_test.go:360 |  | open |  |  |
| engine/cmd | TestLibraryIngestThenQuery | Test | engine/cmd/handlers_data_test.go:294 |  | open |  |  |
| engine/cmd | TestLibraryPlaylistTracksInvalidAndUncachedIDs | Test | engine/cmd/handlers_data_test.go:369 |  | open |  |  |
| engine/cmd | TestLibrarySyncIsGone | Test | engine/cmd/handlers_data_test.go:266 |  | open |  |  |
| engine/cmd | TestLibraryTokenStoresBothTokens | Test | engine/cmd/handlers_data_test.go:272 |  | open |  |  |
| engine/cmd | TestLifecycle_DRMReadySinceZeroBeforeReady | Test | engine/cmd/lifecycle_test.go:56 |  | open |  |  |
| engine/cmd | TestLifecycle_OnDRMStateChangedIdempotent | Test | engine/cmd/lifecycle_test.go:124 |  | open |  |  |
| engine/cmd | TestLifecycle_OnFairPlayReadyCancelsOldTimer | Test | engine/cmd/lifecycle_test.go:104 |  | open |  |  |
| engine/cmd | TestLifecycle_OnFairPlayReadySchedulesCallback | Test | engine/cmd/lifecycle_test.go:81 |  | open |  |  |
| engine/cmd | TestLifecycle_OnFairPlayReadySetsTimestamp | Test | engine/cmd/lifecycle_test.go:64 |  | open |  |  |
| engine/cmd | TestListenerAdmitsOwnUserAndDropsOthers | Test | engine/cmd/peercred_test.go:48 |  | open |  |  |
| engine/cmd | TestListenerClosesRefusedConnections | Test | engine/cmd/peercred_test.go:88 |  | open |  |  |
| engine/cmd | TestLoadCachedSeekOfAMissingEntryFails | Test | engine/cmd/handlers_vseg_state_test.go:318 |  | open |  |  |
| engine/cmd | TestLoadConfig | Test | engine/cmd/handlers_misc_test.go:396 |  | open |  |  |
| engine/cmd | TestLoadOrderNewestLoadsLast | Test | engine/cmd/vlc_load_order_test.go:33 | Loads that finish out of order must still leave the newest one playing. | open |  |  |
| engine/cmd | TestLoadOrderSupersedesOlderRequests | Test | engine/cmd/vlc_load_order_test.go:10 |  | open |  |  |
| engine/cmd | TestLogColorTagsOnlyOnATerminal | Test | engine/cmd/handlers_misc_test.go:424 |  | open |  |  |
| engine/cmd | TestLoopbackCAOnlyVouchesForLoopbackNames | Test | engine/cmd/tlslocal_test.go:155 |  | open |  |  |
| engine/cmd | TestLoopbackCertIsASelfSignedCAWithPathLengthZero | Test | engine/cmd/tlslocal_test.go:105 | Electron's main-process TLS stack accepts a self-signed certificate as a trust anchor only when it is a CA, so | open |  |  |
| engine/cmd | TestLoopbackHostAndOriginParsing | Test | engine/cmd/handlers_misc_test.go:369 |  | open |  |  |
| engine/cmd | TestLyricsParamsValidation | Test | engine/cmd/cors_guard_test.go:89 |  | open |  |  |
| engine/cmd | TestLyricsRejectsAnythingThatCouldEscapeThePathSegment | Test | engine/cmd/handlers_data_test.go:482 |  | open |  |  |
| engine/cmd | TestMVAudioStreamDefersHeadersUntilFirstByte | Test | engine/cmd/handlers_playback_test.go:176 |  | open |  |  |
| engine/cmd | TestMVCacheEndpoints | Test | engine/cmd/handlers_data_test.go:162 |  | open |  |  |
| engine/cmd | TestMVPrefsRoundTripThroughTheirFile | Test | engine/cmd/handlers_misc_test.go:439 |  | open |  |  |
| engine/cmd | TestMaxBytesReader_ExactSizeBodyAccepted | Test | engine/cmd/http_middleware_test.go:42 |  | open |  |  |
| engine/cmd | TestMaxBytesReader_OversizedBodyRejects | Test | engine/cmd/http_middleware_test.go:31 |  | open |  |  |
| engine/cmd | TestMaxBytesReader_SmallBodyAccepted | Test | engine/cmd/http_middleware_test.go:53 |  | open |  |  |
| engine/cmd | TestMediaUserTokenAndStorefrontComeFromTheSessionFiles | Test | engine/cmd/handlers_misc_test.go:259 |  | open |  |  |
| engine/cmd | TestMetricsAveragesAndP95 | Test | engine/cmd/handlers_data_test.go:499 |  | open |  |  |
| engine/cmd | TestNoRouteRegisteredOutsideTheWrapper | Test | engine/cmd/routes_test.go:106 | TestNoRouteRegisteredOutsideTheWrapper parses every non-test source file and | open |  |  |
| engine/cmd | TestNoSecretInterpolatedIntoLogs | Test | engine/cmd/nosecretlog_test.go:99 |  | open |  |  |
| engine/cmd | TestOpenFailureClassification | Test | engine/cmd/handlers_playback_test.go:24 | The session-open circuit breaker fails EVERY subsequent open (songs included) | open |  |  |
| engine/cmd | TestOpenVLCSourceFallsBackWhenAPlainPrecacheHoldsTheKey | Test | engine/cmd/handlers_misc_test.go:129 |  | open |  |  |
| engine/cmd | TestOpenVLCSourceJoinsADownloadAlreadyInProgress | Test | engine/cmd/handlers_misc_test.go:112 |  | open |  |  |
| engine/cmd | TestOpenVLCSourceReadsACommittedFile | Test | engine/cmd/handlers_misc_test.go:66 |  | open |  |  |
| engine/cmd | TestOpenVLCSourceStartsADownloadAndStreamsItWhileItGrows | Test | engine/cmd/handlers_misc_test.go:95 |  | open |  |  |
| engine/cmd | TestOpenVLCSourceWithoutADiskCacheFallsBackToHTTP | Test | engine/cmd/handlers_misc_test.go:59 |  | open |  |  |
| engine/cmd | TestParseRangeStart | Test | engine/cmd/handlers_session_test.go:79 |  | open |  |  |
| engine/cmd | TestParseSeekSeconds | Test | engine/cmd/vlcgate_test.go:38 |  | open |  |  |
| engine/cmd | TestPeerSIDMatchAcceptsAClientRunningAsTheSameUser | Test | engine/cmd/peercred_windows_test.go:11 | A client in this very process runs as the engine's own user, so the check must accept it. | open |  | hint: tag-only; build: windows |
| engine/cmd | TestPeerUIDFindsTheClientOnALoopbackConnection | Test | engine/cmd/peercred_test.go:14 | The kernel's socket table must tell us the uid of the client on a real loopback | open |  |  |
| engine/cmd | TestPickedExportRoots | Test | engine/cmd/export_picked_test.go:9 |  | open |  |  |
| engine/cmd | TestPinnedCancelKeepsFileReadableAfterCommit | Test | engine/cmd/vseg_pin_test.go:14 | A fragment request arriving after the producer committed must still read the | open |  |  |
| engine/cmd | TestPlaybackCacheQualifierSeparatesTheALACTiers | Test | engine/cmd/quality_clamp_test.go:46 |  | open |  |  |
| engine/cmd | TestPlaybackContextRejectsBadBodies | Test | engine/cmd/handlers_data_test.go:236 |  | open |  |  |
| engine/cmd | TestPlaybackContextSubmitsAJob | Test | engine/cmd/handlers_data_test.go:223 |  | open |  |  |
| engine/cmd | TestPlaybackLive | Test | engine/cmd/playback_live_test.go:43 | Live check of the real playback pipeline against Apple: open a session, stream it through the | open |  | hint: tag-only; build: adamplay_backend && drmlive |
| engine/cmd | TestPlaybackTouchKeepsSessionAlive | Test | engine/cmd/handlers_playback_test.go:227 |  | open |  |  |
| engine/cmd | TestPprofIsRegisteredOnlyInDebugMode | Test | engine/cmd/route_wiring_test.go:117 |  | open |  |  |
| engine/cmd | TestPrecacheStartsABackgroundDownload | Test | engine/cmd/handlers_session_test.go:272 |  | open |  |  |
| engine/cmd | TestPrecacheStatuses | Test | engine/cmd/handlers_session_test.go:252 |  | open |  |  |
| engine/cmd | TestPreflightAllowsTheIdentityTokenHeader | Test | engine/cmd/handlers_identity_test.go:375 | The page calls these routes with fetch from music.apple.com, so the preflight must allow the token header or | open |  |  |
| engine/cmd | TestPrivateTempDirIsPrivate | Test | engine/cmd/handlers_misc_test.go:329 |  | open |  |  |
| engine/cmd | TestPublishLoopbackCertFailsOnAMissingDirectory | Test | engine/cmd/tlslocal_test.go:93 |  | open |  |  |
| engine/cmd | TestPublishLoopbackCertMatchesTheServedCertificate | Test | engine/cmd/tlslocal_test.go:23 |  | open |  |  |
| engine/cmd | TestPublishLoopbackCertReplacesThePreviousRunAndLeavesNoTempFiles | Test | engine/cmd/tlslocal_test.go:70 |  | open |  |  |
| engine/cmd | TestRecommendationsMapsUpstreamErrors | Test | engine/cmd/handlers_recommendations_test.go:89 |  | open |  |  |
| engine/cmd | TestRecommendationsProxiesAndSendsTokens | Test | engine/cmd/handlers_recommendations_test.go:35 |  | open |  |  |
| engine/cmd | TestRecommendationsRoutesToKindPaths | Test | engine/cmd/handlers_recommendations_test.go:55 |  | open |  |  |
| engine/cmd | TestRecommendationsValidationAndAuth | Test | engine/cmd/handlers_recommendations_test.go:71 |  | open |  |  |
| engine/cmd | TestRequireToken | Test | engine/cmd/peercred_test.go:111 |  | open |  |  |
| engine/cmd | TestResponsesAreNosniff | Test | engine/cmd/cors_guard_test.go:78 |  | open |  |  |
| engine/cmd | TestRouteInventoryIsCurrent | Test | engine/cmd/routes_test.go:170 |  | open |  |  |
| engine/cmd | TestRouteTableRecordsEveryRoute | Test | engine/cmd/routes_test.go:58 |  | open |  |  |
| engine/cmd | TestRoutesRejectTheWrongMethod | Test | engine/cmd/route_wiring_test.go:105 |  | open |  |  |
| engine/cmd | TestRuntimeStatsIncludesSchedulerOnlyWhenPresent | Test | engine/cmd/handlers_data_test.go:535 |  | open |  |  |
| engine/cmd | TestScannerFlagsSecretInterpolation | Test | engine/cmd/nosecretlog_test.go:80 |  | open |  |  |
| engine/cmd | TestSessionReleaseStopsVsegProducers | Test | engine/cmd/vseg_direct_test.go:231 | A session that goes away without a DELETE (expiry, reaper) must still stop its vseg | open |  |  |
| engine/cmd | TestSetActiveVsegSessionReplacesOnlySeekProducers | Test | engine/cmd/handlers_vseg_state_test.go:249 |  | open |  |  |
| engine/cmd | TestStartFailsCleanlyWhenThePortIsTaken | Test | engine/cmd/handlers_stream_test.go:340 |  | open |  |  |
| engine/cmd | TestStartReleasesThePortWhenThePinnedCertCannotBePublished | Test | engine/cmd/handlers_stream_test.go:353 |  | open |  |  |
| engine/cmd | TestStartServesTheAPIOverPinnedLoopbackTLSAndStopReleasesThePort | Test | engine/cmd/handlers_stream_test.go:292 |  | open |  |  |
| engine/cmd | TestStartVsegSessionDirectReportsPlanFailure | Test | engine/cmd/vseg_direct_test.go:221 |  | open |  |  |
| engine/cmd | TestStartVsegSessionFromWithoutASeekableStream | Test | engine/cmd/handlers_vseg_state_test.go:310 |  | open |  |  |
| engine/cmd | TestStatusEndpoint | Test | engine/cmd/handlers_data_test.go:551 |  | open |  |  |
| engine/cmd | TestStreamingMediaNeverHangsOnAClosedContext | Test | engine/cmd/handlers_misc_test.go:492 |  | open |  |  |
| engine/cmd | TestStreamsFromTraits_AAConlyBaseline | Test | engine/cmd/http_middleware_test.go:124 |  | open |  |  |
| engine/cmd | TestStreamsFromTraits_Atmos | Test | engine/cmd/http_middleware_test.go:148 |  | open |  |  |
| engine/cmd | TestStreamsFromTraits_HiRes | Test | engine/cmd/http_middleware_test.go:159 |  | open |  |  |
| engine/cmd | TestStreamsFromTraits_Lossless | Test | engine/cmd/http_middleware_test.go:134 |  | open |  |  |
| engine/cmd | TestTokensSurviveConcurrentUse | Test | engine/cmd/handlers_misc_test.go:292 |  | open |  |  |
| engine/cmd | TestToolsReportsFFmpegAvailabilityHonestly | Test | engine/cmd/handlers_status_flags_test.go:37 |  | open |  |  |
| engine/cmd | TestUnknownJobIsNotFoundForStatusAndCancel | Test | engine/cmd/handlers_data_test.go:214 |  | open |  |  |
| engine/cmd | TestUnknownRoutesAreNotFoundBehindTheGuard | Test | engine/cmd/route_wiring_test.go:134 |  | open |  |  |
| engine/cmd | TestVLCEndpointsWithoutLibVLC | Test | engine/cmd/handlers_vlc_test.go:53 | Without libvlc every VLC endpoint must answer 503, not panic on a nil player. | open |  |  |
| engine/cmd | TestVLCGate | Test | engine/cmd/vlcgate_test.go:8 |  | open |  |  |
| engine/cmd | TestVLCGateConcurrent | Test | engine/cmd/vlcgate_test.go:27 |  | open |  |  |
| engine/cmd | TestVLCSessionGateOwnership | Test | engine/cmd/handlers_misc_test.go:42 |  | open |  |  |
| engine/cmd | TestVsegCodecIsCopyable | Test | engine/cmd/vseg_direct_test.go:196 |  | open |  |  |
| engine/cmd | TestVsegFinishWithErrMarksTheSessionFailedAndDiscardsTheFile | Test | engine/cmd/handlers_vseg_state_test.go:275 |  | open |  |  |
| engine/cmd | TestVsegHandlersRequireAVideoSession | Test | engine/cmd/handlers_vseg_state_test.go:148 |  | open |  |  |
| engine/cmd | TestVsegInitKindFlipsOnlyWhenTheKindChanges | Test | engine/cmd/handlers_vseg_state_test.go:294 |  | open |  |  |
| engine/cmd | TestVsegInitServesTheInitSegment | Test | engine/cmd/handlers_vseg_state_test.go:49 |  | open |  |  |
| engine/cmd | TestVsegInitStopsWaitingWhenTheClientLeaves | Test | engine/cmd/handlers_vseg_state_test.go:86 |  | open |  |  |
| engine/cmd | TestVsegInitWhenTheProducerFailedOrEndedEmpty | Test | engine/cmd/handlers_vseg_state_test.go:66 |  | open |  |  |
| engine/cmd | TestVsegManifest | Test | engine/cmd/handlers_vseg_state_test.go:163 |  | open |  |  |
| engine/cmd | TestVsegSeekValidationAndInstantSeekFromBase | Test | engine/cmd/handlers_vseg_state_test.go:198 |  | open |  |  |
| engine/cmd | TestVsegSegmentOfAFailedProducerIsAnError | Test | engine/cmd/handlers_vseg_state_test.go:139 |  | open |  |  |
| engine/cmd | TestVsegSegmentsAreServedByIndexAndBoundsAreChecked | Test | engine/cmd/handlers_vseg_state_test.go:108 |  | open |  |  |
| engine/cmd | TestVsegStopCancelsProducersAndForgetsTheState | Test | engine/cmd/handlers_vseg_state_test.go:224 |  | open |  |  |
| engine/cmd | TestWaitForGrowth | Test | engine/cmd/vseg_wait_test.go:11 |  | open |  |  |
| engine/cmd | TestWiredRoutesAreTheRecordedAPIRoutes | Test | engine/cmd/routes_test.go:87 |  | open |  |  |
| engine/core/apple | TestAudioFormatFields | Test | engine/core/apple/provider_http_test.go:43 |  | ported | tests::small_helpers |  |
| engine/core/apple | TestAuthSeekableOpenerSendsTheUserTokens | Test | engine/core/apple/provider_http_test.go:222 |  | ported | tests::the_auth_opener_sends_the_user_tokens |  |
| engine/core/apple | TestCBCSOpenerBuildsALosslessStream | Test | engine/core/apple/provider_http_test.go:259 |  | ported | tests::the_cbcs_opener_builds_a_lossless_stream_with_no_stages |  |
| engine/core/apple | TestCompatWrite | Test | engine/core/apple/compat_test.go:130 | Go writes the web and fmt fixtures the two Rust tests replay | covered-by-another-test | tests::webplayback_requests_and_replies_agree_with_go;tests::log_lines_and_helpers_agree_with_go |  |
| engine/core/apple | TestDeclaredDurationMs | Test | engine/core/apple/duration_test.go:5 | the declared duration is compared with Go for random segment lists, including zero and negative ones | covered-by-another-test | tests::small_helpers;tests::log_lines_and_helpers_agree_with_go |  |
| engine/core/apple | TestDescribeVariantsListsEachTierWithItsProtection | Test | engine/core/apple/videofallback_test.go:151 |  | ported | tests::the_quality_line_and_the_variant_list_read_as_expected;tests::log_lines_and_helpers_agree_with_go |  |
| engine/core/apple | TestFirstVideoVariantPrefersTheMastersEntry | Test | engine/core/apple/provider_http_test.go:62 |  | ported | tests::small_helpers |  |
| engine/core/apple | TestFixtureWebplaybackResponseParses | Test | engine/core/apple/provider_http_test.go:276 |  | ported | tests::the_recorded_webplayback_response_parses |  |
| engine/core/apple | TestFmtArtwork | Test | engine/core/apple/apple_test.go:42 |  | ported | tests::small_helpers;tests::log_lines_and_helpers_agree_with_go |  |
| engine/core/apple | TestFmtArtwork_NoPlaceholders | Test | engine/core/apple/apple_test.go:51 |  | ported | tests::small_helpers;tests::log_lines_and_helpers_agree_with_go |  |
| engine/core/apple | TestNewProviderWithCBCS | Test | engine/core/apple/provider_http_test.go:72 | the constructor returns a working provider; the Go test inspected unexported fields, which Rust holds privately | covered-by-another-test | tests::a_provider_built_by_the_public_constructor_opens_songs |  |
| engine/core/apple | TestOpenMVBuildsAVideoAndAudioSession | Test | engine/core/apple/open_test.go:331 |  | ported | tests::an_mv_session_has_a_video_and_an_audio_track |  |
| engine/core/apple | TestOpenMVHonoursACapAndARefusal | Test | engine/core/apple/open_test.go:357 |  | ported | tests::an_mv_open_honours_a_cap_and_a_remembered_refusal |  |
| engine/core/apple | TestOpenMVLookupFailures | Test | engine/core/apple/open_test.go:304 |  | ported | tests::mv_lookup_failures_are_named |  |
| engine/core/apple | TestOpenMVProgressiveURLIsOptIn | Test | engine/core/apple/open_test.go:401 |  | ported | tests::the_progressive_mv_url_is_opt_in |  |
| engine/core/apple | TestOpenRoutesVideoRequestsToTheMVPath | Test | engine/core/apple/open_test.go:142 |  | ported | tests::open_routes_video_requests_to_the_mv_path |  |
| engine/core/apple | TestOpenSongAACGoesThroughWebplayback | Test | engine/core/apple/open_test.go:195 |  | ported | tests::aac_goes_through_webplayback_even_when_lossless_is_asked_for |  |
| engine/core/apple | TestOpenSongAtmosAndFallbacks | Test | engine/core/apple/open_test.go:250 |  | ported | tests::atmos_and_its_fallbacks |  |
| engine/core/apple | TestOpenSongLosslessNeedsADialer | Test | engine/core/apple/open_test.go:272 |  | ported | tests::lossless_needs_a_dialer_and_a_playable_master |  |
| engine/core/apple | TestOpenSongLosslessSelection | Test | engine/core/apple/open_test.go:227 |  | ported | tests::lossless_reports_the_playlists_real_format |  |
| engine/core/apple | TestOpenSongMasterPlaylistFailures | Test | engine/core/apple/open_test.go:282 |  | ported | tests::lossless_needs_a_dialer_and_a_playable_master |  |
| engine/core/apple | TestOpenSongNotFoundVariants | Test | engine/core/apple/open_test.go:179 |  | ported | tests::a_song_that_is_not_found_says_so |  |
| engine/core/apple | TestOpenSongTokenHandling | Test | engine/core/apple/open_test.go:157 |  | ported | tests::a_supplied_token_loses_its_bearer_prefix_and_a_missing_one_is_fetched_once |  |
| engine/core/apple | TestOpenSongWebplaybackFailure | Test | engine/core/apple/open_test.go:217 |  | ported | tests::aac_goes_through_webplayback_even_when_lossless_is_asked_for |  |
| engine/core/apple | TestQualityLineSaysWhatWasRequestedAndWhatPlays | Test | engine/core/apple/videofallback_test.go:127 |  | ported | tests::the_quality_line_and_the_variant_list_read_as_expected;tests::log_lines_and_helpers_agree_with_go |  |
| engine/core/apple | TestRememberRefusalSweepsExpiredEntries | Test | engine/core/apple/open_test.go:430 |  | ported | tests::an_expired_refusal_is_swept_when_another_is_recorded |  |
| engine/core/apple | TestSeekableOpenerAsksForALicenceWhenEncrypted | Test | engine/core/apple/provider_http_test.go:204 |  | ported | tests::a_clear_playlist_needs_no_licence_and_an_encrypted_one_asks_for_it |  |
| engine/core/apple | TestSeekableOpenerReportsAMissingPlaylist | Test | engine/core/apple/provider_http_test.go:234 |  | ported | tests::a_clear_playlist_needs_no_licence_and_an_encrypted_one_asks_for_it |  |
| engine/core/apple | TestSeekableOpenerWithAClearPlaylist | Test | engine/core/apple/provider_http_test.go:188 |  | ported | tests::a_clear_playlist_needs_no_licence_and_an_encrypted_one_asks_for_it |  |
| engine/core/apple | TestTraitSet | Test | engine/core/apple/apple_test.go:21 | the trait lookup is a slice search inside open_song; the trait-driven codec choices are tested through it | covered-by-another-test | tests::lossless_reports_the_playlists_real_format;tests::atmos_and_its_fallbacks |  |
| engine/core/apple | TestTraitSet_Empty | Test | engine/core/apple/apple_test.go:34 | a song with no audioTraits falls to AAC | covered-by-another-test | tests::aac_goes_through_webplayback_even_when_lossless_is_asked_for |  |
| engine/core/apple | TestVideoOpenDoesNotFallBackOnOtherErrors | Test | engine/core/apple/videofallback_test.go:103 | Only a refusal moves down a tier; a network failure or a cancelled open is reported as it is. | ported | tests::only_a_refusal_moves_down_a_tier |  |
| engine/core/apple | TestVideoOpenFailsWhenEveryTierIsRefused | Test | engine/core/apple/videofallback_test.go:87 |  | ported | tests::the_fallback_keeps_going_and_fails_when_every_tier_is_refused |  |
| engine/core/apple | TestVideoOpenFallsBackWhenTheLicenceIsRefused | Test | engine/core/apple/videofallback_test.go:42 |  | ported | tests::a_refused_licence_moves_a_video_down_a_tier_and_is_remembered |  |
| engine/core/apple | TestVideoOpenKeepsWorkingDownTheTiers | Test | engine/core/apple/videofallback_test.go:73 |  | ported | tests::the_fallback_keeps_going_and_fails_when_every_tier_is_refused |  |
| engine/core/apple | TestWebplaybackAssetURL | Test | engine/core/apple/provider_http_test.go:108 | recorded replies with every flavor compare the asset URL and the error text with Go's | covered-by-another-test | tests::webplayback_requests_and_replies_agree_with_go |  |
| engine/core/apple | TestWebplaybackFailures | Test | engine/core/apple/provider_http_test.go:122 | recorded 401 and 503 replies, malformed JSON, empty lists and wrong-typed fields compare their error text with Go's | covered-by-another-test | tests::webplayback_requests_and_replies_agree_with_go |  |
| engine/core/apple | TestWebplaybackRequestAndParsing | Test | engine/core/apple/provider_http_test.go:85 | recorded requests compare the URL, headers and JSON body (country upper-cased except for us) with Go's | covered-by-another-test | tests::webplayback_requests_and_replies_agree_with_go |  |
| engine/core/archtest | TestArchAppleDoesNotImportRunv3 | Test | engine/core/archtest/arch_test.go:88 |  | open |  |  |
| engine/core/archtest | TestArchDRMDoesNotImportFairplay | Test | engine/core/archtest/arch_test.go:137 | TestArchDRMDoesNotImportFairplay: engine/drm must not import engine/fairplay. | open |  |  |
| engine/core/archtest | TestArchEngineDoesNotDirectlyImportStructs | Test | engine/core/archtest/arch_test.go:176 | TestArchEngineDoesNotDirectlyImportConfig: engine packages must not | open |  |  |
| engine/core/archtest | TestArchEngineDoesNotImportCmd | Test | engine/core/archtest/arch_test.go:124 | TestArchEngineDoesNotImportCmd: engine packages must never import cmd/* | open |  |  |
| engine/core/archtest | TestArchEngineDoesNotImportTUI | Test | engine/core/archtest/arch_test.go:154 | TestArchEngineDoesNotImportTUI: engine packages must never import the TUI | open |  |  |
| engine/core/archtest | TestArchExportDoesNotDirectlyImportEngineInternals | Test | engine/core/archtest/arch_test.go:210 | TestArchExportDoesNotDirectlyImportEngineInternals: engine/export interacts | open |  |  |
| engine/core/archtest | TestArchFairplayDoesNotImportDRM | Test | engine/core/archtest/arch_test.go:146 | TestArchFairplayDoesNotImportDRM: engine/fairplay must not import engine/drm. | open |  |  |
| engine/core/archtest | TestArchHLSDoesNotImportRunv3 | Test | engine/core/archtest/arch_test.go:94 |  | open |  |  |
| engine/core/archtest | TestArchMediaHasNoAppleSpecificDeps | Test | engine/core/archtest/arch_test.go:102 | TestArchMediaHasNoAppleSpecificDeps: engine/media is the provider-agnostic | open |  |  |
| engine/core/archtest | TestArchNoCycles | Test | engine/core/archtest/arch_test.go:114 | TestArchNoCycles: `go build ./...` succeeds (import cycles fail the build). | open |  |  |
| engine/core/archtest | TestArchPlaybackDoesNotImportRunv3 | Test | engine/core/archtest/arch_test.go:82 |  | open |  |  |
| engine/core/archtest | TestArchRunv2ImportedOnlyByFairplay | Test | engine/core/archtest/arch_test.go:192 | TestArchAlacstreamImportedOnlyByFairplay: only engine/fairplay may import | open |  |  |
| engine/core/archtest | TestArchRunv3ImportedOnlyByFairplay | Test | engine/core/archtest/arch_test.go:68 | TestArchRunv3ImportedOnlyByFairplay: among engine packages, only | open |  |  |
| engine/core/autoeq | TestAPORoundTrip | Test | engine/core/autoeq/apo_test.go:10 | ExportAPO and parseAPO are the two halves of EqualizerAPO text import/export; what one | open |  |  |
| engine/core/autoeq | TestDecodeFRCurveKeepsOnlyTheAudibleRange | Test | engine/core/autoeq/autoeq_fetch_test.go:103 |  | open |  |  |
| engine/core/autoeq | TestDefaultTarget | Test | engine/core/autoeq/autoeq_fetch_test.go:121 |  | open |  |  |
| engine/core/autoeq | TestF16ToF32 | Test | engine/core/autoeq/autoeq_fetch_test.go:72 |  | open |  |  |
| engine/core/autoeq | TestFFmpegChain | Test | engine/core/autoeq/autoeq_fetch_test.go:130 |  | open |  |  |
| engine/core/autoeq | TestFetchBandsFailures | Test | engine/core/autoeq/autoeq_fetch_test.go:307 |  | open |  |  |
| engine/core/autoeq | TestFetchBandsFallsBackToTheDefaultTarget | Test | engine/core/autoeq/autoeq_fetch_test.go:286 |  | open |  |  |
| engine/core/autoeq | TestFetchBandsMapsFilterTypesAndCaches | Test | engine/core/autoeq/autoeq_fetch_test.go:257 |  | open |  |  |
| engine/core/autoeq | TestFetchFRDecodesCurvesAndCaches | Test | engine/core/autoeq/autoeq_fetch_test.go:320 |  | open |  |  |
| engine/core/autoeq | TestFetchFRRejectsIncompleteResponses | Test | engine/core/autoeq/autoeq_fetch_test.go:341 |  | open |  |  |
| engine/core/autoeq | TestFetchIndexErrors | Test | engine/core/autoeq/autoeq_fetch_test.go:216 |  | open |  |  |
| engine/core/autoeq | TestFetchIndexParsesAndCaches | Test | engine/core/autoeq/autoeq_fetch_test.go:191 |  | open |  |  |
| engine/core/autoeq | TestFetchTargetsParsesAndCaches | Test | engine/core/autoeq/autoeq_fetch_test.go:234 |  | open |  |  |
| engine/core/autoeq | TestParseAPOIgnoresNoiseAndRequiresABand | Test | engine/core/autoeq/autoeq_fetch_test.go:177 |  | open |  |  |
| engine/core/autoeq | TestParseAPORejectsTextWithoutFilters | Test | engine/core/autoeq/apo_test.go:41 |  | open |  |  |
| engine/core/autoeq | TestSettingsRoundTripAndBadFiles | Test | engine/core/autoeq/autoeq_fetch_test.go:150 |  | open |  |  |
| engine/core/autoeq | TestSlugify | Test | engine/core/autoeq/autoeq_fetch_test.go:58 |  | open |  |  |
| engine/core/cavern | TestCavernBinaryAndStreamWithoutServer | Test | engine/core/cavern/cavern_test.go:165 |  | open |  |  |
| engine/core/cavern | TestEnsureHRTFEnablesHeadphoneVirtualizer | Test | engine/core/cavern/cavern_test.go:134 |  | open |  |  |
| engine/core/cavern | TestFeedSocketFramesInputAndEndsWithEOF | Test | engine/core/cavern/cavern_test.go:97 |  | open |  |  |
| engine/core/cavern | TestFeedSocketReportsSourceError | Test | engine/core/cavern/cavern_test.go:124 |  | open |  |  |
| engine/core/cavern | TestReadSocketCopiesChunksUntilEOS | Test | engine/core/cavern/cavern_test.go:57 |  | open |  |  |
| engine/core/cavern | TestReadSocketErrors | Test | engine/core/cavern/cavern_test.go:73 |  | open |  |  |
| engine/core/cavern | TestStreamEndToEndThroughTheServer | Test | engine/core/cavern/stream_fake_server_test.go:86 |  | open |  |  |
| engine/core/cavern | TestStreamReportsAFailingWriter | Test | engine/core/cavern/stream_fake_server_test.go:132 |  | open |  |  |
| engine/core/cavern | TestStreamReportsAServerThatNeverAppears | Test | engine/core/cavern/stream_fake_server_test.go:102 |  | open |  |  |
| engine/core/cavern | TestStreamStopsWhenTheContextIsCancelled | Test | engine/core/cavern/stream_fake_server_test.go:115 |  | open |  |  |
| engine/core/cavern | TestStreamingWAVHeader | Test | engine/core/cavern/cavern_test.go:36 |  | open |  |  |
| engine/core/diskcache | TestAAC_TTFB_StreamingVsFullDownload | Test | engine/core/diskcache/aac_ttfb_decision_test.go:43 |  | ported | tests::aac_ttfb_streaming_vs_full_download |  |
| engine/core/diskcache | TestClearOnMissingDirErrors | Test | engine/core/diskcache/coverage_test.go:90 |  | ported | tests::clear_on_a_missing_dir_errors |  |
| engine/core/diskcache | TestCommitKeepsKeyClaimedUntilRenamed | Test | engine/core/diskcache/streaming_test.go:278 | While a writer is committing, the key must stay claimed until the rename is | ported | tests::commit_keeps_the_key_claimed_until_renamed |  |
| engine/core/diskcache | TestCommitPublishesTheWholeFile | Test | engine/core/diskcache/finish_test.go:54 |  | ported | tests::commit_publishes_the_whole_file |  |
| engine/core/diskcache | TestCommitRenameFailureCleansUp | Test | engine/core/diskcache/coverage_test.go:280 |  | ported | tests::commit_rename_failure_cleans_up |  |
| engine/core/diskcache | TestCompatRead | Test | engine/core/diskcache/compat_test.go:75 | Go verifies a diskcache directory written by Rust (ADAM_COMPAT_WRITE then ADAM_COMPAT_READ) | covered-by-another-test | tests::compat_export |  |
| engine/core/diskcache | TestCompatWrite | Test | engine/core/diskcache/compat_test.go:41 | Go writes the diskcache fixture that the Rust reads_the_cache_directory_the_go_engine_wrote test consumes | covered-by-another-test | tests::writes_the_same_files_the_go_engine_does |  |
| engine/core/diskcache | TestDiscardAfterCommitKeepsTheEntry | Test | engine/core/diskcache/coverage_test.go:118 |  | ported | tests::a_committed_entry_survives_later_cleanup |  |
| engine/core/diskcache | TestDiscardRemovesTempAndFreesKey | Test | engine/core/diskcache/coverage_test.go:99 |  | ported | tests::discard_removes_the_temp_and_frees_the_key |  |
| engine/core/diskcache | TestEvictCoalescesConcurrentRequests | Test | engine/core/diskcache/streaming_test.go:350 | A burst of commits requests many evictions at once: they must not run concurrently | ported | tests::evict_coalesces_concurrent_requests |  |
| engine/core/diskcache | TestEvictExpiredHonoursTTL | Test | engine/core/diskcache/coverage_test.go:131 |  | ported | tests::evict_expired_honours_the_ttl |  |
| engine/core/diskcache | TestEvictReclaimsOnlyStaleTmpFiles | Test | engine/core/diskcache/finish_test.go:85 |  | ported | tests::evict_reclaims_only_stale_tmp_files |  |
| engine/core/diskcache | TestEvictRemovesOldestFirstUntilUnderLimit | Test | engine/core/diskcache/coverage_test.go:167 |  | ported | tests::evict_removes_oldest_first_until_under_the_limit |  |
| engine/core/diskcache | TestEvictWithoutLimitIsNoOp | Test | engine/core/diskcache/coverage_test.go:187 |  | ported | tests::evict_without_a_limit_is_a_no_op |  |
| engine/core/diskcache | TestExpiredEntryIsAMissForGetAndPath | Test | engine/core/diskcache/coverage_test.go:151 |  | ported | tests::expired_entry_is_a_miss_for_get_and_path |  |
| engine/core/diskcache | TestFilenameStaysInsideDir | Test | engine/core/diskcache/safe_test.go:9 |  | ported | tests::filename_stays_inside_the_dir |  |
| engine/core/diskcache | TestGetDuringConcurrentEvictionNeverReturnsHalfAFile | Test | engine/core/diskcache/coverage_test.go:197 |  | ported | tests::get_during_concurrent_eviction_never_returns_half_a_file |  |
| engine/core/diskcache | TestImprovement03_StreamingCacheServesBeforeCommit | Test | engine/core/diskcache/improvements_decision_test.go:23 | ── #3 Streaming cache (serve-while-downloading) already implemented ── | ported | tests::streaming_cache_serves_before_commit |  |
| engine/core/diskcache | TestPathHitRefreshesRecency | Test | engine/core/diskcache/streaming_test.go:320 | Path is how players that open the file themselves use the cache; a hit must count as a | ported | tests::path_hit_refreshes_recency |  |
| engine/core/diskcache | TestReaderAfterCommitAndLastReaderGoneStillReads | Test | engine/core/diskcache/diskcache_test.go:5 |  | ported | tests::reader_after_commit_and_last_reader_gone_still_reads |  |
| engine/core/diskcache | TestReaderOfDiscardedWriterIsAbortedNotBroken | Test | engine/core/diskcache/diskcache_test.go:32 |  | ported | tests::reader_of_a_discarded_writer_is_aborted_not_broken |  |
| engine/core/diskcache | TestRemoveInFlightDropsUnfinishedDownloadsOnly | Test | engine/core/diskcache/inflight_test.go:9 |  | ported | tests::remove_in_flight_drops_unfinished_downloads_only |  |
| engine/core/diskcache | TestSetConfigAndLimits | Test | engine/core/diskcache/coverage_test.go:54 |  | ported | tests::set_config_and_limits |  |
| engine/core/diskcache | TestStatsRemoveAndClear | Test | engine/core/diskcache/coverage_test.go:65 |  | ported | tests::stats_remove_and_clear |  |
| engine/core/diskcache | TestStreamingFinishIsSingleShot | Test | engine/core/diskcache/finish_test.go:10 |  | ported | tests::streaming_finish_is_single_shot |  |
| engine/core/diskcache | TestStreamingPutWriter_BasicReadWrite | Test | engine/core/diskcache/streaming_test.go:15 |  | ported | tests::streaming_basic_read_write |  |
| engine/core/diskcache | TestStreamingPutWriter_DiscardPropagatesError | Test | engine/core/diskcache/streaming_test.go:65 |  | ported | tests::streaming_discard_propagates_the_error |  |
| engine/core/diskcache | TestStreamingPutWriter_GetStreaming | Test | engine/core/diskcache/streaming_test.go:157 |  | ported | tests::streaming_get_streaming |  |
| engine/core/diskcache | TestStreamingPutWriter_InFlightBlocksSecondPut | Test | engine/core/diskcache/streaming_test.go:176 |  | ported | tests::streaming_in_flight_blocks_a_second_put |  |
| engine/core/diskcache | TestStreamingPutWriter_MultipleReaders | Test | engine/core/diskcache/streaming_test.go:95 |  | ported | tests::streaming_multiple_readers |  |
| engine/core/diskcache | TestStreamingPutWriter_NewReaderAt | Test | engine/core/diskcache/streaming_test.go:127 |  | ported | tests::streaming_new_reader_at |  |
| engine/core/diskcache | TestStreamingPutWriter_NewReaderIfActiveAfterCommit | Test | engine/core/diskcache/streaming_test.go:259 |  | ported | tests::streaming_new_reader_if_active_after_commit |  |
| engine/core/diskcache | TestStreamingReaderCloseCommittedWriterRelease | Test | engine/core/diskcache/streaming_close_test.go:181 |  | ported | tests::reader_close_committed_writer_release |  |
| engine/core/diskcache | TestStreamingReaderCloseIdempotent | Test | engine/core/diskcache/streaming_close_test.go:68 |  | ported | tests::reader_close_is_idempotent |  |
| engine/core/diskcache | TestStreamingReaderCloseKeepsWriterReference | Test | engine/core/diskcache/streaming_close_test.go:128 |  | ported | tests::reader_close_keeps_the_writer_reference |  |
| engine/core/diskcache | TestStreamingReaderClosePreservesDiscardError | Test | engine/core/diskcache/streaming_close_test.go:161 |  | ported | tests::reader_close_preserves_the_discard_error |  |
| engine/core/diskcache | TestStreamingReader_AbortUnblocksRead | Test | engine/core/diskcache/streaming_test.go:233 |  | ported | tests::streaming_reader_abort_unblocks_read |  |
| engine/core/diskcache | TestStreamingReader_SeekPastWrittenBlocksUntilData | Test | engine/core/diskcache/streaming_test.go:198 |  | ported | tests::streaming_reader_seek_past_written_blocks_until_data |  |
| engine/core/diskcache | TestStreamingWrittenAndReaderSizeAndSeek | Test | engine/core/diskcache/coverage_test.go:245 |  | ported | tests::streaming_written_and_reader_size_and_seek |  |
| engine/core/drm | FuzzOpenBundle | Fuzz | engine/core/drm/identity_bundle_test.go:536 | behaviour ported from the Go test into the named Rust test | ported | tests::hostile_bundles_never_panic_and_what_opens_keeps_the_importers_promises |  |
| engine/core/drm | TestAnsweredChallengeIsWithdrawn | Test | engine/core/drm/web_session_test.go:193 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::challenges_are_numbered_and_an_answered_one_is_withdrawn |  |
| engine/core/drm | TestAuthCoordinatorAbortedSignInRaisesNoCredentialForm | Test | engine/core/drm/auth_test.go:102 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::an_aborted_sign_in_raises_no_credential_form |  |
| engine/core/drm | TestAuthCoordinatorCanceledChallengeDoesNotLeakReply | Test | engine/core/drm/auth_test.go:36 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_cancelled_challenge_does_not_leak_a_reply |  |
| engine/core/drm | TestAuthCoordinatorRejectsUnsolicitedAndDuplicateReplies | Test | engine/core/drm/auth_test.go:9 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_coordinator_rejects_unsolicited_and_duplicate_replies |  |
| engine/core/drm | TestAuthCoordinatorUnattendedSignInNeverPromptsForACode | Test | engine/core/drm/auth_test.go:47 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::an_unattended_sign_in_never_prompts_for_a_code |  |
| engine/core/drm | TestAuthCoordinatorWithdrawsAChallengeThatEnds | Test | engine/core/drm/auth_test.go:84 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_challenge_that_ends_is_withdrawn |  |
| engine/core/drm | TestAuthenticateForgetsCredentials | Test | engine/core/drm/login_hardening_test.go:39 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_finished_sign_in_forgets_the_credentials |  |
| engine/core/drm | TestAuthenticateRefusesWhilePausedAndCancelIsNotAFailure | Test | engine/core/drm/login_hardening_test.go:153 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::authenticate_refuses_while_paused_and_a_cancel_is_not_a_failure |  |
| engine/core/drm | TestBackstopRecoveredByTheNextProcess | Test | engine/core/drm/logout_test.go:509 | recorded directories with backstop files are recovered by a fresh manager | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory |  |
| engine/core/drm | TestBackstopWrittenDuringCleanupIsNotLost | Test | engine/core/drm/logout_test.go:482 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_backstop_written_during_cleanup_is_not_lost |  |
| engine/core/drm | TestBundleAllFailuresLookTheSame | Test | engine/core/drm/identity_bundle_test.go:180 | every recorded failure, from a wrong passphrase to a hostile zip, has the one error text | covered-by-another-test | tests::bundles_open_and_fail_exactly_as_they_do_in_go |  |
| engine/core/drm | TestBundleCraftedButValidIsAccepted | Test | engine/core/drm/identity_bundle_test.go:382 | recorded crafted bundles with valid crypto (deflate, order, setuid, descriptors) are accepted | covered-by-another-test | tests::bundles_open_and_fail_exactly_as_they_do_in_go |  |
| engine/core/drm | TestBundleExportIsAParsableZipWithAReadableManifest | Test | engine/core/drm/identity_bundle_test.go:503 |  | ported | tests::a_bundle_round_trips_and_leaves_the_active_identity_alone |  |
| engine/core/drm | TestBundleExportOfASavedIdentityAndAnIdentityWithoutRecords | Test | engine/core/drm/identity_bundle_test.go:130 | exports with and without Apple records open in both engines | covered-by-another-test | tests::bundles_written_here_open_here_and_in_go;tests::bundles_open_and_fail_exactly_as_they_do_in_go |  |
| engine/core/drm | TestBundleImportRenamesATakenLabel | Test | engine/core/drm/identity_bundle_test.go:153 |  | ported | tests::an_imported_label_that_is_taken_gets_a_number |  |
| engine/core/drm | TestBundlePassphraseRules | Test | engine/core/drm/identity_bundle_test.go:166 |  | ported | tests::passphrases_are_checked_and_failures_are_throttled |  |
| engine/core/drm | TestBundleRejectsBadInnerContent | Test | engine/core/drm/identity_bundle_test.go:390 | recorded inner zips with extra names, traversal, links, a size lie, a zip bomb and wrong hashes are refused | covered-by-another-test | tests::bundles_open_and_fail_exactly_as_they_do_in_go |  |
| engine/core/drm | TestBundleRejectsHostileZips | Test | engine/core/drm/identity_bundle_test.go:259 | recorded outer zips with comments, extra fields, flags, links, devices, duplicate or extra entries and flipped headers are accepted and refused as Go does | covered-by-another-test | tests::bundles_open_and_fail_exactly_as_they_do_in_go |  |
| engine/core/drm | TestBundleRoundTripLeavesTheActiveIdentityAlone | Test | engine/core/drm/identity_bundle_test.go:99 |  | ported | tests::a_bundle_round_trips_and_leaves_the_active_identity_alone |  |
| engine/core/drm | TestBundleThrottlesRepeatedFailures | Test | engine/core/drm/identity_bundle_test.go:213 |  | ported | tests::passphrases_are_checked_and_failures_are_throttled |  |
| engine/core/drm | TestCBCSEmptyAdamIDEndsTheSession | Test | engine/core/drm/cbcs_serve_fsm_test.go:82 |  | ported | cbcs_serve_tests::an_empty_adam_id_ends_the_session |  |
| engine/core/drm | TestCBCSKeySwitchKeepsTheConnectionAndUsesEachKey | Test | engine/core/drm/cbcs_serve_fsm_test.go:64 |  | ported | cbcs_serve_tests::a_key_switch_keeps_the_connection_and_uses_each_key |  |
| engine/core/drm | TestCBCSNeverPanicsOrHangsOnRandomBytes | Test | engine/core/drm/cbcs_serve_fsm_test.go:132 | Whatever bytes arrive, the automaton halts without panicking. | ported | cbcs_serve_tests::random_bytes_never_panic_or_hang |  |
| engine/core/drm | TestCBCSOpenKeyFailureEndsTheSession | Test | engine/core/drm/cbcs_serve_fsm_test.go:112 |  | ported | cbcs_serve_tests::a_key_that_will_not_open_ends_the_session_with_that_error |  |
| engine/core/drm | TestCBCSOversizedSampleIsRefusedBeforeAllocating | Test | engine/core/drm/cbcs_serve_fsm_test.go:120 |  | ported | cbcs_serve_tests::an_oversized_sample_is_refused_before_allocating |  |
| engine/core/drm | TestCBCSTruncatedInputIsAnErrorNotACleanEnd | Test | engine/core/drm/cbcs_serve_fsm_test.go:91 | EOF is a clean end only at a record boundary: where the next adamID would start, or where the next | ported | cbcs_serve_tests::truncated_input_is_an_error_not_a_clean_end |  |
| engine/core/drm | TestCancelSignInOnlyActsOnARunningSignIn | Test | engine/core/drm/auth_test.go:125 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::cancel_sign_in_only_acts_on_a_running_sign_in |  |
| engine/core/drm | TestChallengeKeepsReplySentRightAfterAnnouncement | Test | engine/core/drm/crash_budget_test.go:59 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_reply_sent_right_after_the_announcement_is_kept |  |
| engine/core/drm | TestChallengesAreNumbered | Test | engine/core/drm/web_session_test.go:172 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::challenges_are_numbered_and_an_answered_one_is_withdrawn |  |
| engine/core/drm | TestChangeIdentityConcurrentCallers | Test | engine/core/drm/identity_change_test.go:193 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::concurrent_identity_changes_run_one_at_a_time |  |
| engine/core/drm | TestChangeIdentityKeepsASignInOutWhileItRuns | Test | engine/core/drm/identity_change_test.go:154 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::an_identity_change_keeps_sign_ins_out_while_it_runs |  |
| engine/core/drm | TestChangeIdentityRefusesAfterShutdown | Test | engine/core/drm/identity_change_test.go:222 | a closed manager refuses an identity change | covered-by-another-test | manager_tests::a_closed_manager_refuses_a_change_and_plain_sign_outs_pass_through_unchanged |  |
| engine/core/drm | TestChangeIdentityRefusesUnlessSignedOut | Test | engine/core/drm/identity_change_test.go:28 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::an_identity_change_refuses_unless_signed_out |  |
| engine/core/drm | TestChangeIdentityRefusesWhileASignInRunsOrALogoutIsPending | Test | engine/core/drm/identity_change_test.go:50 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::an_identity_change_refuses_while_a_sign_in_runs_or_a_sign_out_is_pending |  |
| engine/core/drm | TestChangeIdentityReportsAFailedStepAndStillReopensTheGate | Test | engine/core/drm/identity_change_test.go:140 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_failed_identity_step_is_reported_and_the_gate_still_reopens |  |
| engine/core/drm | TestChangeIdentityRestoresASavedIdentityAndKeepsItsAndroidID | Test | engine/core/drm/identity_change_test.go:111 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::an_identity_change_can_restore_a_saved_identity |  |
| engine/core/drm | TestChangeIdentityWipesThenAppliesBeforeTheGateReopens | Test | engine/core/drm/identity_change_test.go:70 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::an_identity_change_wipes_then_applies_before_the_gate_reopens |  |
| engine/core/drm | TestClassifyOutageIsNotALockedAccount | Test | engine/core/drm/login_hardening_test.go:200 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::classification_of_outages_and_the_pause_after_rejections |  |
| engine/core/drm | TestClassifySignInError | Test | engine/core/drm/login_hardening_test.go:104 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::classification_of_outages_and_the_pause_after_rejections |  |
| engine/core/drm | TestClearSessionKeepsDeviceIdentity | Test | engine/core/drm/web_session_test.go:214 | recorded clears keep device-id, adi.pb, IC-Info.sids and fsi.pdat | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory |  |
| engine/core/drm | TestClearSessionLeavesNoLogoutMarker | Test | engine/core/drm/web_session_test.go:46 | every recorded clear leaves the directory without a logout marker, compared file by file with Go's | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory |  |
| engine/core/drm | TestCompatBundleWrite | Test | engine/core/drm/compat_bundle_test.go:154 | Go writes the bundle fixture the Rust test replays | covered-by-another-test | tests::bundles_open_and_fail_exactly_as_they_do_in_go |  |
| engine/core/drm | TestCompatIdentityWrite | Test | engine/core/drm/compat_identity_test.go:70 | Go writes the identity and labels fixtures the Rust tests replay | covered-by-another-test | tests::the_identity_store_agrees_with_go_on_every_folder_and_operation;tests::labels_agree_with_go |  |
| engine/core/drm | TestCompatStateWrite | Test | engine/core/drm/compat_state_test.go:15 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | tests::state_strings_and_snapshots_agree_with_go |  |
| engine/core/drm | TestCompatWrite | Test | engine/core/drm/compat_test.go:53 | Go writes the deviceinfo and classify fixtures the two Rust tests replay | covered-by-another-test | tests::device_info_agrees_with_go_for_every_directory_and_profile;tests::classification_agrees_with_go |  |
| engine/core/drm | TestCompletePendingLogoutFinishesAnInterruptedLogout | Test | engine/core/drm/web_session_test.go:61 | recorded directories with a marker or backstops are finished by complete, compared file by file | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory |  |
| engine/core/drm | TestCompletePendingLogoutHonoursTheScope | Test | engine/core/drm/logout_test.go:170 | device markers remove the device files and account markers keep them, in recorded directories | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory |  |
| engine/core/drm | TestCompletePendingLogoutKeepsALiveSession | Test | engine/core/drm/web_session_test.go:78 | a pending logout is finished without touching a live session | covered-by-another-test | manager_tests::clearing_the_session_leaves_no_marker_and_a_pending_logout_is_finished |  |
| engine/core/drm | TestCorruptDeviceIDIsReplaced | Test | engine/core/drm/deviceid_test.go:50 | recorded directories with invalid device-id contents get a fresh ID | covered-by-another-test | tests::device_info_agrees_with_go_for_every_directory_and_profile |  |
| engine/core/drm | TestCrashBudgetCountsOnlyConsecutiveCrashes | Test | engine/core/drm/crash_budget_test.go:22 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_crash_budget_counts_only_consecutive_crashes |  |
| engine/core/drm | TestDRMStateStrings | Test | engine/core/drm/manager_unit_test.go:823 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::every_state_has_a_name_and_zero_is_unknown |  |
| engine/core/drm | TestDeviceInfoPinsTheEnglishLocale | Test | engine/core/drm/deviceid_test.go:86 | Apple's library answers in the locale this string names. The sign-in code reads its English wording, in | ported | tests::a_new_install_gets_its_own_stable_device_id |  |
| engine/core/drm | TestDeviceProfileEnvOverridesTheFileAndForgetDeviceKeepsIt | Test | engine/core/drm/deviceid_test.go:132 | behaviour ported from the Go test into the named Rust test | ported | tests::the_environment_profile_wins_over_the_file,manager_tests::forgetting_the_device_never_removes_the_profile_choice |  |
| engine/core/drm | TestDeviceProfilePresetsAreWellFormed | Test | engine/core/drm/deviceid_test.go:154 | Every preset must survive the 9-field split and the model pattern, and only the default may be Samsung. | ported | tests::every_preset_is_usable_and_only_the_default_is_samsung |  |
| engine/core/drm | TestDeviceProfileSelectsTheModelAndNothingElse | Test | engine/core/drm/deviceid_test.go:96 | recorded profile files and environment values (presets in any case, free-form models, bad ones, padded ones) give Go's device string | covered-by-another-test | tests::device_info_agrees_with_go_for_every_directory_and_profile |  |
| engine/core/drm | TestDirectorySyncFailureKeepsTheGateClosed | Test | engine/core/drm/logout_test.go:521 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_directory_sync_failure_keeps_the_gate_closed |  |
| engine/core/drm | TestEmitOrderNeverRegressesCapabilities | Test | engine/core/drm/crash_budget_test.go:88 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_fairplay_ready_event_carries_the_capabilities_and_the_emit_order_never_regresses_them |  |
| engine/core/drm | TestEnterRejectsContextsFromAPreviousRun | Test | engine/core/drm/adamplay_backend_inflight_test.go:65 | A key context opened before a restart must not be used after it. | ported | adamplay::tests::a_context_from_a_previous_run_is_refused |  |
| engine/core/drm | TestExistingSessionKeepsTheSharedID | Test | engine/core/drm/deviceid_test.go:42 | recorded directories with session-ready and no device-id give the legacy ID | covered-by-another-test | tests::device_info_agrees_with_go_for_every_directory_and_profile |  |
| engine/core/drm | TestFailedDeleteKeepsTheRequest | Test | engine/core/drm/logout_test.go:198 |  | ported | tests::a_failed_delete_keeps_the_request_and_a_failed_marker_write_changes_nothing |  |
| engine/core/drm | TestFailedReplayBlocksSignInUntilItSucceeds | Test | engine/core/drm/logout_test.go:380 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_failed_replay_blocks_sign_in_until_it_succeeds |  |
| engine/core/drm | TestFailedSignOutWipeLeavesReplaying | Test | engine/core/drm/logout_test.go:552 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_failed_wipe_leaves_the_sign_out_replaying |  |
| engine/core/drm | TestFairPlayReadyEventCarriesCapabilities | Test | engine/core/drm/crash_budget_test.go:74 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_fairplay_ready_event_carries_the_capabilities_and_the_emit_order_never_regresses_them |  |
| engine/core/drm | TestForgetDeviceGivesANewDevice | Test | engine/core/drm/logout_test.go:153 | a device-scope pass removes device-id, and the next device string gets a fresh ID | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory;tests::device_info_agrees_with_go_for_every_directory_and_profile |  |
| engine/core/drm | TestGateAndMarkerAreAtomicForSignIn | Test | engine/core/drm/logout_test.go:421 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_gate_and_the_marker_are_one_step_for_a_sign_in |  |
| engine/core/drm | TestHardKilledOwnerLeavesTheSessionUsable | Test | engine/core/drm/shutdown_signedin_test.go:76 | A hard kill never releases anything by itself: the operating system drops the lock with the process, and | ported | manager_tests::a_hard_killed_owner_leaves_the_session_usable |  |
| engine/core/drm | TestIdentityActiveDescribesWithoutLeaking | Test | engine/core/drm/identity_test.go:83 | recorded Active results never carry the Android ID or a record | covered-by-another-test | tests::the_identity_store_agrees_with_go_on_every_folder_and_operation |  |
| engine/core/drm | TestIdentityDamagedSavedFolderIsIgnoredNotHalfLoaded | Test | engine/core/drm/identity_test.go:186 | recorded saved folders with bad metadata or files are left out of the list | covered-by-another-test | tests::the_identity_store_agrees_with_go_on_every_folder_and_operation |  |
| engine/core/drm | TestIdentityLabelValidation | Test | engine/core/drm/identity_test.go:42 | every label of the pool, valid and not, gives Go's result and text | covered-by-another-test | tests::labels_agree_with_go |  |
| engine/core/drm | TestIdentityPresetListIsStable | Test | engine/core/drm/identity_test.go:264 | recorded preset names and info | covered-by-another-test | tests::the_identity_store_agrees_with_go_on_every_folder_and_operation |  |
| engine/core/drm | TestIdentityRestoreReplacesEveryFile | Test | engine/core/drm/identity_test.go:213 | recorded restores compare every file of the folder with Go's | covered-by-another-test | tests::the_identity_store_agrees_with_go_on_every_folder_and_operation |  |
| engine/core/drm | TestIdentitySaveListDeleteAndLimits | Test | engine/core/drm/identity_test.go:105 | recorded saves, lists and deletes, including duplicates, label clashes and the order of the list | covered-by-another-test | tests::the_identity_store_agrees_with_go_on_every_folder_and_operation |  |
| engine/core/drm | TestIdentitySaveWithNoIdentityYetCreatesOne | Test | engine/core/drm/identity_test.go:173 | recorded saves from a folder with no device-id create one | covered-by-another-test | tests::the_identity_store_agrees_with_go_on_every_folder_and_operation |  |
| engine/core/drm | TestIdentitySetPreset | Test | engine/core/drm/identity_test.go:243 | recorded presets, the environment lock and unknown names | covered-by-another-test | tests::the_identity_store_agrees_with_go_on_every_folder_and_operation |  |
| engine/core/drm | TestInitialStatusIsStoppedNotUnknown | Test | engine/core/drm/web_session_test.go:114 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_initial_status_is_stopped_not_unknown |  |
| engine/core/drm | TestLoginDatabaseAloneIsNotASession | Test | engine/core/drm/web_session_test.go:37 | recorded directories holding only mpl_db report no session | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory |  |
| engine/core/drm | TestLogoutDuringVerificationCodeIsImmediateAndComplete | Test | engine/core/drm/logout_test.go:272 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_sign_out_during_the_verification_code_wait_returns_promptly_and_completely |  |
| engine/core/drm | TestLogoutKeepsTheIDAndForgetDeviceRenewsIt | Test | engine/core/drm/deviceid_test.go:60 | sign-out keeps the device id and forget-device renews it | covered-by-another-test | manager_tests::a_sign_out_keeps_the_device_identity;manager_tests::forgetting_the_device_gives_a_new_one |  |
| engine/core/drm | TestLogoutToleratesNilSink | Test | engine/core/drm/crash_budget_test.go:50 | behaviour ported from the Go test into the named Rust test | ported | manager_tests::a_logout_works_with_no_event_sink_and_a_recovery_in_progress |  |
| engine/core/drm | TestLogoutWipesEvenWhenStopFails | Test | engine/core/drm/logout_test.go:312 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_sign_out_wipes_even_when_stop_fails |  |
| engine/core/drm | TestManagerAuthenticateForwardsCredentials | Test | engine/core/drm/manager_unit_test.go:340 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::authenticate_stops_a_running_backend_and_forwards_the_credentials |  |
| engine/core/drm | TestManagerAuthenticateStopsRunningBackend | Test | engine/core/drm/manager_unit_test.go:313 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::authenticate_stops_a_running_backend_and_forwards_the_credentials |  |
| engine/core/drm | TestManagerBackendStartError | Test | engine/core/drm/manager_unit_test.go:292 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_backend_start_error_reaches_the_caller |  |
| engine/core/drm | TestManagerCapabilitiesOnFairPlayReady | Test | engine/core/drm/manager_unit_test.go:441 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::capabilities_follow_fairplay_and_logout_clears_them |  |
| engine/core/drm | TestManagerChallengeFieldClearedAfterLogin | Test | engine/core/drm/manager_unit_test.go:492 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_challenge_stays_only_while_the_state_is_challenging |  |
| engine/core/drm | TestManagerCrashTriggersRestart | Test | engine/core/drm/manager_unit_test.go:537 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_crash_restarts_the_backend_and_too_many_give_up |  |
| engine/core/drm | TestManagerDisableHiRes | Test | engine/core/drm/manager_unit_test.go:855 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::hi_res_can_be_switched_off_by_the_embedder |  |
| engine/core/drm | TestManagerErrNotAuthenticated | Test | engine/core/drm/manager_unit_test.go:877 | behaviour ported from the Go test into the named Rust test | ported | manager_tests::without_a_session_nothing_starts |  |
| engine/core/drm | TestManagerInitialStateWithSession | Test | engine/core/drm/manager_unit_test.go:198 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_initial_state_reflects_the_session_on_disk |  |
| engine/core/drm | TestManagerInitialStateWithoutSession | Test | engine/core/drm/manager_unit_test.go:220 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_initial_state_reflects_the_session_on_disk |  |
| engine/core/drm | TestManagerIntentionalStopNoCrash | Test | engine/core/drm/manager_unit_test.go:655 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::an_intentional_stop_is_not_a_crash |  |
| engine/core/drm | TestManagerLogoutResetsState | Test | engine/core/drm/manager_unit_test.go:366 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::logout_resets_the_state_and_removes_the_session |  |
| engine/core/drm | TestManagerMaxCrashRestarts | Test | engine/core/drm/manager_unit_test.go:588 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_crash_restarts_the_backend_and_too_many_give_up |  |
| engine/core/drm | TestManagerMergeEmitSession | Test | engine/core/drm/manager_unit_test.go:236 | TestManagerMergeEmitSession verifies that mergeAndEmit correctly propagates | ported | manager_tests::a_session_reuse_start_reports_the_session_valid |  |
| engine/core/drm | TestManagerStateStringIsTotal | Test | engine/core/drm/manager_fsm_test.go:9 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::every_state_has_a_name_and_zero_is_unknown |  |
| engine/core/drm | TestManagerStatusThreadSafety | Test | engine/core/drm/manager_unit_test.go:403 | TestManagerStatusThreadSafety hammers Status() and mergeAndEmit concurrently | ported | manager_tests::status_is_safe_to_read_while_events_merge |  |
| engine/core/drm | TestManifestStrictness | Test | engine/core/drm/identity_bundle_test.go:446 | recorded manifests with unknown fields, duplicates, wrong types, bad dates, base64, iterations and file tables | covered-by-another-test | tests::bundles_open_and_fail_exactly_as_they_do_in_go |  |
| engine/core/drm | TestMarkerWriteFailureChangesNothing | Test | engine/core/drm/logout_test.go:247 |  | ported | tests::a_failed_delete_keeps_the_request_and_a_failed_marker_write_changes_nothing |  |
| engine/core/drm | TestMergeClearsCapabilitiesWhenFairPlayFails | Test | engine/core/drm/merge_state_test.go:27 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::an_unrelated_update_keeps_a_waiting_challenge_and_a_failed_fairplay_clears_capabilities |  |
| engine/core/drm | TestMergeKeepsPendingChallengeAcrossUnrelatedUpdates | Test | engine/core/drm/merge_state_test.go:13 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::an_unrelated_update_keeps_a_waiting_challenge_and_a_failed_fairplay_clears_capabilities |  |
| engine/core/drm | TestNewInstallGetsItsOwnStableDeviceID | Test | engine/core/drm/deviceid_test.go:23 |  | ported | tests::a_new_install_gets_its_own_stable_device_id |  |
| engine/core/drm | TestNoStartDuringSignOut | Test | engine/core/drm/logout_test.go:577 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::nothing_starts_during_a_sign_out |  |
| engine/core/drm | TestNormalizeStorefrontID | Test | engine/core/drm/session_test.go:9 |  | ported | tests::storefront_ids_lose_their_platform_suffix |  |
| engine/core/drm | TestNoteWebSessionAfterShutdownDoesNothing | Test | engine/core/drm/web_session_test.go:156 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_web_session_after_shutdown_does_nothing |  |
| engine/core/drm | TestOnlyOneSignInAtATime | Test | engine/core/drm/login_hardening_test.go:81 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::only_one_sign_in_runs_at_a_time |  |
| engine/core/drm | TestParseStateFile | Test | engine/core/drm/manager_unit_test.go:689 | every state string maps to the same snapshot as in Go (recorded fixture) | covered-by-another-test | tests::state_strings_and_snapshots_agree_with_go |  |
| engine/core/drm | TestQuiesceGivesUpOnAStuckCall | Test | engine/core/drm/adamplay_backend_inflight_test.go:54 |  | ported | adamplay::tests::stop_gives_up_on_a_stuck_call |  |
| engine/core/drm | TestQuiesceWaitsForInFlightCalls | Test | engine/core/drm/adamplay_backend_inflight_test.go:12 | Stop must not tear the C library down under a call that is still inside it, and must | ported | adamplay::tests::stop_waits_for_calls_still_inside_the_library |  |
| engine/core/drm | TestReadMusicToken_NoCache | Test | engine/core/drm/session_test.go:45 | every recorded operation sequence reads the token fresh from the file or the web session | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory |  |
| engine/core/drm | TestRustBundlesOpen | Test | engine/core/drm/compat_bundle_test.go:398 | Go opens the bundles the Rust test wrote | covered-by-another-test | tests::bundles_written_here_open_here_and_in_go |  |
| engine/core/drm | TestSecondSignOutWaitsAndRunsItsOwnScope | Test | engine/core/drm/logout_test.go:450 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_second_sign_out_waits_and_runs_its_own_scope |  |
| engine/core/drm | TestServeCBCSKeyOpenFailureEndsSession | Test | engine/core/drm/cbcs_serve_test.go:80 |  | ported | cbcs_serve_tests::a_key_that_will_not_open_ends_the_session_with_that_error |  |
| engine/core/drm | TestServeCBCSKeySwitchKeepsConnection | Test | engine/core/drm/cbcs_serve_test.go:36 | A zero size switches keys on the SAME connection (wrapper main.c handle()); | ported | cbcs_serve_tests::a_key_switch_over_a_real_pipe_and_the_client_closing |  |
| engine/core/drm | TestSessionLock_EmptyDirIsNoop | Test | engine/core/drm/sessionlock_test.go:33 |  | ported | tests::only_one_engine_holds_the_session_lock |  |
| engine/core/drm | TestSessionLock_Exclusive | Test | engine/core/drm/sessionlock_test.go:5 |  | ported | tests::only_one_engine_holds_the_session_lock |  |
| engine/core/drm | TestSessionManagerClearResetsLastSuccess | Test | engine/core/drm/manager_unit_test.go:800 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_session_manager_validity_follows_has_session_and_recorded_successes |  |
| engine/core/drm | TestSessionManagerHasSession | Test | engine/core/drm/manager_unit_test.go:734 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_session_manager_validity_follows_has_session_and_recorded_successes |  |
| engine/core/drm | TestSessionManagerRecordSuccess | Test | engine/core/drm/manager_unit_test.go:770 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_session_manager_validity_follows_has_session_and_recorded_successes |  |
| engine/core/drm | TestSetupErrors | Test | engine/core/drm/login_hardening_test.go:24 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::setup_errors_are_recognised_by_their_message |  |
| engine/core/drm | TestSeveralRequestsMergeIntoOnePass | Test | engine/core/drm/logout_test.go:219 | recorded directories with several requests merge to the strongest scope in one pass | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory |  |
| engine/core/drm | TestShutdownIsAbsorbing | Test | engine/core/drm/manager_fsm_test.go:34 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::shutdown_is_absorbing |  |
| engine/core/drm | TestShutdownWhileSignedInKeepsTheSessionAndFreesTheLock | Test | engine/core/drm/shutdown_signedin_test.go:30 | A signed-in profile must come through a normal shutdown untouched (the next start reuses it), with no | ported | manager_tests::a_shutdown_while_signed_in_keeps_the_session_and_frees_the_lock |  |
| engine/core/drm | TestSignInPauseAfterRepeatedRejections | Test | engine/core/drm/login_hardening_test.go:126 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::classification_of_outages_and_the_pause_after_rejections |  |
| engine/core/drm | TestSignOutKeepsDeviceIdentity | Test | engine/core/drm/logout_test.go:131 | recorded clears keep the device identity files | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory |  |
| engine/core/drm | TestSignOutStillBehavesAsBefore | Test | engine/core/drm/identity_change_test.go:230 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_closed_manager_refuses_a_change_and_plain_sign_outs_pass_through_unchanged |  |
| engine/core/drm | TestStaleMarkerIsConsumedBeforeSignIn | Test | engine/core/drm/logout_test.go:360 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_stale_marker_is_consumed_before_a_sign_in_and_the_new_session_survives |  |
| engine/core/drm | TestStateStringsOnlyReportSignedInOnceFairPlayIsUp | Test | engine/core/drm/wrong_password_flow_test.go:66 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::state_strings_only_report_signed_in_once_fairplay_is_up |  |
| engine/core/drm | TestStateVocabulariesDoNotOverlap | Test | engine/core/drm/state_vocab_test.go:7 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_state_vocabularies_do_not_overlap |  |
| engine/core/drm | TestStrictZipLimitsOnTheirOwn | Test | engine/core/drm/identity_bundle_test.go:571 | recorded zips at and past every size limit | covered-by-another-test | tests::bundles_open_and_fail_exactly_as_they_do_in_go |  |
| engine/core/drm | TestStuckSignInTakesTheRestartPath | Test | engine/core/drm/logout_test.go:327 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_stuck_sign_in_takes_the_restart_path |  |
| engine/core/drm | TestVerificationDigits | Test | engine/core/drm/login_hardening_test.go:9 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::verification_codes_keep_only_their_digits |  |
| engine/core/drm | TestWebSessionDoesNotAnswerForAQueuedSignIn | Test | engine/core/drm/login_hardening_test.go:187 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_web_token_does_not_answer_for_a_running_or_queued_sign_in |  |
| engine/core/drm | TestWebSessionDoesNotAnswerForARunningSignIn | Test | engine/core/drm/login_hardening_test.go:64 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::the_web_token_does_not_answer_for_a_running_or_queued_sign_in |  |
| engine/core/drm | TestWebTokenIsReadButIsNotASession | Test | engine/core/drm/web_session_test.go:13 | recorded directories with a web session and no session-ready marker read the token and report no session | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory |  |
| engine/core/drm | TestWebTokenStartsTheBackendOnlyWhenSignedIn | Test | engine/core/drm/web_session_test.go:128 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_web_token_starts_the_backend_only_when_signed_in |  |
| engine/core/drm | TestWriteDurableLeavesNoTemp | Test | engine/core/drm/logout_test.go:234 | no recorded directory ends with a .tmp left by a marker write | covered-by-another-test | tests::session_state_and_sign_out_agree_with_go_on_every_directory |  |
| engine/core/drm | TestWrongPasswordDialogNeverReportsSignedIn | Test | engine/core/drm/wrong_password_flow_test.go:14 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_wrong_password_dialog_never_reports_signed_in |  |
| engine/core/drm | TestWrongVerificationCodeIsNotAWrongPassword | Test | engine/core/drm/auth_test.go:112 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | manager_tests::a_wrong_verification_code_is_not_a_wrong_password |  |
| engine/core/e2e | TestE2E_LargePayload | Test | engine/core/e2e/e2e_test.go:130 |  | open |  |  |
| engine/core/e2e | TestE2E_MVSession | Test | engine/core/e2e/e2e_test.go:93 |  | open |  |  |
| engine/core/e2e | TestE2E_SongSession | Test | engine/core/e2e/e2e_test.go:81 |  | open |  |  |
| engine/core/e2e | TestE2E_TwoSessionsConcurrent | Test | engine/core/e2e/e2e_test.go:110 |  | open |  |  |
| engine/core/e2e | TestIntegration_AAC | Test | engine/core/e2e/integration_test.go:195 | TestIntegration_AAC streams an AAC track through the engine (CTR/Widevine path). | open |  |  |
| engine/core/e2e | TestIntegration_ALAC | Test | engine/core/e2e/integration_test.go:157 | TestIntegration_ALAC streams an ALAC track through the engine and records | open |  |  |
| engine/core/e2e | TestIntegration_Atmos | Test | engine/core/e2e/integration_test.go:229 | TestIntegration_Atmos streams an Atmos track (if AM_TEST_ATMOS_ID is set). | open |  |  |
| engine/core/e2e | TestIntegration_CancelMidStream | Test | engine/core/e2e/integration_test.go:333 | TestIntegration_CancelMidStream verifies that cancelling the context | open |  |  |
| engine/core/e2e | TestIntegration_ConcurrentSessions | Test | engine/core/e2e/integration_test.go:268 | TestIntegration_ConcurrentSessions opens N sessions simultaneously and | open |  |  |
| engine/core/e2e | TestIntegration_MV4K | Test | engine/core/e2e/mv_4k_integration_test.go:90 |  | open |  |  |
| engine/core/export | FuzzRenderTemplateContainment | Fuzz | engine/core/export/template_fuzz_test.go:13 | FuzzRenderTemplateContainment: catalog metadata must never move the default | open |  |  |
| engine/core/export | TestArtworkDownloadIsBoundedAndCancellable | Test | engine/core/export/hardening_test.go:65 |  | open |  |  |
| engine/core/export | TestArtworkURLSubstitutesSizeAndDefaults | Test | engine/core/export/coverage_test.go:195 |  | open |  |  |
| engine/core/export | TestArtworkURL_DefaultSize | Test | engine/core/export/export_test.go:271 |  | open |  |  |
| engine/core/export | TestArtworkURL_SubstitutesWidthAndHeight | Test | engine/core/export/export_test.go:261 |  | open |  |  |
| engine/core/export | TestBitrateEstimateOrdering | Test | engine/core/export/coverage_test.go:130 |  | open |  |  |
| engine/core/export | TestCanTransitionTable | Test | engine/core/export/job_fsm_test.go:12 |  | open |  |  |
| engine/core/export | TestCheckToolExecutable | Test | engine/core/export/template_fuzz_test.go:62 |  | open |  |  |
| engine/core/export | TestConcurrentCancelAndRetryOfAFailedJob | Test | engine/core/export/coverage_test.go:243 |  | open |  |  |
| engine/core/export | TestController_CustomFloor | Test | engine/core/export/throttle_test.go:253 |  | open |  |  |
| engine/core/export | TestController_FloorClamp | Test | engine/core/export/throttle_test.go:139 |  | open |  |  |
| engine/core/export | TestController_FreshBaselineAfterIdle | Test | engine/core/export/throttle_test.go:199 | Throughput is per interval: a fast burst before playback went idle must | open |  |  |
| engine/core/export | TestController_NonPositiveNeedNeverIncreases | Test | engine/core/export/throttle_test.go:176 | Defensive: without a threshold the controller must never grow. | open |  |  |
| engine/core/export | TestController_StartStopRace | Test | engine/core/export/throttle_test.go:221 |  | open |  |  |
| engine/core/export | TestController_StartThenAIMD | Test | engine/core/export/throttle_test.go:89 |  | open |  |  |
| engine/core/export | TestController_StartThrottlesImmediately | Test | engine/core/export/throttle_test.go:241 |  | open |  |  |
| engine/core/export | TestController_UnlimitedWithoutPlayback | Test | engine/core/export/throttle_test.go:75 |  | open |  |  |
| engine/core/export | TestController_ZeroByteIntervalDecreases | Test | engine/core/export/throttle_test.go:163 | Playback active but idle for an interval (0 bytes) is no evidence of | open |  |  |
| engine/core/export | TestConvertFLACFallsBackToM4AWhenFFmpegFails | Test | engine/core/export/coverage_test.go:622 |  | open |  |  |
| engine/core/export | TestConvertFLACThroughVLCThenTag | Test | engine/core/export/coverage_test.go:638 |  | open |  |  |
| engine/core/export | TestConvertFLACWithFFmpegOnly | Test | engine/core/export/coverage_test.go:599 |  | open |  |  |
| engine/core/export | TestCopyFileFailureLeavesDestinationIntact | Test | engine/core/export/move_test.go:82 |  | open |  |  |
| engine/core/export | TestCopyFileKeepsTheDestinationOnFailure | Test | engine/core/export/coverage_test.go:297 |  | open |  |  |
| engine/core/export | TestCopyIntoNewClaimsTheNameOnce | Test | engine/core/export/coverage_test.go:323 |  | open |  |  |
| engine/core/export | TestCopyIntoNewNeverReplaces | Test | engine/core/export/lifecycle_test.go:127 | The copy fallback (no atomic rename on this filesystem) claims the name too. | open |  | hint: build: !windows |
| engine/core/export | TestDefaultOutputDirHonoursXDGThenHome | Test | engine/core/export/coverage_test.go:172 |  | open |  |  |
| engine/core/export | TestDeriveCodecExt | Test | engine/core/export/coverage_test.go:87 |  | open |  |  |
| engine/core/export | TestDeriveQuality | Test | engine/core/export/coverage_test.go:108 |  | open |  |  |
| engine/core/export | TestDeriveQualityFollowsTheRequestedTier | Test | engine/core/export/quality_test.go:5 |  | open |  |  |
| engine/core/export | TestDownloadArtworkBytesAndPictureTypes | Test | engine/core/export/coverage_test.go:502 |  | open |  |  |
| engine/core/export | TestDownloadArtworkErrorsStopQuickly | Test | engine/core/export/coverage_test.go:519 |  | open |  |  |
| engine/core/export | TestDownloadArtworkToTemp | Test | engine/core/export/coverage_test.go:543 |  | open |  |  |
| engine/core/export | TestEmitSetOutputAndSnapshots | Test | engine/core/export/coverage_test.go:206 |  | open |  |  |
| engine/core/export | TestEnqueueRefusesOutputDirOutsideRoots | Test | engine/core/export/hardening_test.go:46 |  | open |  |  |
| engine/core/export | TestExecuteExpandsACollection | Test | engine/core/export/api_hooks_test.go:642 |  | open |  |  |
| engine/core/export | TestExecuteExportsALyricsSidecarForASong | Test | engine/core/export/api_hooks_test.go:482 |  | open |  |  |
| engine/core/export | TestExecuteExportsAMusicVideo | Test | engine/core/export/api_hooks_test.go:497 |  | open |  |  |
| engine/core/export | TestExecuteExportsASong | Test | engine/core/export/api_hooks_test.go:455 |  | open |  |  |
| engine/core/export | TestExecuteFailures | Test | engine/core/export/api_hooks_test.go:543 |  | open |  |  |
| engine/core/export | TestExecuteMusicVideoWithLyricsEmbedsAndWritesASidecar | Test | engine/core/export/api_hooks_test.go:522 |  | open |  |  |
| engine/core/export | TestExecuteRecoversFromAPanic | Test | engine/core/export/api_hooks_test.go:660 |  | open |  |  |
| engine/core/export | TestExecuteSkipsAnExistingFileWithTheSkipPolicy | Test | engine/core/export/api_hooks_test.go:620 |  | open |  |  |
| engine/core/export | TestExpandCollectionCatalogPlaylist | Test | engine/core/export/api_hooks_test.go:245 |  | open |  |  |
| engine/core/export | TestExpandCollectionCatalogPlaylistFailures | Test | engine/core/export/api_hooks_test.go:262 |  | open |  |  |
| engine/core/export | TestExpandCollectionIgnoresNonPlaylists | Test | engine/core/export/coverage_test.go:858 |  | open |  |  |
| engine/core/export | TestExpandCollectionLibraryPlaylist | Test | engine/core/export/api_hooks_test.go:191 |  | open |  |  |
| engine/core/export | TestExpandCollectionLibraryPlaylistFailures | Test | engine/core/export/api_hooks_test.go:222 |  | open |  |  |
| engine/core/export | TestExportAudioQualifier | Test | engine/core/export/reuse_test.go:146 |  | open |  |  |
| engine/core/export | TestFFmpegEncoders | Test | engine/core/export/ffmpeg_probe_test.go:36 |  | open |  |  |
| engine/core/export | TestFFmpegVersion | Test | engine/core/export/ffmpeg_probe_test.go:23 |  | open |  |  |
| engine/core/export | TestFetchArtworkURLRejectsOversizedBodies | Test | engine/core/export/coverage_test.go:536 |  | open |  |  |
| engine/core/export | TestFetchMVLyricsFormatsAndEmbeds | Test | engine/core/export/api_hooks_test.go:301 |  | open |  |  |
| engine/core/export | TestFetchMVLyricsTolerates | Test | engine/core/export/api_hooks_test.go:327 |  | open |  |  |
| engine/core/export | TestFetchMVLyricsWithoutLyricsReturnsEmpty | Test | engine/core/export/coverage_test.go:871 |  | open |  |  |
| engine/core/export | TestFetchSongAttrsOrExpandAlbum | Test | engine/core/export/api_hooks_test.go:147 |  | open |  |  |
| engine/core/export | TestFetchSongAttrsOrExpandNotFound | Test | engine/core/export/api_hooks_test.go:174 |  | open |  |  |
| engine/core/export | TestFetchSongAttrsOrExpandSong | Test | engine/core/export/api_hooks_test.go:134 |  | open |  |  |
| engine/core/export | TestFetchVideoAttrs | Test | engine/core/export/api_hooks_test.go:104 |  | open |  |  |
| engine/core/export | TestFetchVideoAttrsFailures | Test | engine/core/export/api_hooks_test.go:121 |  | open |  |  |
| engine/core/export | TestFormatNumberOnlyAcceptsZeroPadding | Test | engine/core/export/hardening_test.go:54 |  | open |  |  |
| engine/core/export | TestIntegration_ExportCurrentTrackFromPlaybackTail | Test | engine/core/export/integration_test.go:148 | Acceptance gate: export of the track that is playing rides playback's tail, | open |  |  |
| engine/core/export | TestIntegration_ExportOtherTrackUsesPrivateSession | Test | engine/core/export/integration_test.go:214 | Private-session path: exporting a different track opens its own private | open |  |  |
| engine/core/export | TestIntegration_NetworkExportThrottledDuringPlayback | Test | engine/core/export/integration_test.go:272 | The export's network stream is actually throttled while playback streams: | open |  |  |
| engine/core/export | TestLookFFmpegAndFindVLC | Test | engine/core/export/coverage_test.go:348 |  | open |  |  |
| engine/core/export | TestMoreRootsExtendConfinement | Test | engine/core/export/hardening_test.go:114 |  | open |  |  |
| engine/core/export | TestMoveFileAndCopyFile | Test | engine/core/export/coverage_test.go:284 |  | open |  |  |
| engine/core/export | TestMoveNoClobber_NewFile | Test | engine/core/export/move_test.go:72 |  | open |  |  |
| engine/core/export | TestMoveNoClobber_OverwriteReplaces | Test | engine/core/export/move_test.go:60 |  | open |  |  |
| engine/core/export | TestMoveNoClobber_RenameGivesUpAfterTheAttemptBound | Test | engine/core/export/move_test.go:96 |  | open |  |  |
| engine/core/export | TestMoveNoClobber_RenamePicksFreeName | Test | engine/core/export/move_test.go:43 |  | open |  |  |
| engine/core/export | TestMoveNoClobber_SkipKeepsExisting | Test | engine/core/export/move_test.go:27 |  | open |  |  |
| engine/core/export | TestMoveNoReplaceNeverReplaces | Test | engine/core/export/lifecycle_test.go:102 |  | open |  | hint: build: !windows |
| engine/core/export | TestNormalizeOutputDirIsAlwaysAbsolute | Test | engine/core/export/hardening_test.go:99 |  | open |  |  |
| engine/core/export | TestNotFoundErr | Test | engine/core/export/coverage_test.go:143 |  | open |  |  |
| engine/core/export | TestOutputRootsConfineExports | Test | engine/core/export/hardening_test.go:14 |  | open |  |  |
| engine/core/export | TestOverwritePolicy_NonExistent | Test | engine/core/export/export_test.go:170 |  | open |  |  |
| engine/core/export | TestOverwritePolicy_OverwriteExisting | Test | engine/core/export/export_test.go:196 |  | open |  |  |
| engine/core/export | TestOverwritePolicy_RenameExisting | Test | engine/core/export/export_test.go:214 |  | open |  |  |
| engine/core/export | TestOverwritePolicy_SkipExisting | Test | engine/core/export/export_test.go:181 |  | open |  |  |
| engine/core/export | TestPostProcessCancelledLeavesNothingBehind | Test | engine/core/export/coverage_test.go:761 |  | open |  |  |
| engine/core/export | TestPostProcessConvertsToFLAC | Test | engine/core/export/coverage_test.go:826 |  | open |  |  |
| engine/core/export | TestPostProcessMoveFailureFailsTheJob | Test | engine/core/export/coverage_test.go:791 |  | open |  |  |
| engine/core/export | TestPostProcessMovesTheFileAndFinishesTheJob | Test | engine/core/export/coverage_test.go:705 |  | open |  |  |
| engine/core/export | TestPostProcessOverwritePolicies | Test | engine/core/export/coverage_test.go:724 |  | open |  |  |
| engine/core/export | TestPostProcessRefusesAFolderOutsideTheAllowedRoots | Test | engine/core/export/coverage_test.go:776 |  | open |  |  |
| engine/core/export | TestPostProcessSkipsLyricsWhenTheTrackHasNone | Test | engine/core/export/coverage_test.go:806 |  | open |  |  |
| engine/core/export | TestPostProcessWritesALyricsSidecar | Test | engine/core/export/api_hooks_test.go:347 |  | open |  |  |
| engine/core/export | TestProbeFFmpegRefusesWhatExportsRefuse | Test | engine/core/export/ffmpeg_probe_test.go:92 |  | open |  |  |
| engine/core/export | TestProbeFFmpegReportsABrokenBinary | Test | engine/core/export/ffmpeg_probe_test.go:81 |  | open |  |  |
| engine/core/export | TestProbeFFmpegRunsTheBinary | Test | engine/core/export/ffmpeg_probe_test.go:64 |  | open |  |  |
| engine/core/export | TestQueue_CancelBetweenPopAndExecute | Test | engine/core/export/queue_test.go:155 | Cancel after the worker popped the job but before it executes: the queue no | open |  |  |
| engine/core/export | TestQueue_CancelQueuedRemovesImmediately | Test | engine/core/export/queue_test.go:125 |  | open |  |  |
| engine/core/export | TestQueue_CredentialsNotRetainedAndRetryUsesFresh | Test | engine/core/export/queue_test.go:210 |  | open |  |  |
| engine/core/export | TestQueue_PriorityOrderFIFOTies | Test | engine/core/export/queue_test.go:65 |  | open |  |  |
| engine/core/export | TestQueue_QueueIndexAndPrioritize | Test | engine/core/export/queue_test.go:89 |  | open |  |  |
| engine/core/export | TestQueue_RetryKeepsPriority | Test | engine/core/export/queue_test.go:192 |  | open |  |  |
| engine/core/export | TestRandomEventSequencesOnlyFollowTheRelation | Test | engine/core/export/job_fsm_test.go:65 | Whatever order racing goroutines call advance/fail in, the phase sequence a job passes through must be | open |  |  |
| engine/core/export | TestRenderTemplate_AlbumArtistFallback | Test | engine/core/export/export_test.go:70 |  | open |  |  |
| engine/core/export | TestRenderTemplate_AllVariables | Test | engine/core/export/export_test.go:38 |  | open |  |  |
| engine/core/export | TestRenderTemplate_AppendsExtWhenTitleContainsDot | Test | engine/core/export/template_test.go:8 |  | open |  |  |
| engine/core/export | TestRenderTemplate_DefaultTemplate | Test | engine/core/export/export_test.go:25 |  | open |  |  |
| engine/core/export | TestRenderTemplate_ExtAlreadyPresent | Test | engine/core/export/export_test.go:90 |  | open |  |  |
| engine/core/export | TestRenderTemplate_UnicodeArtist | Test | engine/core/export/export_test.go:156 |  | open |  |  |
| engine/core/export | TestRenderTemplate_UnknownVariable | Test | engine/core/export/export_test.go:80 |  | open |  |  |
| engine/core/export | TestReuse_CacheHitSkipsNetwork | Test | engine/core/export/reuse_test.go:168 |  | open |  |  |
| engine/core/export | TestReuse_CancelWhileTailBlocked | Test | engine/core/export/reuse_test.go:277 | A job cancelled while blocked on a stalled tail must return promptly and | open |  |  |
| engine/core/export | TestReuse_NilCacheUsesNetwork | Test | engine/core/export/reuse_test.go:240 |  | open |  |  |
| engine/core/export | TestReuse_TailFailureFallsBackCleanly | Test | engine/core/export/reuse_test.go:217 | A failed tail must not leave its partial bytes in front of the network copy. | open |  |  |
| engine/core/export | TestReuse_TailHitSkipsNetwork | Test | engine/core/export/reuse_test.go:195 |  | open |  |  |
| engine/core/export | TestReuse_VideoNeverConsultsAudioCache | Test | engine/core/export/reuse_test.go:256 |  | open |  |  |
| engine/core/export | TestRunFFmpegBuildsTheCommandAndReportsFailure | Test | engine/core/export/coverage_test.go:379 |  | open |  |  |
| engine/core/export | TestRunVLCToFLACEscapesTheDestination | Test | engine/core/export/coverage_test.go:465 |  | open |  |  |
| engine/core/export | TestSanitizeMetaReplacesLineBreaksAndNul | Test | engine/core/export/coverage_test.go:78 |  | open |  |  |
| engine/core/export | TestSanitizePathComponent_ForbiddenChars | Test | engine/core/export/export_test.go:103 |  | open |  |  |
| engine/core/export | TestSanitizePathComponent_SafeCharsUnchanged | Test | engine/core/export/export_test.go:127 |  | open |  |  |
| engine/core/export | TestSanitizePathComponent_Unicode | Test | engine/core/export/export_test.go:138 |  | open |  |  |
| engine/core/export | TestSlugify | Test | engine/core/export/coverage_test.go:154 |  | open |  |  |
| engine/core/export | TestSnapshot_LimitBps | Test | engine/core/export/throttle_test.go:333 |  | open |  |  |
| engine/core/export | TestStopCancelsRunningJob | Test | engine/core/export/queue_test.go:239 |  | open |  |  |
| engine/core/export | TestStopJoinsRunningWorkAndItsTool | Test | engine/core/export/lifecycle_test.go:65 | Stop cancels running work, which ends its tool, and waits for the work to finish. | open |  | hint: build: !windows |
| engine/core/export | TestStreamVideoAudioFailures | Test | engine/core/export/api_hooks_test.go:673 |  | open |  |  |
| engine/core/export | TestTagFLACMuxAndSubtitleCommands | Test | engine/core/export/coverage_test.go:417 |  | open |  |  |
| engine/core/export | TestTagFileRejectsANonMP4 | Test | engine/core/export/coverage_test.go:569 |  | open |  |  |
| engine/core/export | TestTerminalStatesAreAbsorbing | Test | engine/core/export/job_fsm_test.go:36 |  | open |  |  |
| engine/core/export | TestThrottledWriter_Chunks | Test | engine/core/export/throttle_test.go:270 |  | open |  |  |
| engine/core/export | TestThrottledWriter_ContextCancel | Test | engine/core/export/throttle_test.go:310 |  | open |  |  |
| engine/core/export | TestThrottledWriter_RealLimiterPaces | Test | engine/core/export/throttle_test.go:322 | End to end against a real limiter: a finite limit actually slows writes. | open |  |  |
| engine/core/export | TestThrottledWriter_ShortWrite | Test | engine/core/export/throttle_test.go:298 |  | open |  |  |
| engine/core/export | TestToolCommandKillsAToolIgnoringTerm | Test | engine/core/export/lifecycle_test.go:45 | A tool that ignores SIGTERM is killed after the grace period. | open |  | hint: build: !windows |
| engine/core/export | TestToolCommandStopsOnCancel | Test | engine/core/export/lifecycle_test.go:29 | A cancelled job ends its tool at once (SIGTERM). | open |  | hint: build: !windows |
| engine/core/export | TestToolTrustRejectsGroupWritableDir | Test | engine/core/export/lifecycle_test.go:144 |  | open |  | hint: build: !windows |
| engine/core/export | TestValidToolPath | Test | engine/core/export/template_fuzz_test.go:43 |  | open |  |  |
| engine/core/export | TestValidToolPathWindowsForms | Test | engine/core/export/template_fuzz_test.go:28 | On Windows a path with '/' is as much a path as one with '\\', and a drive letter makes it absolute. | open |  |  |
| engine/core/export | TestWindowsSafeName | Test | engine/core/export/template_test.go:21 |  | open |  |  |
| engine/core/export | TestYearFromDate | Test | engine/core/export/export_test.go:238 |  | open |  |  |
| engine/core/fairplay | TestAutoInvalidateOnDecryptFailure_Contract | Test | engine/core/fairplay/license_cache_test.go:33 | TestAutoInvalidateOnDecryptFailure_Contract documents the expected behaviour: | ported | license_tests::the_fairplay_decryptor_passes_clear_fragments_and_reports_garbage_evicting_the_key |  |
| engine/core/fairplay | TestCBCSIgnoresTagsAfterFirstContentKey | Test | engine/core/fairplay/cbcs_pipeline_test.go:310 | the late-content-key case: later tags never reach the service | covered-by-another-test | cbcs_tests::streams_decrypt_and_seek_byte_for_byte_like_go |  |
| engine/core/fairplay | TestCBCSPipelineDecryptsPrefetchAndContentKeys | Test | engine/core/fairplay/cbcs_pipeline_test.go:262 | full stream through the prefetch and content keys: output bytes and keys opened equal Go's | covered-by-another-test | cbcs_tests::streams_decrypt_and_seek_byte_for_byte_like_go |  |
| engine/core/fairplay | TestCBCSSeekStartsMidTrackWithTheContentKey | Test | engine/core/fairplay/cbcs_pipeline_test.go:283 | seek cases: output bytes, actual start and keys opened equal Go's | covered-by-another-test | cbcs_tests::streams_decrypt_and_seek_byte_for_byte_like_go |  |
| engine/core/fairplay | TestCBCSSourceFromPastEnd | Test | engine/core/fairplay/cbcs_keys_test.go:98 |  | ported | cbcs_tests::a_seek_past_the_end_lands_on_the_last_segment |  |
| engine/core/fairplay | TestCBCSSource_CancelBeforeFirstAttempt | Test | engine/core/fairplay/cbcs_test.go:230 | TestCBCSSource_CancelBeforeFirstAttempt verifies that a pre-cancelled context | ported | cbcs_tests::a_context_cancelled_before_the_first_attempt_ends_at_once |  |
| engine/core/fairplay | TestCBCSSource_CancelDuringRetryBackoff | Test | engine/core/fairplay/cbcs_test.go:195 | TestCBCSSource_CancelDuringRetryBackoff verifies that cancelling the context | ported | cbcs_tests::cancelling_during_the_backoff_returns_promptly |  |
| engine/core/fairplay | TestCBCSSource_HTTP404IsError | Test | engine/core/fairplay/cbcs_test.go:260 | TestCBCSSource_HTTP404IsError verifies that a 404 response is treated as a | ported | cbcs_tests::a_404_is_an_error_that_says_so |  |
| engine/core/fairplay | TestCBCSSource_RetryOnHTTPFailure | Test | engine/core/fairplay/cbcs_test.go:169 | TestCBCSSource_RetryOnHTTPFailure verifies that Stream retries up to 3 times | ported | cbcs_tests::a_failing_download_is_attempted_exactly_three_times |  |
| engine/core/fairplay | TestCBCSUnknownKeyFailsInsteadOfEmittingCiphertext | Test | engine/core/fairplay/cbcs_pipeline_test.go:328 | the unknown-key case fails with the same output prefix | covered-by-another-test | cbcs_tests::streams_decrypt_and_seek_byte_for_byte_like_go |  |
| engine/core/fairplay | TestCompatCBCSWrite | Test | engine/core/fairplay/compat_test.go:214 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | cbcs_tests::fragments_patch_the_way_go_patches_them,cbcs_tests::the_moov_duration_is_patched_the_way_go_patches_it,cbcs_tests::streams_decrypt_and_seek_byte_for_byte_like_go |  |
| engine/core/fairplay | TestDecryptStage_Integration | Test | engine/core/fairplay/fairplay_test.go:72 | behaviour ported from the Go test into the named Rust test | ported | license_tests::the_decrypt_stage_calls_the_decryptor_with_the_stages_reader_and_writer |  |
| engine/core/fairplay | TestDecryptorErrorPropagation | Test | engine/core/fairplay/license_cache_test.go:45 | TestDecryptorErrorPropagation checks that io.Reader error plumbing does not | ported | license_tests::an_error_closing_a_pipe_reaches_the_reader |  |
| engine/core/fairplay | TestEffectiveKeyURI | Test | engine/core/fairplay/cbcs_keys_test.go:11 |  | ported | cbcs_tests::effective_key_uri_is_the_last_declared_key |  |
| engine/core/fairplay | TestFairplayDecryptorPassesClearFragmentsAndReportsGarbage | Test | engine/core/fairplay/license_wrappers_test.go:111 | behaviour ported from the Go test into the named Rust test | ported | license_tests::the_fairplay_decryptor_passes_clear_fragments_and_reports_garbage_evicting_the_key |  |
| engine/core/fairplay | TestHLSMVVideoDirectSeekNeedsAnInitSegment | Test | engine/core/fairplay/license_wrappers_test.go:193 | behaviour ported from the Go test into the named Rust test | ported | license_tests::a_direct_seek_needs_an_init_segment_and_a_segment_to_land_in |  |
| engine/core/fairplay | TestHLSMVVideoSourceStreamsSeeksAndTimes | Test | engine/core/fairplay/license_wrappers_test.go:166 | behaviour ported from the Go test into the named Rust test | ported | license_tests::the_mv_video_source_streams_seeks_exactly_and_reports_segment_times |  |
| engine/core/fairplay | TestHLSSeekableSourceStreamsInOrderAndSeeks | Test | engine/core/fairplay/license_wrappers_test.go:142 | behaviour ported from the Go test into the named Rust test | ported | license_tests::the_seekable_source_streams_in_order_and_seeks |  |
| engine/core/fairplay | TestInvalidateKey_ClearsAndIsIdempotent | Test | engine/core/fairplay/license_cache_test.go:14 | TestInvalidateKey_ClearsAndIsIdempotent verifies the public InvalidateKey contract: | ported | license_tests::invalidating_a_key_clears_it_and_is_idempotent |  |
| engine/core/fairplay | TestLicenseProviderWrapsAcquisitionFailures | Test | engine/core/fairplay/license_wrappers_test.go:216 | behaviour ported from the Go test into the named Rust test | ported | license_tests::a_failed_licence_is_wrapped_and_returns_no_decryptor |  |
| engine/core/fairplay | TestLicenseRequest_Fields | Test | engine/core/fairplay/fairplay_test.go:24 | behaviour ported from the Go test into the named Rust test | ported | license_tests::the_provider_constructor_returns_a_provider_and_the_request_has_its_five_fields |  |
| engine/core/fairplay | TestNew_ReturnsProvider | Test | engine/core/fairplay/fairplay_test.go:17 | behaviour ported from the Go test into the named Rust test | ported | license_tests::the_provider_constructor_returns_a_provider_and_the_request_has_its_five_fields |  |
| engine/core/fairplay | TestPassthroughDecryptorKeepsEveryFragment | Test | engine/core/fairplay/license_wrappers_test.go:98 | behaviour ported from the Go test into the named Rust test | ported | license_tests::the_passthrough_decryptor_keeps_every_fragment |  |
| engine/core/fairplay | TestPatchAlacFragmentNormalisesTrackAndSequence | Test | engine/core/fairplay/cbcs_patch_test.go:79 | tfhd track and sample description index and mfhd sequence: bytes equal Go's | covered-by-another-test | cbcs_tests::fragments_patch_the_way_go_patches_them |  |
| engine/core/fairplay | TestPatchAlacFragmentShiftsDataOffsetsWhenTfdtGrows | Test | engine/core/fairplay/cbcs_patch_test.go:59 | tfdt v0 to v1 growth: patched bytes equal Go's | covered-by-another-test | cbcs_tests::fragments_patch_the_way_go_patches_them |  |
| engine/core/fairplay | TestPatchAlacFragmentSumsEveryTrun | Test | engine/core/fairplay/cbcs_patch_test.go:41 | 400 recorded fragments incl. 11-run moofs: next decode time and bytes equal Go's | covered-by-another-test | cbcs_tests::fragments_patch_the_way_go_patches_them |  |
| engine/core/fairplay | TestPatchAlacFragmentWithoutMoofIsANoOp | Test | engine/core/fairplay/cbcs_patch_test.go:91 |  | ported | cbcs_tests::patching_a_fragment_without_a_moof_changes_nothing |  |
| engine/core/fairplay | TestPatchMoovDuration | Test | engine/core/fairplay/cbcs_patch_test.go:100 | 60 recorded init segments: patched bytes equal Go's | covered-by-another-test | cbcs_tests::the_moov_duration_is_patched_the_way_go_patches_it |  |
| engine/core/fairplay | TestRefreshIfNeeded_IdleKeepsInProcessPipe | Test | engine/core/fairplay/drmconn_test.go:46 |  | ported | cbcs_tests::an_idle_in_process_pipe_is_kept |  |
| engine/core/fairplay | TestRefreshIfNeeded_IdleReconnectsSocketDialers | Test | engine/core/fairplay/drmconn_test.go:39 |  | ported | cbcs_tests::an_idle_socket_connection_is_reconnected |  |
| engine/core/fairplay | TestSendFragKeyArmsEachConnectionAfresh | Test | engine/core/fairplay/cbcs_keys_test.go:107 | The armed key belongs to one connection: a second run of the same source must handshake again. | ported | cbcs_tests::each_connection_is_armed_afresh |  |
| engine/core/fairplay | TestSendFragKeyStartsWithFragmentZeroKey | Test | engine/core/fairplay/cbcs_keys_test.go:49 |  | ported | cbcs_tests::fragment_zero_sends_its_key_and_the_next_switches_away_from_the_sentinel |  |
| engine/core/fairplay | TestSendKeyHandshakeBytes | Test | engine/core/fairplay/cbcs_keys_test.go:28 | A handshake on a fresh connection starts with the adamID length byte — | ported | cbcs_tests::a_handshake_is_the_wrappers_header_and_never_a_switch |  |
| engine/core/fairplay | TestShouldEvictKey | Test | engine/core/fairplay/evict_test.go:11 | behaviour ported from the Go test into the named Rust test | ported | license_tests::a_key_is_evicted_only_for_an_error_from_decrypting |  |
| engine/core/fairplay | TestShouldEvictKeyOnlyForDecryptFailures | Test | engine/core/fairplay/license_wrappers_test.go:43 | behaviour ported from the Go test into the named Rust test | ported | license_tests::a_key_is_evicted_only_for_an_error_from_decrypting |  |
| engine/core/fairplay | TestSourcesStopOnCancel | Test | engine/core/fairplay/license_wrappers_test.go:204 | behaviour ported from the Go test into the named Rust test | ported | license_tests::the_sources_stop_when_cancelled |  |
| engine/core/fairplay | TestStallDetector_ProgressResetsTimer | Test | engine/core/fairplay/cbcs_test.go:35 | TestStallDetector_ProgressResetsTimer verifies that reads of ≥256 bytes | ported | cbcs_tests::progress_restarts_the_stall_window |  |
| engine/core/fairplay | TestStallDetector_SmallReadsDoNotReset | Test | engine/core/fairplay/cbcs_test.go:123 | TestStallDetector_SmallReadsDoNotReset verifies that reads below the 256-byte | ported | cbcs_tests::small_reads_do_not_restart_the_window |  |
| engine/core/fairplay | TestStallDetector_TimerFires | Test | engine/core/fairplay/cbcs_test.go:61 | TestStallDetector_TimerFires verifies that the stall timer fires and cancels | ported | cbcs_tests::a_silent_body_times_out |  |
| engine/core/fairplay | TestStallDetector_TimerNotStoppedOnEOF | Test | engine/core/fairplay/cbcs_test.go:90 | TestStallDetector_TimerNotStoppedOnEOF verifies the documented behavior: | ported | cbcs_tests::the_end_of_the_body_is_not_a_timeout |  |
| engine/core/fairplay | TestUpstreamKeyURIs | Test | engine/core/fairplay/cbcs_keys_test.go:78 | Like upstream, only the keys on segments 0 and 1 are used; later tags are ignored. | ported | cbcs_tests::upstream_key_uris_ignore_tags_after_the_first_content_key |  |
| engine/core/fairplay | TestWarmCBCSKeyOpensOnlyTrackKeys | Test | engine/core/fairplay/cbcs_patch_test.go:120 | WarmCBCSKey opens the track's key ahead of playback; the shared prefetch key | ported | cbcs_tests::warming_opens_only_track_keys |  |
| engine/core/fairplay | TestWarmLicensePoolReturnsWhenCancelled | Test | engine/core/fairplay/license_wrappers_test.go:226 | behaviour ported from the Go test into the named Rust test | ported | license_tests::warming_the_licence_pool_returns_when_cancelled |  |
| engine/core/ffmpeg | TestCollectWAVPathsNeedsAllEightChannels | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:317 |  | open |  |  |
| engine/core/ffmpeg | TestEQFilterChainAndAppendEQ | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:97 |  | open |  |  |
| engine/core/ffmpeg | TestExtractHRTFSetReusesAMatchingStamp | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:335 |  | open |  |  |
| engine/core/ffmpeg | TestNearestSOFAMeasurement | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:236 |  | open |  |  |
| engine/core/ffmpeg | TestParseSOFABlobAcceptsWellFormed | Test | engine/core/ffmpeg/sofa_blob_test.go:39 |  | open |  |  |
| engine/core/ffmpeg | TestParseSOFABlobRejectsHostileDimensions | Test | engine/core/ffmpeg/sofa_blob_test.go:17 |  | open |  |  |
| engine/core/ffmpeg | TestRunFFmpegReportsFailures | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:195 |  | open |  |  |
| engine/core/ffmpeg | TestRunFFmpegStopsWhenTheContextIsCancelled | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:218 |  | open |  |  |
| engine/core/ffmpeg | TestStreamCrossfeedFilterArguments | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:119 |  | open |  |  |
| engine/core/ffmpeg | TestStreamHRTFStereoBuildsOneInputPerSpeaker | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:167 |  | open |  |  |
| engine/core/ffmpeg | TestStreamMultichannelUsesTheCustomHRTF | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:141 |  | open |  |  |
| engine/core/ffmpeg | TestStreamWithoutFFmpegOnPath | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:210 |  | open |  |  |
| engine/core/ffmpeg | TestWavSampleRate | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:292 |  | open |  |  |
| engine/core/ffmpeg | TestWriteStereoWAVHeaderAndData | Test | engine/core/ffmpeg/ffmpeg_pipeline_test.go:255 |  | open |  |  |
| engine/core/hls | BenchmarkOpenMaster | Benchmark | engine/core/hls/hls_test.go:424 | benchmark | inapplicable |  | benchmark |
| engine/core/hls | BenchmarkOpenMedia | Benchmark | engine/core/hls/hls_test.go:439 | benchmark | inapplicable |  | benchmark |
| engine/core/hls | FuzzParseMaster | Fuzz | engine/core/hls/hls_fuzz_test.go:16 | cargo-fuzz target engine-rs/fuzz/fuzz_targets/parse_master.rs, seeded the same way (about 520,000 runs, no crash); it also runs the selection functions on whatever parses | covered-by-another-test | go_tests::fuzz_seeds_and_corpus_do_not_panic;tests::no_prefix_of_any_recorded_playlist_panics |  |
| engine/core/hls | FuzzParseMedia | Fuzz | engine/core/hls/hls_fuzz_test.go:8 | cargo-fuzz target engine-rs/fuzz/fuzz_targets/parse_media.rs, seeded with the Go seeds and the playlist fixtures (about 470,000 runs, no crash); the seeds and every prefix of 600 recorded playlists also run as ordinary tests | covered-by-another-test | go_tests::fuzz_seeds_and_corpus_do_not_panic;tests::no_prefix_of_any_recorded_playlist_panics |  |
| engine/core/hls | TestCPCSummary | Test | engine/core/hls/hdcp_test.go:61 |  | ported | go_tests::cpc_summary_names_the_key_systems |  |
| engine/core/hls | TestCompatWrite | Test | engine/core/hls/compat_test.go:408 | Go records what parseMedia, parseMaster and parseMediaCBCS (and every selection function) make of 28,548 playlists; the Rust test asserts the same result for each | covered-by-another-test | tests::agrees_with_go_on_the_recorded_playlists |  |
| engine/core/hls | TestFilterStreamingKeyDelivery_KeepsStreamingKeyDelivery | Test | engine/core/hls/hls_test.go:379 |  | ported | go_tests::filter_keeps_streaming_key_delivery |  |
| engine/core/hls | TestFilterStreamingKeyDelivery_NoKeysPassthrough | Test | engine/core/hls/hls_test.go:409 |  | ported | go_tests::filter_passes_through_a_playlist_with_no_keys |  |
| engine/core/hls | TestFilterStreamingKeyDelivery_StripsNonStreamingKeyDelivery | Test | engine/core/hls/hls_test.go:392 |  | ported | go_tests::filter_strips_non_streaming_key_delivery |  |
| engine/core/hls | TestMasterVariantFor | Test | engine/core/hls/keyinfo_test.go:54 |  | ported | go_tests::master_variant_for |  |
| engine/core/hls | TestOpenMaster_AudioVariants | Test | engine/core/hls/hls_test.go:33 |  | ported | go_tests::open_master_audio_variants |  |
| engine/core/hls | TestOpenMaster_MediaPlaylistFallback | Test | engine/core/hls/hls_test.go:91 |  | ported | go_tests::open_master_media_playlist_fallback |  |
| engine/core/hls | TestOpenMaster_RelativeURLs | Test | engine/core/hls/hls_test.go:74 |  | ported | go_tests::open_master_relative_urls |  |
| engine/core/hls | TestOpenMaster_VideoWithAlts | Test | engine/core/hls/hls_test.go:53 |  | ported | go_tests::open_master_video_with_alts |  |
| engine/core/hls | TestOpenMediaCBCS_ALACByterange | Test | engine/core/hls/hls_test.go:308 |  | ported | go_tests::open_media_cbcs_alac_byterange |  |
| engine/core/hls | TestOpenMediaCBCS_FileURLAbsolute | Test | engine/core/hls/hls_test.go:341 |  | ported | go_tests::open_media_cbcs_file_url_is_absolute |  |
| engine/core/hls | TestOpenMediaCBCS_FiltersMixedKeys | Test | engine/core/hls/hls_test.go:357 |  | ported | go_tests::open_media_cbcs_filters_mixed_keys |  |
| engine/core/hls | TestOpenMedia_AllURLs | Test | engine/core/hls/hls_test.go:147 |  | ported | go_tests::open_media_all_urls |  |
| engine/core/hls | TestOpenMedia_Encrypted | Test | engine/core/hls/hls_test.go:108 |  | ported | go_tests::open_media_encrypted |  |
| engine/core/hls | TestOpenMedia_Unencrypted | Test | engine/core/hls/hls_test.go:132 |  | ported | go_tests::open_media_unencrypted |  |
| engine/core/hls | TestParseMasterKeepsAllowedCPC | Test | engine/core/hls/hdcp_test.go:35 | ALLOWED-CPC names the key systems (and their security levels) that may play a variant. The m3u8 library does not | ported | go_tests::parse_master_keeps_allowed_cpc |  |
| engine/core/hls | TestParseMasterKeepsHDCPLevel | Test | engine/core/hls/hdcp_test.go:10 | A variant's HDCP-LEVEL says what output protection it demands, which is what separates a tier a software client may | ported | go_tests::parse_master_keeps_hdcp_level |  |
| engine/core/hls | TestParseMaster_ALACFormat | Test | engine/core/hls/hls_test.go:501 |  | ported | go_tests::parse_master_alac_format |  |
| engine/core/hls | TestParseMediaRecordsKeyInfo | Test | engine/core/hls/keyinfo_test.go:22 | The key attributes are kept for diagnostics: they show which key system a playlist declares, and a key that changes | ported | go_tests::parse_media_records_key_info |  |
| engine/core/hls | TestSelectALAC | Test | engine/core/hls/hls_test.go:517 |  | ported | go_tests::select_alac |  |
| engine/core/hls | TestSelectAudioVariant_EmptyAlternatives | Test | engine/core/hls/hls_test.go:240 |  | ported | go_tests::select_audio_variant_empty_alternatives |  |
| engine/core/hls | TestSelectAudioVariant_FirstPriority | Test | engine/core/hls/hls_test.go:195 |  | ported | go_tests::select_audio_variant_first_priority |  |
| engine/core/hls | TestSelectAudioVariant_NoMatch | Test | engine/core/hls/hls_test.go:225 |  | ported | go_tests::select_audio_variant_no_match_falls_back_to_the_first |  |
| engine/core/hls | TestSelectAudioVariant_RankWins | Test | engine/core/hls/hls_test.go:210 |  | ported | go_tests::select_audio_variant_rank_wins |  |
| engine/core/hls | TestSelectByCodec_Match | Test | engine/core/hls/hls_test.go:168 |  | ported | go_tests::select_by_codec_match |  |
| engine/core/hls | TestSelectByCodec_NoMatch | Test | engine/core/hls/hls_test.go:183 |  | ported | go_tests::select_by_codec_no_match |  |
| engine/core/hls | TestSelectVideoVariantWithCodec_1080_PrefersH264 | Test | engine/core/hls/hls_test.go:269 |  | ported | go_tests::select_video_variant_1080_prefers_h264 |  |
| engine/core/hls | TestSelectVideoVariantWithCodec_4K_HEVC | Test | engine/core/hls/hls_test.go:248 |  | ported | go_tests::select_video_variant_4k_hevc |  |
| engine/core/hls | TestSelectVideoVariantWithCodec_AboveCeiling_DoesNotPickLowerHEVC | Test | engine/core/hls/hls_test.go:457 | A request above the H.264 ceiling must only be answered by an HEVC variant | ported | go_tests::select_video_variant_above_ceiling_does_not_pick_lower_hevc |  |
| engine/core/hls | TestSelectVideoVariantWithCodec_NoCodecsAttribute | Test | engine/core/hls/hls_test.go:473 |  | ported | go_tests::select_video_variant_without_a_codecs_attribute |  |
| engine/core/hls | TestURLsFromPastEndReportsLastSegmentsStart | Test | engine/core/hls/hls_fuzz_test.go:25 |  | ported | go_tests::urls_from_past_the_end_reports_the_last_segments_start |  |
| engine/core/hls | TestVariantHeight | Test | engine/core/hls/fallback_test.go:39 |  | ported | go_tests::variant_height |  |
| engine/core/hls | TestVideoFallback | Test | engine/core/hls/fallback_test.go:5 |  | ported | go_tests::video_fallback |  |
| engine/core/hls | TestVideoHeights_Includes4K | Test | engine/core/hls/hls_test.go:288 |  | ported | go_tests::video_heights_includes_4k |  |
| engine/core/library | TestCompatRead | Test | engine/core/library/compat_test.go:109 | behaviour ported from the Go test into the named Rust test | ported | tests::the_cache_the_go_engine_wrote_reads_the_same |  |
| engine/core/library | TestCompatWrite | Test | engine/core/library/compat_test.go:37 | behaviour ported from the Go test into the named Rust test | ported | tests::the_cache_this_engine_writes_has_the_dump_go_writes |  |
| engine/core/library | TestEmptyIngestIntoEmptyStoreMarksItSynced | Test | engine/core/library/coverage_test.go:102 | behaviour ported from the Go test into the named Rust test | ported | tests::an_empty_payload_into_an_empty_store_marks_it_synced |  |
| engine/core/library | TestEmptyIngestKeepsAPopulatedLibrary | Test | engine/core/library/coverage_test.go:93 | behaviour ported from the Go test into the named Rust test | ported | tests::an_empty_payload_keeps_a_populated_library |  |
| engine/core/library | TestFetchPlaylistTracksMapsIDsAndReattachesLimit | Test | engine/core/library/coverage_test.go:226 | behaviour ported from the Go test into the named Rust test | ported | tests::the_fetch_maps_ids_and_reattaches_the_limit |  |
| engine/core/library | TestFetchPlaylistTracksOnceDropsTokensOnACrossHostRedirect | Test | engine/core/library/fetch_test.go:133 | A redirect to another host must not carry the user token (nor the bearer token) along. | ported | tests::a_cross_host_redirect_drops_both_tokens |  |
| engine/core/library | TestFetchPlaylistTracksOnceEmptyPlaylist | Test | engine/core/library/fetch_test.go:105 | behaviour ported from the Go test into the named Rust test | ported | tests::an_empty_playlist_is_an_empty_list |  |
| engine/core/library | TestFetchPlaylistTracksOnceErrors | Test | engine/core/library/fetch_test.go:81 | behaviour ported from the Go test into the named Rust test | ported | tests::the_fetch_fails_on_errors |  |
| engine/core/library | TestFetchPlaylistTracksOnceKeepsTokensOnASameHostRedirect | Test | engine/core/library/fetch_test.go:157 | behaviour ported from the Go test into the named Rust test | ported | tests::a_same_host_redirect_keeps_the_token |  |
| engine/core/library | TestFetchPlaylistTracksOnceSendsTheTokensAndPages | Test | engine/core/library/fetch_test.go:32 | behaviour ported from the Go test into the named Rust test | ported | tests::the_fetch_sends_both_tokens_and_follows_the_pages |  |
| engine/core/library | TestFetchPlaylistTracksOnceStopsAnEndlessRedirect | Test | engine/core/library/fetch_test.go:178 | behaviour ported from the Go test into the named Rust test | ported | tests::an_endless_redirect_is_cut_off |  |
| engine/core/library | TestFetchPlaylistTracksOnceStopsWhenCancelled | Test | engine/core/library/fetch_test.go:115 | behaviour ported from the Go test into the named Rust test | ported | tests::the_fetch_stops_at_the_deadline |  |
| engine/core/library | TestFetchPlaylistTracksReportsHTTPErrorsAndCancellation | Test | engine/core/library/coverage_test.go:250 | behaviour ported from the Go test into the named Rust test | ported | tests::the_fetch_reports_http_errors_and_stops_when_cancelled |  |
| engine/core/library | TestFetchPlaylistTracksStopsAtThePageCap | Test | engine/core/library/coverage_test.go:264 | behaviour ported from the Go test into the named Rust test | ported | tests::the_fetch_stops_at_the_page_cap |  |
| engine/core/library | TestFetchPlaylistTracks_FollowsPages | Test | engine/core/library/library_test.go:208 | behaviour ported from the Go test into the named Rust test | ported | tests::the_fetch_follows_pages |  |
| engine/core/library | TestFetchPlaylistTracks_RepeatedCursorTerminates | Test | engine/core/library/library_test.go:190 | behaviour ported from the Go test into the named Rust test | ported | tests::a_repeated_cursor_ends_the_fetch_at_once |  |
| engine/core/library | TestIngestPersistsAcrossRestartAndTolerantOfConcurrentReads | Test | engine/core/library/coverage_test.go:181 | behaviour ported from the Go test into the named Rust test | ported | tests::ingest_persists_across_a_restart_and_tolerates_concurrent_reads |  |
| engine/core/library | TestIngestReplacesPreviousContents | Test | engine/core/library/coverage_test.go:80 | behaviour ported from the Go test into the named Rust test | ported | tests::a_new_payload_replaces_the_old_one |  |
| engine/core/library | TestIngestStoresEverythingAndResolvesCatalogIDs | Test | engine/core/library/coverage_test.go:50 | behaviour ported from the Go test into the named Rust test | ported | tests::ingest_stores_everything_and_resolves_catalog_ids |  |
| engine/core/library | TestKeyCreationIsExclusive | Test | engine/core/library/library_test.go:136 | behaviour ported from the Go test into the named Rust test | ported | tests::concurrent_starts_end_up_with_one_key |  |
| engine/core/library | TestKeyIsNotRegeneratedOnReadFailure | Test | engine/core/library/library_test.go:105 | A key file that is unreadable for any reason other than "absent" must not be replaced: | ported | tests::an_unreadable_key_is_never_replaced |  |
| engine/core/library | TestLoadIgnoresNewerCacheFormat | Test | engine/core/library/library_test.go:173 | A dump written by a newer layout is ignored instead of half-loaded. | ported | tests::a_newer_cache_format_is_ignored |  |
| engine/core/library | TestLoadRejectsTamperedCache | Test | engine/core/library/library_test.go:86 | behaviour ported from the Go test into the named Rust test | ported | tests::a_tampered_cache_is_not_loaded |  |
| engine/core/library | TestNeedsSyncExpiresAfterAWindow | Test | engine/core/library/coverage_test.go:122 | behaviour ported from the Go test into the named Rust test | ported | tests::a_sync_goes_stale_after_the_window |  |
| engine/core/library | TestPersistenceRoundTrip | Test | engine/core/library/library_test.go:31 | Album ordering, the albums table and the sync revision must survive a | ported | tests::the_cache_survives_a_restart |  |
| engine/core/library | TestQueriesOnUnknownIDsAndNilStore | Test | engine/core/library/coverage_test.go:165 | behaviour ported from the Go test into the named Rust test | ported | tests::unknown_ids_give_nothing |  |
| engine/core/library | TestSetPlaylistTracksReplacesAndClears | Test | engine/core/library/coverage_test.go:143 | behaviour ported from the Go test into the named Rust test | ported | tests::setting_playlist_tracks_replaces_and_clears |  |
| engine/core/library | TestStoreWithoutDatabaseDoesNotPanic | Test | engine/core/library/library_test.go:159 | A store whose database failed to open must degrade to "empty", never panic. | ported | tests::a_store_without_a_database_is_empty_and_never_panics |  |
| engine/core/media | TestReconcileDurationMs | Test | engine/core/media/duration_test.go:5 |  | ported | media::tests::reconcile_duration |  |
| engine/core/pipeline | BenchmarkRun1MB | Benchmark | engine/core/pipeline/pipeline_test.go:290 | re-expressed as a criterion bench in engine-rs/crates/core/benches/pipeline.rs | inapplicable |  | benchmark |
| engine/core/pipeline | BenchmarkRunNoStages | Benchmark | engine/core/pipeline/pipeline_test.go:248 | re-expressed as a criterion bench in engine-rs/crates/core/benches/pipeline.rs | inapplicable |  | benchmark |
| engine/core/pipeline | BenchmarkRunOneStage | Benchmark | engine/core/pipeline/pipeline_test.go:260 | re-expressed as a criterion bench in engine-rs/crates/core/benches/pipeline.rs | inapplicable |  | benchmark |
| engine/core/pipeline | BenchmarkRunThreeStages | Benchmark | engine/core/pipeline/pipeline_test.go:275 | re-expressed as a criterion bench in engine-rs/crates/core/benches/pipeline.rs | inapplicable |  | benchmark |
| engine/core/pipeline | TestRunReleasesSourceWhenStageStopsEarly | Test | engine/core/pipeline/runchain_test.go:30 |  | ported | pipeline::tests::source_is_released_when_a_stage_stops_early |  |
| engine/core/pipeline | TestRunTurnsPanicsIntoErrors | Test | engine/core/pipeline/panic_test.go:34 | A malformed fragment that makes a parser panic must fail that one stream, | ported | pipeline::tests::panics_become_errors |  |
| engine/core/pipeline | TestRun_ContextCancel | Test | engine/core/pipeline/pipeline_test.go:153 |  | ported | pipeline::tests::cancelled_context |  |
| engine/core/pipeline | TestRun_DecryptStage | Test | engine/core/pipeline/pipeline_test.go:216 |  | ported | pipeline::tests::decrypt_stage_calls_the_decryptor |  |
| engine/core/pipeline | TestRun_LargePayload | Test | engine/core/pipeline/pipeline_test.go:193 |  | ported | pipeline::tests::large_payload_is_not_corrupted |  |
| engine/core/pipeline | TestRun_OneStage | Test | engine/core/pipeline/pipeline_test.go:106 |  | ported | pipeline::tests::one_stage |  |
| engine/core/pipeline | TestRun_SourceError | Test | engine/core/pipeline/pipeline_test.go:165 |  | ported | pipeline::tests::source_error_comes_out_of_the_stage_chain |  |
| engine/core/pipeline | TestRun_StageError | Test | engine/core/pipeline/pipeline_test.go:179 |  | ported | pipeline::tests::stage_error |  |
| engine/core/pipeline | TestRun_ThreeStages | Test | engine/core/pipeline/pipeline_test.go:121 |  | ported | pipeline::tests::three_stages_run_in_order |  |
| engine/core/pipeline | TestRun_ZeroStages | Test | engine/core/pipeline/pipeline_test.go:93 |  | ported | pipeline::tests::zero_stages |  |
| engine/core/playback | BenchmarkManagerOpen | Benchmark | engine/core/playback/playback_test.go:325 | behaviour ported from the Go test into the named Rust test | inapplicable |  | benchmark |
| engine/core/playback | BenchmarkManagerStream | Benchmark | engine/core/playback/playback_test.go:336 | behaviour ported from the Go test into the named Rust test | inapplicable |  | benchmark |
| engine/core/playback | TestBackgroundStream_NotStreaming | Test | engine/core/playback/stream_class_test.go:14 | behaviour ported from the Go test into the named Rust test | ported | tests::a_background_stream_never_looks_like_playback |  |
| engine/core/playback | TestCloseStopsTheReaperAndIsIdempotent | Test | engine/core/playback/manager_resume_test.go:235 | behaviour ported from the Go test into the named Rust test | ported | tests::close_stops_the_reaper_and_is_idempotent |  |
| engine/core/playback | TestForegroundStats_BytesMonotonicAcrossStreams | Test | engine/core/playback/stream_class_test.go:72 | behaviour ported from the Go test into the named Rust test | ported | tests::foreground_bytes_are_monotonic_across_streams_and_ignore_background |  |
| engine/core/playback | TestForegroundStats_DuringAndAfter | Test | engine/core/playback/stream_class_test.go:43 | behaviour ported from the Go test into the named Rust test | ported | tests::foreground_stats_during_and_after |  |
| engine/core/playback | TestForegroundStats_UnwindsOnError | Test | engine/core/playback/stream_class_test.go:92 | behaviour ported from the Go test into the named Rust test | ported | tests::the_counters_unwind_when_a_stream_fails |  |
| engine/core/playback | TestForegroundStats_VideoNeed | Test | engine/core/playback/stream_class_test.go:104 | behaviour ported from the Go test into the named Rust test | ported | tests::a_video_stream_needs_the_video_rate |  |
| engine/core/playback | TestForegroundStream_PreservesHeaderWriter | Test | engine/core/playback/stream_class_test.go:128 | behaviour ported from the Go test into the named Rust test | ported | tests::a_foreground_stream_still_lets_the_source_reach_the_header_sink |  |
| engine/core/playback | TestGetSession_Found | Test | engine/core/playback/playback_test.go:195 | behaviour ported from the Go test into the named Rust test | ported | tests::a_session_is_found_by_its_id_and_an_unknown_id_is_not |  |
| engine/core/playback | TestGetSession_NotFound | Test | engine/core/playback/playback_test.go:205 | behaviour ported from the Go test into the named Rust test | ported | tests::a_session_is_found_by_its_id_and_an_unknown_id_is_not |  |
| engine/core/playback | TestIsStreaming_ConcurrentStreamsBalance | Test | engine/core/playback/streaming_signal_test.go:111 | Concurrent streams must nest correctly and return to exactly zero. | ported | tests::concurrent_streams_balance_to_zero |  |
| engine/core/playback | TestIsStreaming_FalseWhenIdle | Test | engine/core/playback/streaming_signal_test.go:22 | behaviour ported from the Go test into the named Rust test | ported | tests::a_manager_with_no_streams_is_not_streaming |  |
| engine/core/playback | TestIsStreaming_TrueDuringStream | Test | engine/core/playback/streaming_signal_test.go:47 | behaviour ported from the Go test into the named Rust test | ported | tests::a_foreground_stream_is_streaming_while_it_runs_and_not_after |  |
| engine/core/playback | TestIsStreaming_UnwindsOnStreamError | Test | engine/core/playback/streaming_signal_test.go:83 | The decrement is deferred, so it must run even when the stream errors — the | ported | tests::the_counters_unwind_when_a_stream_fails |  |
| engine/core/playback | TestIsStreaming_UnwindsOnUnknownSession | Test | engine/core/playback/streaming_signal_test.go:99 | A lookup failure returns before the counter is touched at all. | ported | tests::an_unknown_session_never_moves_the_counters |  |
| engine/core/playback | TestLookupExpiry_CleansIndexes | Test | engine/core/playback/lifecycle_test.go:28 | behaviour ported from the Go test into the named Rust test | ported | tests::an_expiry_found_on_lookup_cleans_the_indexes |  |
| engine/core/playback | TestLookupSlidesExpiry | Test | engine/core/playback/release_hook_test.go:84 | A session that is in use must not expire at a fixed deadline in the middle of a listen. | ported | tests::a_lookup_slides_the_expiry_but_only_when_it_is_stale |  |
| engine/core/playback | TestOpenPrivate_DoesNotReusePlaybackSession | Test | engine/core/playback/private_test.go:12 | behaviour ported from the Go test into the named Rust test | ported | tests::a_private_open_does_not_reuse_the_playback_session |  |
| engine/core/playback | TestOpenPrivate_NotIndexed | Test | engine/core/playback/private_test.go:35 | behaviour ported from the Go test into the named Rust test | ported | tests::a_private_session_is_not_indexed |  |
| engine/core/playback | TestOpenPrivate_ReleaseLeavesPlaybackSession | Test | engine/core/playback/private_test.go:55 | behaviour ported from the Go test into the named Rust test | ported | tests::releasing_a_private_session_leaves_the_playback_session |  |
| engine/core/playback | TestOpenPrivate_TwoOpensAreIndependent | Test | engine/core/playback/private_test.go:73 | behaviour ported from the Go test into the named Rust test | ported | tests::two_private_opens_are_independent |  |
| engine/core/playback | TestOpenReportsStreamDuration | Test | engine/core/playback/duration_test.go:12 | A session reports the length its stream declares when that differs from the catalog's by more than the tolerance. | ported | tests::a_session_reports_the_stream_length_when_it_differs_beyond_the_tolerance |  |
| engine/core/playback | TestOpenTracks_FailureCancelsTheOther | Test | engine/core/playback/opentracks_test.go:42 | behaviour ported from the Go test into the named Rust test | ported | tests::a_failed_track_cancels_the_other_and_is_the_error |  |
| engine/core/playback | TestOpenTracks_OpensConcurrentlyInOrder | Test | engine/core/playback/opentracks_test.go:13 | behaviour ported from the Go test into the named Rust test | ported | tests::tracks_open_at_once_and_come_back_in_order |  |
| engine/core/playback | TestOpenTracks_SingleTrackAndNone | Test | engine/core/playback/opentracks_test.go:64 | behaviour ported from the Go test into the named Rust test | ported | tests::one_track_and_no_tracks |  |
| engine/core/playback | TestOpenUsesLongestStreamDuration | Test | engine/core/playback/duration_test.go:47 | A music video has an audio and a video stream; the longer declared length is the one the player runs to. | ported | tests::a_music_video_reports_the_longest_stream |  |
| engine/core/playback | TestOpenUsesTheOpenedVideoCodecString | Test | engine/core/playback/duration_test.go:71 | A video that fell back to a lower variant advertises that variant's codec string, not the one it was planned with. | ported | tests::a_video_that_fell_back_advertises_the_opened_codec_string |  |
| engine/core/playback | TestOpen_AudioStreamURL | Test | engine/core/playback/playback_test.go:156 | behaviour ported from the Go test into the named Rust test | ported | tests::the_audio_stream_url_names_the_session |  |
| engine/core/playback | TestOpen_Concurrent | Test | engine/core/playback/playback_test.go:289 | behaviour ported from the Go test into the named Rust test | ported | tests::many_managers_open_stream_and_release_at_once |  |
| engine/core/playback | TestOpen_ConcurrentDeduplication | Test | engine/core/playback/manager_resume_test.go:163 | behaviour ported from the Go test into the named Rust test | ported | tests::concurrent_opens_of_one_asset_share_a_session |  |
| engine/core/playback | TestOpen_DifferentCapabilitiesProduceSeparateSessions | Test | engine/core/playback/manager_resume_test.go:140 | behaviour ported from the Go test into the named Rust test | ported | tests::different_capabilities_make_separate_sessions |  |
| engine/core/playback | TestOpen_LeaderPanicDoesNotWedgeAsset | Test | engine/core/playback/open_panic_test.go:26 | A provider panic inside the singleflight leader must not leave the in-flight entry | ported | tests::a_leader_panic_does_not_wedge_the_asset |  |
| engine/core/playback | TestOpen_LyricsCapability | Test | engine/core/playback/playback_test.go:314 | behaviour ported from the Go test into the named Rust test | ported | tests::lyrics_in_the_metadata_make_the_lyrics_capability |  |
| engine/core/playback | TestOpen_NoVideoCapability | Test | engine/core/playback/playback_test.go:144 | behaviour ported from the Go test into the named Rust test | ported | tests::a_song_has_no_video_capability_or_stream_url |  |
| engine/core/playback | TestOpen_ProviderError | Test | engine/core/playback/playback_test.go:168 | behaviour ported from the Go test into the named Rust test | ported | tests::a_provider_error_is_returned |  |
| engine/core/playback | TestOpen_RespectsExpiry | Test | engine/core/playback/manager_resume_test.go:89 | behaviour ported from the Go test into the named Rust test | ported | tests::an_expired_session_is_opened_afresh |  |
| engine/core/playback | TestOpen_ReusesExistingSession | Test | engine/core/playback/manager_resume_test.go:62 | behaviour ported from the Go test into the named Rust test | ported | tests::an_open_reuses_the_existing_session |  |
| engine/core/playback | TestOpen_SetsAudioCapability | Test | engine/core/playback/playback_test.go:117 | behaviour ported from the Go test into the named Rust test | ported | tests::an_audio_session_has_the_audio_capability_only |  |
| engine/core/playback | TestOpen_SetsVideoCapability | Test | engine/core/playback/playback_test.go:129 | behaviour ported from the Go test into the named Rust test | ported | tests::a_music_video_has_the_video_capability_and_stream_url |  |
| engine/core/playback | TestOpen_Song | Test | engine/core/playback/playback_test.go:102 | behaviour ported from the Go test into the named Rust test | ported | tests::opening_a_song_fills_the_public_fields |  |
| engine/core/playback | TestOpen_TrackOpenError | Test | engine/core/playback/playback_test.go:178 | behaviour ported from the Go test into the named Rust test | ported | tests::a_track_open_error_is_returned |  |
| engine/core/playback | TestOpen_WaiterSurvivesCancelledLeader | Test | engine/core/playback/lifecycle_test.go:59 | behaviour ported from the Go test into the named Rust test | ported | tests::a_waiter_survives_a_cancelled_leader |  |
| engine/core/playback | TestReleaseHookMayCallBackIntoTheManager | Test | engine/core/playback/release_hook_test.go:67 | The hook may call back into the manager: it must not run under the manager's lock. | ported | tests::the_release_hook_may_call_back_into_the_manager |  |
| engine/core/playback | TestReleaseHookSeesEveryRemovalPath | Test | engine/core/playback/release_hook_test.go:24 | Whoever owns per-session resources (producers, scratch files) must hear about a session | ported | tests::the_release_hook_sees_every_removal_path_once |  |
| engine/core/playback | TestRelease_ClearsAssetIndex | Test | engine/core/playback/manager_resume_test.go:118 | behaviour ported from the Go test into the named Rust test | ported | tests::releasing_a_session_clears_its_reuse_entry |  |
| engine/core/playback | TestRelease_Idempotent | Test | engine/core/playback/playback_test.go:281 | behaviour ported from the Go test into the named Rust test | ported | tests::releasing_twice_is_harmless |  |
| engine/core/playback | TestRelease_RemovesSession | Test | engine/core/playback/playback_test.go:261 | behaviour ported from the Go test into the named Rust test | ported | tests::a_released_session_is_gone_and_cannot_be_streamed |  |
| engine/core/playback | TestRelease_StreamFails | Test | engine/core/playback/playback_test.go:271 | behaviour ported from the Go test into the named Rust test | ported | tests::a_released_session_is_gone_and_cannot_be_streamed |  |
| engine/core/playback | TestSession_FormatFieldsPropagated | Test | engine/core/playback/format_fields_test.go:11 | behaviour ported from the Go test into the named Rust test | ported | tests::the_format_fields_of_the_first_audio_track_reach_the_session |  |
| engine/core/playback | TestSession_FormatFields_SecondTrackDoesNotOverwrite | Test | engine/core/playback/format_fields_test.go:37 | behaviour ported from the Go test into the named Rust test | ported | tests::a_second_audio_track_does_not_overwrite_the_first |  |
| engine/core/playback | TestStream_CorrectKind | Test | engine/core/playback/playback_test.go:245 | behaviour ported from the Go test into the named Rust test | ported | tests::each_kind_streams_its_own_bytes |  |
| engine/core/playback | TestStream_UnknownKind | Test | engine/core/playback/playback_test.go:235 | behaviour ported from the Go test into the named Rust test | ported | tests::streaming_a_kind_the_session_lacks_is_an_error |  |
| engine/core/playback | TestStream_UnknownSession | Test | engine/core/playback/playback_test.go:226 | behaviour ported from the Go test into the named Rust test | ported | tests::streaming_an_unknown_session_names_it |  |
| engine/core/playback | TestStream_WritesBytes | Test | engine/core/playback/playback_test.go:213 | behaviour ported from the Go test into the named Rust test | ported | tests::a_stream_writes_the_tracks_bytes |  |
| engine/core/playback | TestSweepExpired_CleansEveryIndex | Test | engine/core/playback/lifecycle_test.go:12 | behaviour ported from the Go test into the named Rust test | ported | tests::sweeping_expired_sessions_empties_every_index |  |
| engine/core/prefetch | TestAwaitPlaybackIdleReturnsImmediatelyWithoutPlayback | Test | engine/core/prefetch/coverage_test.go:358 | behaviour ported from the Go test into the named Rust test | ported | tests::waiting_for_playback_returns_at_once_when_there_is_none |  |
| engine/core/prefetch | TestCacheConfigValidateBounds | Test | engine/core/prefetch/coverage_test.go:14 | behaviour ported from the Go test into the named Rust test | ported | tests::cache_config_bounds_are_validated |  |
| engine/core/prefetch | TestCheckJobDone_DoesNotPruneIncompleteJob | Test | engine/core/prefetch/prefetch_security_test.go:43 | behaviour ported from the Go test into the named Rust test | ported | tests::a_completed_job_is_pruned_and_an_incomplete_one_is_not |  |
| engine/core/prefetch | TestCheckJobDone_PrunesCompletedJob | Test | engine/core/prefetch/prefetch_security_test.go:12 | behaviour ported from the Go test into the named Rust test | ported | tests::a_completed_job_is_pruned_and_an_incomplete_one_is_not |  |
| engine/core/prefetch | TestClassifyErrorCategories | Test | engine/core/prefetch/coverage_test.go:204 | behaviour ported from the Go test into the named Rust test | ported | tests::errors_are_classified_by_category |  |
| engine/core/prefetch | TestClassifyErrorIgnoresDigitsInIDs | Test | engine/core/prefetch/session_ownership_test.go:115 | behaviour ported from the Go test into the named Rust test | ported | tests::error_digits_inside_ids_are_not_status_codes |  |
| engine/core/prefetch | TestIsRetryable | Test | engine/core/prefetch/coverage_test.go:226 | behaviour ported from the Go test into the named Rust test | ported | tests::only_permanent_reasons_are_not_retried |  |
| engine/core/prefetch | TestJobEndIsAnnouncedOnce | Test | engine/core/prefetch/prefetch_done_test.go:9 | behaviour ported from the Go test into the named Rust test | ported | tests::a_jobs_end_is_announced_once |  |
| engine/core/prefetch | TestPrefetchNeverReleasesPlaybackSession | Test | engine/core/prefetch/session_ownership_test.go:41 | Prefetch of a track playback already opened must not capture (and later | ported | tests::prefetch_never_releases_the_playback_session |  |
| engine/core/prefetch | TestPrewarmCountAndClear | Test | engine/core/prefetch/coverage_test.go:339 | behaviour ported from the Go test into the named Rust test | ported | tests::the_prewarm_count_and_clear |  |
| engine/core/prefetch | TestQueueDepthBoundedAndJobsAccounted | Test | engine/core/prefetch/session_ownership_test.go:78 | behaviour ported from the Go test into the named Rust test | ported | tests::the_queue_depth_is_bounded_and_every_job_accounted |  |
| engine/core/prefetch | TestRewarmIsBoundedAndCancellable | Test | engine/core/prefetch/lifecycle_test.go:92 | A burst of expired or mismatched claims must not turn into a burst of re-opens, and a | ported | tests::rewarms_are_bounded_and_cancellable |  |
| engine/core/prefetch | TestRewarmKeepsLosslessTier | Test | engine/core/prefetch/session_ownership_test.go:69 | behaviour ported from the Go test into the named Rust test | ported | tests::a_rewarm_keeps_the_lossless_tier |  |
| engine/core/prefetch | TestScoreTrackComponents | Test | engine/core/prefetch/coverage_test.go:172 | behaviour ported from the Go test into the named Rust test | ported | tests::the_score_components_add_up |  |
| engine/core/prefetch | TestSelectTracksByReason | Test | engine/core/prefetch/coverage_test.go:86 | behaviour ported from the Go test into the named Rust test | ported | tests::tracks_are_selected_by_the_reason |  |
| engine/core/prefetch | TestSelectTracksKeepsTheTopFiveOfALongList | Test | engine/core/prefetch/coverage_test.go:141 | behaviour ported from the Go test into the named Rust test | ported | tests::a_long_list_keeps_its_five_best |  |
| engine/core/prefetch | TestSelectTracksRanksByScoreForOpenReasons | Test | engine/core/prefetch/coverage_test.go:123 | behaviour ported from the Go test into the named Rust test | ported | tests::the_open_reasons_rank_by_score |  |
| engine/core/prefetch | TestSelectTracksReturnsACopyWhereItSlices | Test | engine/core/prefetch/coverage_test.go:114 | behaviour ported from the Go test into the named Rust test | ported | tests::selecting_tracks_never_aliases_the_callers_list |  |
| engine/core/prefetch | TestSetCacheConfigAppliesEachFieldIndependently | Test | engine/core/prefetch/coverage_test.go:33 | behaviour ported from the Go test into the named Rust test | ported | tests::set_cache_config_applies_each_field_independently |  |
| engine/core/prefetch | TestStatsReportsCountersAndHitRatio | Test | engine/core/prefetch/coverage_test.go:47 | behaviour ported from the Go test into the named Rust test | ported | tests::stats_report_the_counters_and_the_hit_ratio |  |
| engine/core/prefetch | TestStatusAndCancelOfARunningJob | Test | engine/core/prefetch/coverage_test.go:278 | behaviour ported from the Go test into the named Rust test | ported | tests::a_running_job_can_be_inspected_and_cancelled |  |
| engine/core/prefetch | TestStopCancelsRunningJobsAndWorkers | Test | engine/core/prefetch/lifecycle_test.go:48 | Stop must end running jobs (their sessions are opened under the scheduler's context) | ported | tests::stop_cancels_running_jobs_and_workers |  |
| engine/core/prefetch | TestSubmitWithNoTracksRegistersNothing | Test | engine/core/prefetch/coverage_test.go:327 | behaviour ported from the Go test into the named Rust test | ported | tests::a_submit_with_no_tracks_registers_nothing |  |
| engine/core/prefetch | TestTakePreWarmed_ExpiredReturnsNotFound | Test | engine/core/prefetch/prefetch_security_test.go:77 | behaviour ported from the Go test into the named Rust test | ported | tests::an_expired_pre_warmed_entry_is_not_returned |  |
| engine/core/prefetch | TestTakePreWarmed_HiResTierMismatchRejected | Test | engine/core/prefetch/prefetch_security_test.go:179 | Hi-res is a tier of lossless: a session warmed for the capped tier must not serve a hi-res request, nor the | ported | tests::the_hi_res_tier_must_match |  |
| engine/core/prefetch | TestTakePreWarmed_MissingReturnsNotFound | Test | engine/core/prefetch/prefetch_security_test.go:164 | behaviour ported from the Go test into the named Rust test | ported | tests::a_missing_pre_warmed_entry_is_not_found |  |
| engine/core/prefetch | TestTakePreWarmed_QualityMismatchRejected | Test | engine/core/prefetch/prefetch_security_test.go:130 | A session pre-warmed at one quality tier must not be handed to a request for | ported | tests::a_quality_mismatch_is_rejected_and_consumed |  |
| engine/core/prefetch | TestTakePreWarmed_ValidReturnsSession | Test | engine/core/prefetch/prefetch_security_test.go:100 | behaviour ported from the Go test into the named Rust test | ported | tests::a_valid_pre_warmed_entry_is_returned_once |  |
| engine/core/prefetch | TestWarmJobAccountingAndSnapshot | Test | engine/core/prefetch/coverage_test.go:239 | behaviour ported from the Go test into the named Rust test | ported | tests::job_accounting_and_the_snapshot |  |
| engine/core/prefetch | TestWorkQueueCloseWakesBlockedPop | Test | engine/core/prefetch/lifecycle_test.go:74 | behaviour ported from the Go test into the named Rust test | ported | tests::closing_the_queue_wakes_a_blocked_pop |  |
| engine/core/prefetch | TestWorkQueueEvictsLowestScore | Test | engine/core/prefetch/prefetch_queue_test.go:17 | behaviour ported from the Go test into the named Rust test | ported | tests::a_full_queue_evicts_the_lowest_score |  |
| engine/core/prefetch | TestWorkQueuePushAfterCloseReturnsItem | Test | engine/core/prefetch/prefetch_queue_test.go:5 | behaviour ported from the Go test into the named Rust test | ported | tests::a_closed_queue_hands_the_item_back |  |
| engine/core/tracer | TestTracerIsAnInertNonNilStub | Test | engine/core/tracer/tracer_test.go:8 |  | open |  |  |
| engine/core/vlc | TestCallbackEntryPointsOverAMemorySource | Test | engine/core/vlc/player_closed_test.go:112 |  | open |  | hint: build: cgo |
| engine/core/vlc | TestCallbackMediaTellsDataEndFromReadFailure | Test | engine/core/vlc/callbacks_eof_test.go:18 | libvlc reaching its end only means the track's data ended when the source said so with a clean EOF. A failed read | open |  | hint: build: cgo |
| engine/core/vlc | TestClosedPlayerMethodsAreSafeNoOps | Test | engine/core/vlc/player_closed_test.go:34 | A Player with no libvlc media player behind it is what Close leaves, and what every method must survive. | open |  | hint: build: cgo |
| engine/core/vlc | TestLoadSourcePlaysFromCallbacks | Test | engine/core/vlc/callbacks_test.go:62 |  | open |  |  |
| engine/core/vlc | TestLoadSourceReplacesPrevious | Test | engine/core/vlc/callbacks_test.go:102 |  | open |  |  |
| engine/core/vlc | TestSetVolumeClampsAndRemembersWithoutAPlayer | Test | engine/core/vlc/player_closed_test.go:64 |  | open |  | hint: build: cgo |
| engine/core/vlc | TestSourceEndedReflectsTheAttachedSource | Test | engine/core/vlc/player_closed_test.go:74 |  | open |  | hint: build: cgo |
| engine/core/vlc | TestStopUnblocksPendingRead | Test | engine/core/vlc/callbacks_test.go:82 |  | open |  |  |
| engine/core/vlc | TestVLCSyncStutter | Test | engine/core/vlc/sync_stutter_test.go:41 | TestVLCSyncStutter simulates the continuous 100ms SetTime drift-correction | open |  |  |
| engine/core/vlc | TestVlcStateNames | Test | engine/core/vlc/player_closed_test.go:98 |  | open |  | hint: build: cgo |
| engine/internal/appdir | TestFreshInstallJustReturnsTheNewDirectory | Test | engine/internal/appdir/appdir_test.go:39 |  | ported | tests::fresh_install_just_returns_the_new_directory |  |
| engine/internal/appdir | TestLegacyConfigDirectoriesAreMergedIntoTheNewOne | Test | engine/internal/appdir/appdir_test.go:49 |  | ported | tests::legacy_directories_are_merged_into_the_new_one |  |
| engine/internal/appdir | TestMergeNeverOverwritesAndKeepsWhatItCannotMove | Test | engine/internal/appdir/appdir_test.go:74 |  | ported | tests::merge_never_overwrites_and_keeps_what_it_cannot_move |  |
| engine/internal/appdir | TestMergeRecursesIntoDirectoriesPresentOnBothSides | Test | engine/internal/appdir/appdir_test.go:92 |  | ported | tests::merge_recurses_into_directories_present_on_both_sides |  |
| engine/internal/appdir | TestMoveInto | Test | engine/internal/appdir/appdir_test.go:113 |  | ported | tests::move_into_moves_but_never_overwrites |  |
| engine/internal/appdir | TestPrivateTempIsOwnerOnly | Test | engine/internal/appdir/private_test.go:11 |  | ported | tests::private_temp_is_owner_only |  |
| engine/internal/appdir | TestPrivateTempRefusesAnotherUsersDirectory | Test | engine/internal/appdir/private_test.go:22 |  | ported | tests::private_temp_refuses_another_users_directory |  |
| engine/internal/appdir | TestResultIsCachedAndStable | Test | engine/internal/appdir/appdir_test.go:106 |  | ported | tests::result_is_cached_and_stable |  |
| engine/internal/m3u8safe | TestDecodeFromMalformedMapDoesNotPanic | Test | engine/internal/m3u8safe/m3u8safe_test.go:8 |  | ported | m3u8::tests::a_malformed_map_is_an_error_not_a_panic |  |
| engine/internal/m3u8safe | TestDecodeFromValid | Test | engine/internal/m3u8safe/m3u8safe_test.go:15 |  | ported | m3u8::tests::decodes_a_valid_playlist |  |
| engine/internal/m3u8safe | TestScanCompatWrite | Test | engine/internal/m3u8safe/compat_test.go:45 | Go records strconv and fmt.Sscanf results on 13,706 inputs; the Rust test asserts the same outcome for each | covered-by-another-test | goparse::tests::agrees_with_go_strconv_and_sscanf_on_the_recorded_corpus |  |
| engine/internal/pq | TestCloseWakesAndDrains | Test | engine/internal/pq/pq_test.go:153 |  | ported | pq::tests::close_wakes_and_drains |  |
| engine/internal/pq | TestConcurrentProducersConsumers | Test | engine/internal/pq/pq_test.go:177 |  | ported | pq::tests::concurrent_producers_and_consumers |  |
| engine/internal/pq | TestDuplicatePushRejected | Test | engine/internal/pq/pq_test.go:52 |  | ported | pq::tests::duplicate_push_rejected |  |
| engine/internal/pq | TestFIFOManyEqual | Test | engine/internal/pq/pq_test.go:39 |  | ported | pq::tests::fifo_many_equal |  |
| engine/internal/pq | TestPopBlocksUntilPush | Test | engine/internal/pq/pq_test.go:133 |  | ported | pq::tests::pop_blocks_until_push |  |
| engine/internal/pq | TestPriorityThenFIFO | Test | engine/internal/pq/pq_test.go:25 |  | ported | pq::tests::priority_then_fifo |  |
| engine/internal/pq | TestRemoveQueuedAndPopped | Test | engine/internal/pq/pq_test.go:90 |  | ported | pq::tests::remove_queued_and_popped |  |
| engine/internal/pq | TestSnapshotSorted | Test | engine/internal/pq/pq_test.go:110 |  | ported | pq::tests::snapshot_sorted |  |
| engine/internal/pq | TestUpdateKeepsSequence | Test | engine/internal/pq/pq_test.go:79 | Raising then lowering keeps the original sequence for tie-breaking. | ported | pq::tests::update_keeps_sequence |  |
| engine/internal/pq | TestUpdateQueuedAndPopped | Test | engine/internal/pq/pq_test.go:59 |  | ported | pq::tests::update_queued_and_popped |  |
| engine/internal/ring | TestBuffer_ConcurrentSafe | Test | engine/internal/ring/ring_test.go:75 |  | ported | ring::tests::concurrent_safe |  |
| engine/internal/ring | TestBuffer_EmptySnapshot | Test | engine/internal/ring/ring_test.go:10 |  | ported | ring::tests::empty_snapshot |  |
| engine/internal/ring | TestBuffer_EmptyStats | Test | engine/internal/ring/ring_test.go:67 |  | ported | ring::tests::empty_stats |  |
| engine/internal/ring | TestBuffer_RecordAndSnapshot | Test | engine/internal/ring/ring_test.go:17 |  | ported | ring::tests::record_and_snapshot |  |
| engine/internal/ring | TestBuffer_Stats | Test | engine/internal/ring/ring_test.go:51 |  | ported | ring::tests::stats |  |
| engine/internal/ring | TestBuffer_Wraps | Test | engine/internal/ring/ring_test.go:33 |  | ported | ring::tests::wraps |  |
| engine/internal/safehttp | TestCheckRedirectRefusesDowngradeAndLoops | Test | engine/internal/safehttp/safehttp_test.go:37 |  | ported | safehttp::tests::a_downgrade_and_a_loop_are_refused |  |
| engine/internal/safehttp | TestCheckRedirectStripsTokensOnHostChange | Test | engine/internal/safehttp/safehttp_test.go:19 |  | ported | safehttp::tests::tokens_are_stripped_when_the_host_changes_and_kept_when_it_does_not |  |
| engine/internal/safehttp | TestClientEndToEndStripsToken | Test | engine/internal/safehttp/safehttp_test.go:52 | Runs against two local servers through adam-http's client | ported | tests::a_cross_host_redirect_does_not_carry_the_token |  |
| engine/internal/safehttp | TestRedactURL | Test | engine/internal/safehttp/safehttp_test.go:9 |  | ported | safehttp::tests::redact_url_drops_secrets_and_does_not_echo_an_unparsable_url |  |
| engine/internal/safehttp | TestURLCompatWrite | Test | engine/internal/safehttp/compat_test.go:53 | Go records net/url Parse, ResolveReference and RedactURL results on 10,832 inputs; the Rust test asserts the same for each | covered-by-another-test | gourl::tests::agrees_with_go_net_url_on_the_recorded_corpus |  |
| engine/internal/vlog | TestPrintfFormatsAndReportsTheCaller | Test | engine/internal/vlog/vlog_test.go:29 |  | open |  |  |
| engine/internal/vlog | TestPrintfIsSilentUnlessEnabled | Test | engine/internal/vlog/vlog_test.go:20 |  | open |  |  |
| engine/utils/aacstream | BenchmarkImprovement07_PerFragmentLogging | Benchmark | engine/utils/aacstream/improvements_decision_test.go:159 | ── #7 Per-fragment debug logging overhead ── | inapplicable |  | benchmark |
| engine/utils/aacstream | FuzzMVLiveIndex | Fuzz | engine/utils/aacstream/mvindex_fuzz_test.go:19 | FuzzMVLiveIndex feeds arbitrary bytes (as FFmpeg output would arrive, split | ported | aacstream::mvindex_tests::the_fuzz_seeds_never_panic_the_index |  |
| engine/utils/aacstream | TestAcquireKeyCollapsesConcurrentRequests | Test | engine/utils/aacstream/aacstream_license_test.go:194 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::simultaneous_opens_of_one_track_ask_apple_once |  |
| engine/utils/aacstream | TestAcquireKeyDoesNotCacheFailures | Test | engine/utils/aacstream/aacstream_license_test.go:172 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::failures_are_not_cached |  |
| engine/utils/aacstream | TestAcquireKeyFetchesCachesAndRefreshes | Test | engine/utils/aacstream/aacstream_license_test.go:150 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::a_key_is_fetched_cached_refreshed_and_refetched_after_invalidation |  |
| engine/utils/aacstream | TestAcquireKeyWaiterStopsWhenItsContextEnds | Test | engine/utils/aacstream/aacstream_license_test.go:223 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::a_waiter_stops_when_its_own_context_ends |  |
| engine/utils/aacstream | TestAfterRequestAcceptsValidResponse | Test | engine/utils/aacstream/ckc_test.go:31 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::an_error_code_is_refused_and_a_valid_answer_is_accepted |  |
| engine/utils/aacstream | TestAfterRequestMarksARefusedLicence | Test | engine/utils/aacstream/aacstream_test.go:61 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::a_refused_licence_is_marked_and_keeps_its_message |  |
| engine/utils/aacstream | TestAfterRequestRejectsErrorCode | Test | engine/utils/aacstream/ckc_test.go:13 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::an_error_code_is_refused_and_a_valid_answer_is_accepted |  |
| engine/utils/aacstream | TestAudioTimescale | Test | engine/utils/aacstream/stream_fmp4_test.go:97 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::the_audio_timescale_comes_from_the_first_track_or_falls_back_to_44100 |  |
| engine/utils/aacstream | TestAutoInvalidateOnDecryptFailure | Test | engine/utils/aacstream/key_cache_test.go:87 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::a_stored_key_comes_back_and_a_decrypt_failure_evicts_it |  |
| engine/utils/aacstream | TestBeforeRequestSendsTrackParams | Test | engine/utils/aacstream/license_request_test.go:14 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_licence_request_carries_the_track_parameters |  |
| engine/utils/aacstream | TestBeforeRequestWithoutParamsErrors | Test | engine/utils/aacstream/license_request_test.go:31 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::a_request_without_parameters_is_an_error |  |
| engine/utils/aacstream | TestCacheKeyFor_Deterministic | Test | engine/utils/aacstream/key_cache_test.go:12 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::cache_keys_are_deterministic_and_distinct |  |
| engine/utils/aacstream | TestCacheKeyFor_Distinct | Test | engine/utils/aacstream/key_cache_test.go:20 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::cache_keys_are_deterministic_and_distinct |  |
| engine/utils/aacstream | TestDecryptMP4StreamingErrors | Test | engine/utils/aacstream/stream_fmp4_test.go:302 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::a_broken_stream_or_writer_is_an_error |  |
| engine/utils/aacstream | TestDecryptMP4StreamingLeavesVideoFragmentsUntouched | Test | engine/utils/aacstream/stream_fmp4_test.go:270 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::video_fragments_are_left_untouched |  |
| engine/utils/aacstream | TestDecryptMP4StreamingPassesUnencryptedAudioThrough | Test | engine/utils/aacstream/stream_fmp4_test.go:246 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::unencrypted_audio_passes_through_with_its_absolute_times |  |
| engine/utils/aacstream | TestDecryptMP4StreamingWithDebugLogging | Test | engine/utils/aacstream/stream_fmp4_test.go:283 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::debug_logging_never_changes_the_output |  |
| engine/utils/aacstream | TestDownloadMVSegmentsStreaming_NextSegmentRequestedWhileDraining | Test | engine/utils/aacstream/mvlookahead_test.go:33 | While segment 1 is still draining, segment 2's request must already be open, so the | ported | aacstream::download_tests::the_next_segment_is_requested_while_the_current_one_is_draining |  |
| engine/utils/aacstream | TestDownloadMVSegmentsStreaming_cancelPropagates | Test | engine/utils/aacstream/streaming_test.go:91 | TestDownloadMVSegmentsStreaming_cancelPropagates confirms that a cancelled | ported | aacstream::download_tests::mv_streaming_with_a_cancelled_context_returns_an_error_and_does_not_hang |  |
| engine/utils/aacstream | TestDownloadMVSegmentsStreaming_empty | Test | engine/utils/aacstream/streaming_test.go:62 | TestDownloadMVSegmentsStreaming_empty confirms no error and no writes for an | ported | aacstream::download_tests::mv_streaming_of_no_urls_writes_nothing |  |
| engine/utils/aacstream | TestDownloadMVSegmentsStreaming_orderAndContent | Test | engine/utils/aacstream/streaming_test.go:15 | TestDownloadMVSegmentsStreaming_orderAndContent verifies that segments arrive | ported | aacstream::download_tests::mv_streaming_writes_segments_in_url_order_with_their_bytes |  |
| engine/utils/aacstream | TestDownloadMVSegmentsStreaming_single | Test | engine/utils/aacstream/streaming_test.go:74 | TestDownloadMVSegmentsStreaming_single exercises the code path where only | ported | aacstream::download_tests::mv_streaming_of_a_single_segment_has_no_prefetch |  |
| engine/utils/aacstream | TestDownloadSegmentsParallelEdgeCases | Test | engine/utils/aacstream/cache_disk_test.go:245 | behaviour ported from the Go test into the named Rust test | ported | aacstream::download_tests::parallel_download_edge_cases |  |
| engine/utils/aacstream | TestDownloadSegmentsParallelKeepsPlaylistOrder | Test | engine/utils/aacstream/cache_disk_test.go:209 | behaviour ported from the Go test into the named Rust test | ported | aacstream::download_tests::parallel_download_keeps_playlist_order_and_the_concurrency_limit_then_hits_the_cache |  |
| engine/utils/aacstream | TestDownloadSegmentsParallelStopsOnAWriterError | Test | engine/utils/aacstream/cache_disk_test.go:267 | behaviour ported from the Go test into the named Rust test | ported | aacstream::download_tests::parallel_download_stops_on_a_writer_error |  |
| engine/utils/aacstream | TestFetchSegmentRejects200ForRange | Test | engine/utils/aacstream/segment_fetch_test.go:27 | A CDN that ignores Range returns the whole file with 200; that must not be | ported | aacstream::download_tests::a_server_that_ignores_range_with_200_is_not_accepted_as_the_segment |  |
| engine/utils/aacstream | TestFragDurationTicks | Test | engine/utils/aacstream/stream_fmp4_test.go:114 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::a_fragment_duration_uses_the_default_sample_duration_of_the_header |  |
| engine/utils/aacstream | TestGetPSSHPreservesPaddedAndUnpaddedKID | Test | engine/utils/aacstream/aacstream_test.go:16 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_pssh_keeps_padded_and_unpadded_key_ids |  |
| engine/utils/aacstream | TestGetPSSHRejectsInvalidKIDLength | Test | engine/utils/aacstream/aacstream_test.go:52 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::a_key_id_of_the_wrong_length_is_refused_and_the_placeholder_becomes_zeros |  |
| engine/utils/aacstream | TestGlobalCachesAndClear | Test | engine/utils/aacstream/cache_disk_test.go:147 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_global_caches_work_and_clearing_one_leaves_the_other |  |
| engine/utils/aacstream | TestHelperDoesNothing | Test | engine/utils/aacstream/lazyinit_test.go:31 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::nothing_touches_the_filesystem_until_a_cache_is_used |  |
| engine/utils/aacstream | TestHoldBackgroundIsBoundedAndNests | Test | engine/utils/aacstream/priority_test.go:52 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::holds_are_bounded_and_nest |  |
| engine/utils/aacstream | TestHoldBackgroundParksBackgroundButNotPriority | Test | engine/utils/aacstream/priority_test.go:20 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::a_hold_parks_background_downloads_but_not_priority_ones |  |
| engine/utils/aacstream | TestImportHasNoFilesystemSideEffects | Test | engine/utils/aacstream/lazyinit_test.go:13 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::nothing_touches_the_filesystem_until_a_cache_is_used |  |
| engine/utils/aacstream | TestImprovement01_StreamsSeg0BeforeLaterSegmentsFinish | Test | engine/utils/aacstream/improvements_decision_test.go:30 | ── #1 Stream segment 0 immediately (already wired via DownloadMVSegmentsStreaming) ── | ported | aacstream::direct_tests::segment_zero_is_streamed_before_later_segments_finish |  |
| engine/utils/aacstream | TestImprovement05_ArbitraryChunkBoundariesReassemble | Test | engine/utils/aacstream/improvements_decision_test.go:85 | ── #5 Arbitrary HTTP/pipe chunk boundaries are safe for a length-prefixed fMP4 ── | ported | aacstream::direct_tests::a_length_prefixed_stream_reassembles_across_any_read_boundary |  |
| engine/utils/aacstream | TestImprovement06_MoofByteOffsetIndexBuildable | Test | engine/utils/aacstream/improvements_decision_test.go:116 | ── #6 A time→byte-offset seek index is buildable from the remuxed stream ── | ported | aacstream::direct_tests::a_moof_byte_offset_index_is_buildable_by_a_forward_scan |  |
| engine/utils/aacstream | TestInvalidateKey_Idempotent | Test | engine/utils/aacstream/key_cache_test.go:56 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::invalidating_a_key_removes_it_and_is_idempotent |  |
| engine/utils/aacstream | TestInvalidateKey_NoOpWhenAbsent | Test | engine/utils/aacstream/key_cache_test.go:51 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::invalidating_a_key_removes_it_and_is_idempotent |  |
| engine/utils/aacstream | TestInvalidateKey_RemovesFromCache | Test | engine/utils/aacstream/key_cache_test.go:37 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::invalidating_a_key_removes_it_and_is_idempotent |  |
| engine/utils/aacstream | TestIsNoSencBox | Test | engine/utils/aacstream/stream_fmp4_test.go:407 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::the_no_senc_error_is_recognised_by_identity_message_and_wrapping |  |
| engine/utils/aacstream | TestKeyCache_ConcurrentSafe | Test | engine/utils/aacstream/key_cache_test.go:109 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_key_cache_is_safe_under_concurrency |  |
| engine/utils/aacstream | TestKeyCache_StoreAndLoad | Test | engine/utils/aacstream/key_cache_test.go:67 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::a_stored_key_comes_back_and_a_decrypt_failure_evicts_it |  |
| engine/utils/aacstream | TestKeyLRUEvictsLeastRecentlyUsed | Test | engine/utils/aacstream/keycache_test.go:9 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_key_lru_evicts_the_least_recently_used |  |
| engine/utils/aacstream | TestKeyLRUStaysBoundedUnderConcurrentUse | Test | engine/utils/aacstream/keycache_test.go:45 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_key_lru_stays_bounded_under_concurrent_use |  |
| engine/utils/aacstream | TestKeyLRUStoreReplacesAndDeleteRemoves | Test | engine/utils/aacstream/keycache_test.go:31 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_key_lru_replaces_and_deletes |  |
| engine/utils/aacstream | TestKickMVSegmentBackgroundCachesAndDeduplicates | Test | engine/utils/aacstream/cache_disk_test.go:276 | behaviour ported from the Go test into the named Rust test | ported | aacstream::download_tests::a_background_kick_caches_the_segment_and_a_second_kick_is_a_no_op |  |
| engine/utils/aacstream | TestKickMVSegmentBackgroundIgnoresBadResponses | Test | engine/utils/aacstream/cache_disk_test.go:304 | behaviour ported from the Go test into the named Rust test | ported | aacstream::download_tests::a_background_kick_caches_nothing_from_a_failed_download |  |
| engine/utils/aacstream | TestLicenseClientUsesTheSafeRedirectPolicy | Test | engine/utils/aacstream/license_client_test.go:9 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | safehttp::tests::a_downgrade_and_a_loop_are_refused,safehttp::tests::tokens_are_stripped_when_the_host_changes_and_kept_when_it_does_not |  |
| engine/utils/aacstream | TestMVDecCacheCountsAndClears | Test | engine/utils/aacstream/cache_disk_test.go:186 | behaviour ported from the Go test into the named Rust test | ported | aacstream::download_tests::the_decrypted_mv_cache_counts_and_clears |  |
| engine/utils/aacstream | TestMVDecIndex_CorrectAndChunkInvariant | Test | engine/utils/aacstream/mvindex_test.go:61 | behaviour ported from the Go test into the named Rust test | ported | aacstream::mvindex_tests::the_index_is_correct_and_does_not_depend_on_how_the_stream_is_chunked |  |
| engine/utils/aacstream | TestMVLiveIndexEmptyBoxTerminates | Test | engine/utils/aacstream/mvindex_fuzz_test.go:49 | An empty (header-only) box must be consumed, not re-read forever. | ported | aacstream::mvindex_tests::a_header_only_box_is_consumed_not_read_for_ever |  |
| engine/utils/aacstream | TestMVLiveIndex_FinalFragment | Test | engine/utils/aacstream/mvindex_test.go:271 | TestMVLiveIndex_FinalFragment verifies Finalize sets the last fragment's End. | ported | aacstream::mvindex_tests::finalize_ends_the_last_fragment |  |
| engine/utils/aacstream | TestMVLiveIndex_FragByIndex | Test | engine/utils/aacstream/mvindex_test.go:206 | TestMVLiveIndex_FragByIndex verifies FragByIndex readiness logic: | ported | aacstream::mvindex_tests::a_fragment_is_ready_by_index_only_when_fully_written |  |
| engine/utils/aacstream | TestMVLiveIndex_FragByIndex_OutOfRange | Test | engine/utils/aacstream/mvindex_test.go:303 | TestMVLiveIndex_FragByIndex_OutOfRange verifies all out-of-range indices | ported | aacstream::mvindex_tests::an_index_out_of_range_is_not_found |  |
| engine/utils/aacstream | TestMVLiveIndex_FragIndexForTime_BackwardSeek | Test | engine/utils/aacstream/mvindex_test.go:358 | TestMVLiveIndex_FragIndexForTime_BackwardSeek validates instant-serve from base. | ported | aacstream::mvindex_tests::a_backward_seek_finds_a_later_fragment_so_the_base_is_past |  |
| engine/utils/aacstream | TestMVLiveIndex_FragIndexForTime_DoneState | Test | engine/utils/aacstream/mvindex_test.go:393 | TestMVLiveIndex_FragIndexForTime_DoneState validates instant-serve when base is done | ported | aacstream::mvindex_tests::the_last_fragment_has_no_later_one_by_count_even_when_done |  |
| engine/utils/aacstream | TestMVLiveIndex_FragIndexForTime_ForwardSeek | Test | engine/utils/aacstream/mvindex_test.go:325 | TestMVLiveIndex_FragIndexForTime_ForwardSeek validates the "basePast" guard used | ported | aacstream::mvindex_tests::a_forward_seek_beyond_the_index_is_not_past_the_base |  |
| engine/utils/aacstream | TestMVLiveIndex_FragLimitFromMdatBeforeNextMoof | Test | engine/utils/aacstream/mvindex_test.go:428 | A live reader must be able to bound an open fragment without waiting for the | ported | aacstream::mvindex_tests::a_live_reader_can_bound_an_open_fragment_from_its_mdat_before_the_next_moof |  |
| engine/utils/aacstream | TestMVLiveIndex_InitSize | Test | engine/utils/aacstream/mvindex_test.go:251 | TestMVLiveIndex_InitSize verifies InitSize is 0 before any bytes and | ported | aacstream::mvindex_tests::the_init_size_is_known_once_the_first_moof_is_seen |  |
| engine/utils/aacstream | TestMVLiveIndex_LookupAndEnd | Test | engine/utils/aacstream/mvindex_test.go:98 | TestMVLiveIndex_LookupAndEnd covers the growing-file seek index: Lookup returns | ported | aacstream::mvindex_tests::lookup_returns_the_latest_fragment_at_or_before_the_time_with_its_end |  |
| engine/utils/aacstream | TestMVLiveIndex_LookupComplete | Test | engine/utils/aacstream/mvindex_test.go:164 | TestMVLiveIndex_LookupComplete verifies that LookupComplete returns the latest | ported | aacstream::mvindex_tests::lookup_complete_falls_back_to_an_earlier_complete_fragment |  |
| engine/utils/aacstream | TestNormalizeAudioFragKeepsDecodeTime | Test | engine/utils/aacstream/segment_fetch_test.go:42 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::normalising_a_bare_fragment_keeps_its_decode_time |  |
| engine/utils/aacstream | TestNormalizeAudioFragKeepsTheDecodeTime | Test | engine/utils/aacstream/stream_fmp4_test.go:185 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::normalising_an_audio_fragment_keeps_the_decode_time |  |
| engine/utils/aacstream | TestPassthroughStreamingErrors | Test | engine/utils/aacstream/stream_fmp4_test.go:386 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::passthrough_errors_are_reported |  |
| engine/utils/aacstream | TestPassthroughStreamingNormalisesTfdtFromZero | Test | engine/utils/aacstream/stream_fmp4_test.go:347 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::passthrough_makes_apples_repeated_decode_times_monotonic |  |
| engine/utils/aacstream | TestPassthroughStreamingSeeksWithinTheSegment | Test | engine/utils/aacstream/stream_fmp4_test.go:363 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::passthrough_drops_the_fragments_that_end_before_the_seek_target |  |
| engine/utils/aacstream | TestPatchFragTfdtInsertsAMissingTfdtBeforeTheTrun | Test | engine/utils/aacstream/stream_fmp4_test.go:149 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::patching_a_fragment_adds_a_missing_tfdt_before_the_run |  |
| engine/utils/aacstream | TestPatchFragTfdtSetsTheAccumulatedTimeAndTrackID | Test | engine/utils/aacstream/stream_fmp4_test.go:131 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::patching_a_fragment_sets_the_accumulated_time_and_track_id |  |
| engine/utils/aacstream | TestPlanDirectSeekFallbackSignals | Test | engine/utils/aacstream/direct_test.go:194 | behaviour ported from the Go test into the named Rust test | ported | aacstream::direct_tests::a_segment_that_cannot_be_seeked_at_fragment_level_is_reported_unsupported |  |
| engine/utils/aacstream | TestPlanDirectSeekOnlyFetchesHeaders | Test | engine/utils/aacstream/direct_test.go:162 | behaviour ported from the Go test into the named Rust test | ported | aacstream::direct_tests::planning_a_direct_seek_reads_headers_not_payloads |  |
| engine/utils/aacstream | TestPlanDirectSeekPicksTargetFragment | Test | engine/utils/aacstream/direct_test.go:87 | behaviour ported from the Go test into the named Rust test | ported | aacstream::direct_tests::a_direct_plan_picks_the_fragment_that_holds_the_target |  |
| engine/utils/aacstream | TestReadInitSegment | Test | engine/utils/aacstream/stream_fmp4_test.go:195 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::the_init_segment_keeps_only_ftyp_and_moov |  |
| engine/utils/aacstream | TestReadNextFragment | Test | engine/utils/aacstream/stream_fmp4_test.go:221 | behaviour ported from the Go test into the named Rust test | ported | aacstream::stream_tests::a_fragment_is_read_past_cmaf_boxes_and_truncation_is_never_a_clean_end |  |
| engine/utils/aacstream | TestRetryHelpers | Test | engine/utils/aacstream/aacstream_license_test.go:253 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_retry_helpers_stop_when_they_should |  |
| engine/utils/aacstream | TestSegmentCacheDetectsCorruption | Test | engine/utils/aacstream/cache_disk_test.go:59 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::corruption_is_a_miss_and_the_file_is_deleted |  |
| engine/utils/aacstream | TestSegmentCacheDisabledAtZero | Test | engine/utils/aacstream/cache_disk_test.go:47 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::a_zero_size_cache_stores_and_indexes_nothing |  |
| engine/utils/aacstream | TestSegmentCacheEvictsLeastRecentlyUsed | Test | engine/utils/aacstream/cache_disk_test.go:87 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_least_recently_used_entry_is_evicted |  |
| engine/utils/aacstream | TestSegmentCacheRoundTripAndCounters | Test | engine/utils/aacstream/cache_disk_test.go:24 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_segment_cache_round_trips_and_counts |  |
| engine/utils/aacstream | TestSegmentCacheWarmFromDisk | Test | engine/utils/aacstream/cache_disk_test.go:112 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::a_restart_reindexes_the_files_and_removes_old_temp_files |  |
| engine/utils/aacstream | TestSetMaxBytesClampsNegative | Test | engine/utils/aacstream/cache_setmax_test.go:5 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::a_negative_mv_cache_size_disables_it |  |
| engine/utils/aacstream | TestStableCacheKey | Test | engine/utils/aacstream/stablekey_test.go:8 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_stable_cache_key_drops_rotating_queries_and_keeps_ranges |  |
| engine/utils/aacstream | TestStableCacheKeyKeepsByteRange | Test | engine/utils/aacstream/segment_fetch_test.go:13 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::the_stable_cache_key_drops_rotating_queries_and_keeps_ranges |  |
| engine/utils/aacstream | TestWaitBackgroundHonoursCancellation | Test | engine/utils/aacstream/priority_test.go:76 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::waiting_honours_cancellation |  |
| engine/utils/aacstream | TestWarmLicensePoolDoesNotFailWithoutANetwork | Test | engine/utils/aacstream/aacstream_license_test.go:244 | behaviour ported from the Go test into the named Rust test | covered-by-another-test | aacstream::tests::warming_the_pool_never_fails |  |
| engine/utils/aacstream/cdm | TestCompatCDMWrite | Test | engine/utils/aacstream/cdm/compat_test.go:27 | Go writes the CDM fixture the Rust test replays | covered-by-another-test | wv::cdm_tests::requests_go_built_verify_and_licences_go_built_open |  |
| engine/utils/aacstream/cdm | TestCorruptIdentityFallsThroughToTheNextSource | Test | engine/utils/aacstream/cdm/identity_test.go:263 |  | ported | wv::identity_tests::a_corrupt_identity_falls_through_to_the_next_source |  |
| engine/utils/aacstream/cdm | TestDumpWidevineDescriptor | Test | engine/utils/aacstream/cdm/descriptor_dump_test.go:17 | Go writes the descriptor the Rust build generates its messages from; decoding Go's requests and licences exercises it | covered-by-another-test | wv::cdm_tests::requests_go_built_verify_and_licences_go_built_open |  |
| engine/utils/aacstream/cdm | TestGenerateIdentityProducesValidStructures | Test | engine/utils/aacstream/cdm/identity_test.go:33 | TestGenerateIdentityProducesValidStructures verifies that generateIdentity returns | ported | wv::identity_tests::a_generated_identity_is_a_valid_key_and_a_well_formed_client_id |  |
| engine/utils/aacstream/cdm | TestGenerateIdentityTwoCallsProduceDifferentKeys | Test | engine/utils/aacstream/cdm/identity_test.go:100 | TestGenerateIdentityTwoCallsProduceDifferentKeys verifies that each call generates | ported | wv::identity_tests::two_generated_identities_differ |  |
| engine/utils/aacstream/cdm | TestGetLicenseKeysDecryptsContentKeys | Test | engine/utils/aacstream/cdm/cdm_license_test.go:269 |  | ported | wv::cdm_tests::content_keys_decrypt_and_short_keys_lose_their_padding |  |
| engine/utils/aacstream/cdm | TestGetLicenseKeysRejectsAnUnusableSessionKey | Test | engine/utils/aacstream/cdm/cdm_error_paths_test.go:12 |  | ported | wv::cdm_tests::an_unusable_session_key_is_an_error |  |
| engine/utils/aacstream/cdm | TestGetLicenseKeysRejectsHostileResponses | Test | engine/utils/aacstream/cdm/cdm_license_test.go:292 |  | ported | wv::cdm_tests::hostile_responses_are_errors_not_panics |  |
| engine/utils/aacstream/cdm | TestGetLicenseRequestIsSignedAndComplete | Test | engine/utils/aacstream/cdm/cdm_license_test.go:123 |  | ported | wv::cdm_tests::the_request_is_signed_and_complete |  |
| engine/utils/aacstream/cdm | TestGetLicenseRequestRejectsACorruptClientID | Test | engine/utils/aacstream/cdm/cdm_license_test.go:156 |  | ported | wv::cdm_tests::a_corrupt_client_id_is_an_error |  |
| engine/utils/aacstream/cdm | TestInitConstantsConcurrentCallersAgree | Test | engine/utils/aacstream/cdm/identity_test.go:232 |  | ported | wv::identity_tests::concurrent_callers_agree_on_the_stored_identity |  |
| engine/utils/aacstream/cdm | TestInitConstantsGeneratesAndPersistsOnFirstRun | Test | engine/utils/aacstream/cdm/identity_test.go:116 | TestInitConstantsGeneratesAndPersistsOnFirstRun verifies that when no identity | ported | wv::identity_tests::the_first_run_generates_and_persists_when_asked_and_the_second_loads_it |  |
| engine/utils/aacstream/cdm | TestInitConstantsLoadsPersistedIdentityOnSecondRun | Test | engine/utils/aacstream/cdm/identity_test.go:153 | a second call loads what the first one wrote | covered-by-another-test | wv::identity_tests::the_first_run_generates_and_persists_when_asked_and_the_second_loads_it |  |
| engine/utils/aacstream/cdm | TestInitConstantsMigratesLegacyIdentityAndDoesNotGenerate | Test | engine/utils/aacstream/cdm/identity_test.go:199 |  | ported | wv::identity_tests::a_legacy_identity_is_migrated_and_nothing_is_generated_unasked |  |
| engine/utils/aacstream/cdm | TestInitConstantsPrefersConfiguredIdentity | Test | engine/utils/aacstream/cdm/identity_test.go:16 |  | ported | wv::identity_tests::the_configured_identity_is_preferred_to_the_built_in_one |  |
| engine/utils/aacstream/cdm | TestNewCDMRejectsBadInput | Test | engine/utils/aacstream/cdm/cdm_license_test.go:64 |  | ported | wv::cdm_tests::new_cdm_rejects_bad_input |  |
| engine/utils/aacstream/cdm | TestNewDefaultCDMUsesTheSelectedIdentity | Test | engine/utils/aacstream/cdm/cdm_license_test.go:93 |  | ported | wv::cdm_tests::the_default_cdm_uses_the_selected_identity |  |
| engine/utils/aacstream/cdm | TestPersistIdentityReportsEachFailingStep | Test | engine/utils/aacstream/cdm/cdm_error_paths_test.go:31 |  | ported | wv::identity_tests::persisting_reports_each_failing_step |  |
| engine/utils/aacstream/cdm | TestPrivacyModeEncryptsTheClientID | Test | engine/utils/aacstream/cdm/cdm_license_test.go:167 |  | ported | wv::cdm_tests::privacy_mode_encrypts_the_client_id |  |
| engine/utils/aacstream/cdm | TestRustCDMOpens | Test | engine/utils/aacstream/cdm/compat_test.go:100 | Go verifies and opens what the Rust test wrote | covered-by-another-test | wv::cdm_tests::rust_requests_and_licences_open_in_go |  |
| engine/utils/aacstream/cdm | TestSessionIDShapeAndUniqueness | Test | engine/utils/aacstream/cdm/cdm_license_test.go:107 |  | ported | wv::cdm_tests::session_ids_have_the_expected_shape_and_differ |  |
| engine/utils/aacstream/cdm | TestValidKey | Test | engine/utils/aacstream/cdm/identity_test.go:291 |  | ported | wv::identity_tests::valid_key_accepts_only_parseable_rsa_keys |  |
| engine/utils/aacstream/cdm | TestWriteFileAtomic | Test | engine/utils/aacstream/cdm/identity_test.go:175 |  | ported | wv::identity_tests::files_are_replaced_atomically_with_the_right_mode_and_no_temp_left |  |
| engine/utils/aacstream/cdm | TestWriteFileAtomicLeavesNoTempFileWhenTheRenameFails | Test | engine/utils/aacstream/cdm/cdm_error_paths_test.go:78 |  | ported | wv::identity_tests::a_failed_rename_leaves_no_temp_file |  |
| engine/utils/aacstream/wvkey | TestGetKeyPostsTheRequestWithoutHooks | Test | engine/utils/aacstream/wvkey/key_test.go:132 |  | ported | wvkey_tests::without_hooks_the_request_is_posted_and_the_zero_iv_is_used |  |
| engine/utils/aacstream/wvkey | TestGetKeyPropagatesServerAndHookFailures | Test | engine/utils/aacstream/wvkey/key_test.go:150 |  | ported | wvkey_tests::server_and_hook_failures_propagate |  |
| engine/utils/aacstream/wvkey | TestGetKeyRejectsBadInit | Test | engine/utils/aacstream/wvkey/key_test.go:95 |  | ported | wvkey_tests::a_bad_init_is_an_error |  |
| engine/utils/aacstream/wvkey | TestGetKeyUsesTheHooksAndReturnsTheContentKey | Test | engine/utils/aacstream/wvkey/key_test.go:106 |  | ported | wvkey_tests::the_hooks_are_used_and_the_content_key_comes_back |  |
| engine/utils/alacstream | TestCbcsDecryptSampleFullSampleALAC | Test | engine/utils/alacstream/decrypt_sample_test.go:69 | ALAC: whole-sample encryption (pattern 0:0), no subsamples; the tail that is | ported | tests::cbcs_decrypt_sample_full_sample_alac |  |
| engine/utils/alacstream | TestCbcsDecryptSampleRejectsOversizedSubsample | Test | engine/utils/alacstream/decrypt_bounds_test.go:13 | A senc subsample that claims more protected bytes than the sample holds | ported | tests::cbcs_decrypt_sample_rejects_an_oversized_subsample |  |
| engine/utils/alacstream | TestCbcsDecryptSampleStripePatternWithSubsamples | Test | engine/utils/alacstream/decrypt_sample_test.go:88 | Video: 1:9 stripe pattern inside protected subsamples, clear headers between. | ported | tests::cbcs_decrypt_sample_stripe_pattern_with_subsamples |  |
| engine/utils/alacstream | TestCbcsDecryptSamplesDecryptsEverySample | Test | engine/utils/alacstream/decrypt_sample_test.go:109 |  | ported | tests::cbcs_decrypt_samples_decrypts_every_sample |  |
| engine/utils/alacstream | TestCbcsDecryptSamplesRejectsShortSenc | Test | engine/utils/alacstream/decrypt_bounds_test.go:22 |  | ported | tests::cbcs_decrypt_samples_rejects_a_short_senc |  |
| engine/utils/alacstream | TestClose_WritesFiveZeroBytes | Test | engine/utils/alacstream/alacstream_test.go:234 | TestClose_WritesFiveZeroBytes verifies the wire format of CLOSE. | ported | tests::close_writes_five_zero_bytes_and_closes |  |
| engine/utils/alacstream | TestDecryptFragmentLeavesAnUnencryptedTrackAlone | Test | engine/utils/alacstream/init_fragment_test.go:170 |  | ported | tests::decrypt_fragment_leaves_an_unencrypted_track_alone |  |
| engine/utils/alacstream | TestDecryptFragmentRejectsMalformedInput | Test | engine/utils/alacstream/init_fragment_test.go:144 |  | ported | tests::decrypt_fragment_rejects_malformed_input |  |
| engine/utils/alacstream | TestFilterSbgpSgpdRemovesOnlyEncryptionGroups | Test | engine/utils/alacstream/init_fragment_test.go:73 |  | ported | tests::filter_sbgp_sgpd_removes_only_encryption_groups |  |
| engine/utils/alacstream | TestFilterSbgpSgpd_Empty | Test | engine/utils/alacstream/alacstream_test.go:361 | TestFilterSbgpSgpd_Empty verifies empty slice input returns empty output and | ported | tests::filter_sbgp_sgpd_empty |  |
| engine/utils/alacstream | TestMP4CompatWrite | Test | engine/utils/alacstream/mp4_compat_test.go:1613 | Go records DecodeBox/Encode on 4,812 box streams, ReadInitSegment+SanitizeInit on 2,100 init segments, 8,800 encryption boxes TransformInit on 1,800 encrypted init segments, ReadNextFragment/GetFullSamples/Encode/RemoveEncryptionBoxes on 1,800 fragments and DecryptFragment on 4,050; the Rust tests assert the same for each | covered-by-another-test | tests::init_segments_agree_with_go;tests::framing_agrees_with_go;tests::encryption_boxes_agree_with_go;tests::transform_init_agrees_with_go |  |
| engine/utils/alacstream | TestReadInitSegment_MoovOnly | Test | engine/utils/alacstream/alacstream_test.go:130 | TestReadInitSegment_MoovOnly verifies that a stream with moov but no ftyp | ported | tests::read_init_segment_moov_only |  |
| engine/utils/alacstream | TestReadInitSegment_MultipleUnknownBoxes | Test | engine/utils/alacstream/alacstream_test.go:114 | TestReadInitSegment_MultipleUnknownBoxes verifies that many leading unknown | ported | tests::read_init_segment_skips_several_unknown_boxes |  |
| engine/utils/alacstream | TestReadInitSegment_NoMoov | Test | engine/utils/alacstream/alacstream_test.go:152 | TestReadInitSegment_NoMoov verifies that a stream with no moov box returns | ported | tests::read_init_segment_without_a_moov_is_an_error |  |
| engine/utils/alacstream | TestReadInitSegment_OffsetAdvances | Test | engine/utils/alacstream/alacstream_test.go:170 | TestReadInitSegment_OffsetAdvances verifies that the returned offset reflects | ported | tests::read_init_segment_offset_advances |  |
| engine/utils/alacstream | TestReadInitSegment_OffsetAdvancesWithSkippedBoxes | Test | engine/utils/alacstream/alacstream_test.go:190 | TestReadInitSegment_OffsetAdvancesWithSkippedBoxes verifies that skipped | ported | tests::read_init_segment_offset_counts_the_skipped_boxes |  |
| engine/utils/alacstream | TestReadInitSegment_StandardOrder | Test | engine/utils/alacstream/alacstream_test.go:56 | TestReadInitSegment_StandardOrder verifies the common ftyp+moov sequence. | ported | tests::read_init_segment_standard_order |  |
| engine/utils/alacstream | TestReadInitSegment_UnknownBoxBeforeSequence | Test | engine/utils/alacstream/alacstream_test.go:78 | TestReadInitSegment_UnknownBoxBeforeSequence verifies that boxes with types | ported | tests::read_init_segment_skips_an_unknown_box_before_the_sequence |  |
| engine/utils/alacstream | TestReadNextFragment_EmptyStream | Test | engine/utils/alacstream/alacstream_test.go:315 | TestReadNextFragment_EmptyStream verifies that EOF on an empty stream returns | ported | tests::read_next_fragment_on_an_empty_stream_is_a_clean_end |  |
| engine/utils/alacstream | TestReadNextFragment_MoofMdat | Test | engine/utils/alacstream/alacstream_test.go:329 | TestReadNextFragment_MoofMdat verifies basic moof+mdat fragment detection. | ported | tests::read_next_fragment_reads_moof_and_mdat |  |
| engine/utils/alacstream | TestRealMP4Summary | Test | engine/utils/alacstream/real_mp4_test.go:16 | behaviour ported from the Go test into the named Rust test | ported | tests::real_mp4_matches_go |  |
| engine/utils/alacstream | TestSanitizeInitCollapsesDuplicateEntriesAndAddsMvex | Test | engine/utils/alacstream/init_fragment_test.go:46 |  | ported | tests::sanitize_init_collapses_duplicate_entries_and_adds_mvex |  |
| engine/utils/alacstream | TestSanitizeInitRejectsUnusableTracks | Test | engine/utils/alacstream/init_fragment_test.go:23 |  | ported | tests::sanitize_init_rejects_unusable_tracks |  |
| engine/utils/alacstream | TestSendString_LengthPrefixEncoding | Test | engine/utils/alacstream/alacstream_test.go:255 | TestSendString_LengthPrefixEncoding verifies the 1-byte-length + string format. | ported | tests::send_string_length_prefix_encoding |  |
| engine/utils/alacstream | TestSwitchKeysAndSendStringWireFormat | Test | engine/utils/alacstream/decrypt_sample_test.go:129 |  | ported | tests::switch_keys_and_send_string_wire_format |  |
| engine/utils/alacstream | TestSwitchKeysThenSendString | Test | engine/utils/alacstream/alacstream_test.go:281 | TestSwitchKeysThenSendString verifies that the composite key-setup sequence | ported | tests::switch_keys_then_send_string |  |
| engine/utils/alacstream | TestSwitchKeys_WritesFourZeroBytes | Test | engine/utils/alacstream/alacstream_test.go:214 | TestSwitchKeys_WritesFourZeroBytes verifies the wire format of SWITCH_KEYS. | ported | tests::switch_keys_writes_four_zero_bytes |  |
| engine/utils/alacstream | TestTransformInitOnAClearInit | Test | engine/utils/alacstream/init_fragment_test.go:89 |  | ported | tests::transform_init_on_a_clear_init |  |
| engine/utils/ampapi | TestAlbumAndPlaylistRejectEmptyData | Test | engine/utils/ampapi/ampapi_fetch_test.go:133 | Go's recorded calls include empty `data` replies for album, playlist and playlist-ctx; Rust gets the same error text | covered-by-another-test | tests::fetchers_send_and_return_what_go_does |  |
| engine/utils/ampapi | TestAlbumFollowsTrackPagination | Test | engine/utils/ampapi/ampapi_fetch_test.go:146 | recorded album calls with next pages return the same tracks and requests; a failing page fails the album | covered-by-another-test | tests::fetchers_send_and_return_what_go_does;tests::a_playlist_keeps_its_partial_tracks_but_an_album_fails_when_a_page_fails |  |
| engine/utils/ampapi | TestCatalogFetchersBuildTheRequest | Test | engine/utils/ampapi/ampapi_fetch_test.go:44 | 3,000 recorded calls compare every URL, query string and header byte for byte with Go's | covered-by-another-test | tests::fetchers_send_and_return_what_go_does |  |
| engine/utils/ampapi | TestCatalogFetchersEscapeCallerValuesAndReportFailures | Test | engine/utils/ampapi/ampapi_fetch_test.go:99 |  | ported | tests::caller_values_are_escaped_into_the_path;tests::fetchers_send_and_return_what_go_does |  |
| engine/utils/ampapi | TestCompatWrite | Test | engine/utils/ampapi/compat_test.go:161 | Go writes the decode and calls fixtures the two Rust tests replay | covered-by-another-test | tests::response_types_decode_and_write_as_go_does;tests::fetchers_send_and_return_what_go_does |  |
| engine/utils/ampapi | TestFetchTrackPagesCapsRunawayPagination | Test | engine/utils/ampapi/pages_test.go:35 |  | ported | tests::runaway_pagination_stops_at_the_page_cap |  |
| engine/utils/ampapi | TestFetchTrackPagesFollowsNextAndSendsMUT | Test | engine/utils/ampapi/pages_test.go:12 |  | ported | tests::track_pages_follow_next_and_send_the_user_token_on_every_page |  |
| engine/utils/ampapi | TestGetRecommendations | Test | engine/utils/ampapi/ampapi_fetch_test.go:229 | recorded recommendation calls (all kinds, options, missing tokens) match; the status error carries status and body | covered-by-another-test | tests::fetchers_send_and_return_what_go_does;tests::token_scrape_and_recommendation_errors |  |
| engine/utils/ampapi | TestGetTokenFailures | Test | engine/utils/ampapi/ampapi_fetch_test.go:303 | recorded token scripts cover a missing script, a missing token and the failed fetch stopping a fetcher | covered-by-another-test | tests::fetchers_send_and_return_what_go_does |  |
| engine/utils/ampapi | TestGetTokenScrapesTheDeveloperToken | Test | engine/utils/ampapi/ampapi_fetch_test.go:267 |  | ported | tests::token_scrape_and_recommendation_errors;tests::fetchers_send_and_return_what_go_does |  |
| engine/utils/ampapi | TestLibraryPlaylistTracks | Test | engine/utils/ampapi/ampapi_fetch_test.go:192 | recorded library playlist calls: refusal without a user token, paging, relative next links, empty, 401 and malformed replies | covered-by-another-test | tests::fetchers_send_and_return_what_go_does |  |
| engine/utils/ampapi | TestPlaylistKeepsPartialTracksWhenALaterPageFails | Test | engine/utils/ampapi/ampapi_fetch_test.go:175 |  | ported | tests::a_playlist_keeps_its_partial_tracks_but_an_album_fails_when_a_page_fails |  |
| engine/utils/lyrics | TestBuildSyllabicAnnotationsKeepsBothLines | Test | engine/utils/lyrics/lyrics_translation_scope_test.go:44 |  | ported | tests::syllabic_annotations_keep_both_lines |  |
| engine/utils/lyrics | TestCompatWrite | Test | engine/utils/lyrics/compat_test.go:296 | Go writes the convert, soup, times and fetch fixtures the four Rust tests replay | covered-by-another-test | tests::conversions_agree_with_go_on_every_document;tests::malformed_xml_is_reported_the_way_go_reports_it;tests::time_values_agree_with_go;tests::get_context_sends_and_returns_what_go_does |  |
| engine/utils/lyrics | TestContainsCJK | Test | engine/utils/lyrics/lyrics_fetch_test.go:120 | converted documents mix CJK and Latin text; the transliteration is chosen only for CJK text, and every result is compared with Go's | covered-by-another-test | tests::conversions_agree_with_go_on_every_document |  |
| engine/utils/lyrics | TestConvertersRejectMalformedTTML | Test | engine/utils/lyrics/lyrics_root_test.go:5 |  | ported | tests::converters_reject_malformed_ttml;tests::malformed_xml_is_reported_the_way_go_reports_it |  |
| engine/utils/lyrics | TestFindTransTextIgnoresTransliterationSection | Test | engine/utils/lyrics/lyrics_translation_scope_test.go:24 | The translation must come from <translations> even when <transliterations> is listed first in the file. | ported | tests::translation_comes_from_its_own_section_and_never_from_the_transliteration |  |
| engine/utils/lyrics | TestFindTransTextMissingTranslationIsEmpty | Test | engine/utils/lyrics/lyrics_translation_scope_test.go:34 |  | ported | tests::translation_comes_from_its_own_section_and_never_from_the_transliteration |  |
| engine/utils/lyrics | TestGetContextBuildsTheRequestAndConvertsEveryFormat | Test | engine/utils/lyrics/lyrics_fetch_test.go:49 | 600 recorded calls compare the URL, every header and the converted text for each format | covered-by-another-test | tests::get_context_sends_and_returns_what_go_does |  |
| engine/utils/lyrics | TestGetContextEscapesPathPartsFromTheCaller | Test | engine/utils/lyrics/lyrics_fetch_test.go:75 | recorded calls with slashes, spaces and non-ASCII in the storefront, id, type and language compare the URL byte for byte | covered-by-another-test | tests::get_context_sends_and_returns_what_go_does |  |
| engine/utils/lyrics | TestGetContextFallsBackToLocalizations | Test | engine/utils/lyrics/lyrics_fetch_test.go:84 | recorded replies with an empty ttml return ttmlLocalizations | covered-by-another-test | tests::get_context_sends_and_returns_what_go_does |  |
| engine/utils/lyrics | TestGetContextReportsTheStatusNotTheBody | Test | engine/utils/lyrics/lyrics_fetch_test.go:92 | recorded replies without data give `failed to get lyrics: HTTP <status>`; the body is decoded whatever the status | covered-by-another-test | tests::get_context_sends_and_returns_what_go_does |  |
| engine/utils/lyrics | TestGetContextRequiresAUserToken | Test | engine/utils/lyrics/lyrics_fetch_test.go:43 | recorded calls with a short user token are refused before any request | covered-by-another-test | tests::get_context_sends_and_returns_what_go_does |  |
| engine/utils/lyrics | TestGetContextTransportErrorAndCancellation | Test | engine/utils/lyrics/lyrics_fetch_test.go:109 | a transport error is returned; cancellation is the adam-http client's own check (its a_cancelled_context_returns_at_once test) | covered-by-another-test | tests::a_transport_error_is_returned |  |
| engine/utils/lyrics | TestMsToSubTime | Test | engine/utils/lyrics/lyrics_fetch_test.go:217 | sub-time formatting is compared with Go for every time value, negative and overflowing ones included | covered-by-another-test | tests::time_values_agree_with_go |  |
| engine/utils/lyrics | TestParseLRCBeginTimeFractions | Test | engine/utils/lyrics/lyrics_root_test.go:16 |  | ported | tests::begin_time_fractions_are_read_by_digit_position |  |
| engine/utils/lyrics | TestParseSyllableTimeFormats | Test | engine/utils/lyrics/lyrics_fetch_test.go:229 | the three syllable time formats are compared with Go for every time value | covered-by-another-test | tests::time_values_agree_with_go |  |
| engine/utils/lyrics | TestParseTtmlMs | Test | engine/utils/lyrics/lyrics_root_test.go:46 |  | ported | tests::begin_time_fractions_are_read_by_digit_position;tests::time_values_agree_with_go |  |
| engine/utils/lyrics | TestSubtitleConvertersEdgeCases | Test | engine/utils/lyrics/lyrics_fetch_test.go:201 | SRT and VTT output for untimed, empty, attribute-text and malformed documents is compared with Go's | covered-by-another-test | tests::conversions_agree_with_go_on_every_document |  |
| engine/utils/lyrics | TestSyllableConverterSkipsComments | Test | engine/utils/lyrics/lyrics_root_test.go:35 |  | ported | tests::the_syllable_converter_skips_comments |  |
| engine/utils/lyrics | TestSyllableLyricsWithAnnotations | Test | engine/utils/lyrics/lyrics_fetch_test.go:173 | word-timed documents with transliteration and translation sections are compared with Go's | covered-by-another-test | tests::conversions_agree_with_go_on_every_document |  |
| engine/utils/lyrics | TestTextForRefusesKeysThatWouldBreakThePath | Test | engine/utils/lyrics/lyrics_fetch_test.go:193 |  | ported | tests::a_key_with_path_syntax_is_not_looked_up |  |
| engine/utils/lyrics | TestTtmlToLrcAddsTranslationAndTransliteration | Test | engine/utils/lyrics/lyrics_fetch_test.go:161 | line-timed documents with both annotation sections are compared with Go's | covered-by-another-test | tests::conversions_agree_with_go_on_every_document |  |
| engine/utils/lyrics | TestTtmlToLrcUntimedAndMissingTimes | Test | engine/utils/lyrics/lyrics_fetch_test.go:131 | untimed documents and documents with missing or bad times are compared with Go's, errors included | covered-by-another-test | tests::conversions_agree_with_go_on_every_document |  |
| engine/utils/mvlabel | TestSetGetConcurrent | Test | engine/utils/mvlabel/mvlabel_test.go:8 |  | ported | mvlabel::tests::set_get_concurrent |  |
